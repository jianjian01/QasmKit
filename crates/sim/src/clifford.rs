use crate::{Budget, SimError, budget::check};
use qasmkit_common::Span;
use qasmkit_ir::StandardGate;
use std::f64::consts::FRAC_PI_2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Clifford {
    H(usize),
    S(usize),
    Cx(usize, usize),
}

const MAX_ANGLE: f64 = 4096.0 * FRAC_PI_2;

// Accept only the canonical f64 product, with no tolerance for nearby angles.
// A remainder test rejects rounded products such as 11 * FRAC_PI_2.
fn turns(angle: f64, span: Span) -> Result<usize, SimError> {
    let k = (angle / FRAC_PI_2).round();
    if angle.abs() > MAX_ANGLE || angle != k * FRAC_PI_2 {
        return Err(unsupported(span));
    }
    // Keep the sign of a 2π rotation for controlled gates.
    Ok((k as i32).rem_euclid(8) as usize)
}

fn unsupported(span: Span) -> SimError {
    SimError::unsupported("gate or angles outside the supported Clifford subset", span)
}

pub(crate) fn decompose(
    gate: StandardGate,
    angles: &[f64],
    targets: &[usize],
    span: Span,
    budget: &mut Budget,
    out: &mut Vec<Clifford>,
) -> Result<(), SimError> {
    use Clifford::{Cx, H, S};
    use StandardGate as G;

    if angles.len() != gate.num_params()
        || targets.len() != gate.num_qubits()
        || angles
            .iter()
            .any(|a| !a.is_finite() || (gate != G::GPhase && a.abs() > MAX_ANGLE))
    {
        return Err(unsupported(span));
    }
    let mut emit = |op| -> Result<(), SimError> {
        budget.work(1)?;
        let len = out.len().checked_add(1).ok_or(SimError::Overflow)?;
        let max = budget.options.max_instructions;
        check("plan instructions", len as u64, max as u64)?;
        if len > out.capacity() {
            let extra = out.len().max(1).min(max - out.len());
            budget.charge(
                extra
                    .checked_mul(size_of::<Clifford>())
                    .ok_or(SimError::Overflow)?,
            )?;
            out.try_reserve_exact(extra)?;
        }
        out.push(op);
        Ok(())
    };
    fn phase(
        emit: &mut impl FnMut(Clifford) -> Result<(), SimError>,
        q: usize,
        n: usize,
    ) -> Result<(), SimError> {
        for _ in 0..n % 4 {
            emit(S(q))?;
        }
        Ok(())
    }

    if gate == G::GPhase || gate == G::Id {
        return Ok(());
    }
    let a = targets[0];
    match gate {
        G::H => emit(H(a)),
        G::S => emit(S(a)),
        G::Sdg => phase(&mut emit, a, 3),
        G::Z => phase(&mut emit, a, 2),
        G::P | G::Rz => phase(&mut emit, a, turns(angles[0], span)?),
        G::X | G::Y | G::Sx | G::Sxdg | G::Rx => {
            let n = match gate {
                G::Sx => 1,
                G::Sxdg => 3,
                G::Rx => turns(angles[0], span)?,
                _ => 2,
            };
            if n % 4 == 0 {
                return Ok(());
            }
            emit(H(a))?;
            phase(&mut emit, a, n)?;
            emit(H(a))?;
            if gate == G::Y {
                phase(&mut emit, a, 2)?;
            }
            Ok(())
        }
        G::U | G::Ry => {
            // U = Rz(phi) Ry(theta) Rz(lambda) up to global phase.
            let n = turns(angles[0], span)? % 4;
            let (phi, lambda) = if gate == G::U {
                (angles[1], angles[2])
            } else {
                (0., 0.)
            };
            if n == 0 || n == 2 {
                let rhs = if n == 0 { lambda } else { -lambda };
                let sum = phi + rhs;
                // FastTwoSum: reject a perturbation lost in the addition.
                let (large, small) = if phi.abs() >= rhs.abs() {
                    (phi, rhs)
                } else {
                    (rhs, phi)
                };
                if sum - large != small {
                    return Err(unsupported(span));
                }
                let z = turns(sum, span)?;
                if n == 2 {
                    emit(H(a))?;
                    phase(&mut emit, a, 2)?;
                    emit(H(a))?;
                    phase(&mut emit, a, 2)?;
                }
                return phase(&mut emit, a, z);
            }
            let left = turns(phi, span)?;
            let right = turns(lambda, span)?;
            // Ry(π/2) = H Z and Ry(-π/2) = Z H.
            phase(&mut emit, a, right + if n == 1 { 2 } else { 0 })?;
            emit(H(a))?;
            phase(&mut emit, a, left + if n == 3 { 2 } else { 0 })
        }
        G::Swap => {
            let b = targets[1];
            emit(Cx(a, b))?;
            emit(Cx(b, a))?;
            emit(Cx(a, b))
        }
        G::Cx | G::Cy | G::Cz | G::Crx | G::Cry | G::Crz | G::Cp => {
            let b = targets[1];
            if !angles.is_empty() {
                let n = turns(angles[0], span)?;
                if n % 2 != 0 {
                    return Err(unsupported(span));
                }
                // R_axis(kπ) = (-i)^k Pauli^k. The phase acts on the control.
                if gate != G::Cp {
                    phase(&mut emit, a, 4 - n / 2)?;
                }
                if n % 4 == 0 {
                    return Ok(());
                }
            }
            match gate {
                G::Cy | G::Cry => {
                    phase(&mut emit, b, 3)?;
                    emit(Cx(a, b))?;
                    emit(S(b))
                }
                G::Cz | G::Crz | G::Cp => {
                    emit(H(b))?;
                    emit(Cx(a, b))?;
                    emit(H(b))
                }
                _ => emit(Cx(a, b)),
            }
        }
        G::Rxx | G::Ryy | G::Rzz => {
            let b = targets[1];
            let n = turns(angles[0], span)?;
            if n % 4 == 0 {
                return Ok(());
            }
            // Change both axes to Z, rotate the parity, then undo.
            if gate != G::Rzz {
                for q in [a, b] {
                    if gate == G::Ryy {
                        phase(&mut emit, q, 3)?;
                    }
                    emit(H(q))?;
                }
            }
            emit(Cx(a, b))?;
            phase(&mut emit, b, n)?;
            emit(Cx(a, b))?;
            if gate != G::Rzz {
                for q in [a, b] {
                    emit(H(q))?;
                    if gate == G::Ryy {
                        emit(S(q))?;
                    }
                }
            }
            Ok(())
        }
        _ => Err(unsupported(span)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Complex, Statevector};
    use StandardGate::*;

    fn compare(gate: StandardGate, angles: &[f64]) {
        let mut budget = Budget::new(&Default::default(), Default::default());
        let mut ops = Vec::new();
        let targets = &[1, 0][..gate.num_qubits()];
        decompose(gate, angles, targets, Span::DUMMY, &mut budget, &mut ops).unwrap();
        // All columns must agree up to the same phase.
        let mut overlap = Complex::ZERO;
        for i in 0..4 {
            let mut data = vec![Complex::ZERO; 4];
            data[i] = Complex::ONE;
            let mut expected = Statevector::from_amplitudes(data.clone()).unwrap();
            let mut actual = Statevector::from_amplitudes(data).unwrap();
            expected.apply(gate, angles, targets).unwrap();
            for &op in &ops {
                match op {
                    Clifford::H(q) => actual.apply(H, &[], &[q]),
                    Clifford::S(q) => actual.apply(S, &[], &[q]),
                    Clifford::Cx(a, b) => actual.apply(Cx, &[], &[a, b]),
                }
                .unwrap();
            }
            for (x, y) in expected.amplitudes().iter().zip(actual.amplitudes()) {
                overlap = overlap + Complex::new(x.re, -x.im) * *y;
            }
        }
        assert!(
            (overlap.norm_squared() - 16.).abs() < 1e-11,
            "{gate:?} {angles:?}"
        );
    }

    #[test]
    fn matches_statevector_up_to_global_phase() {
        for gate in StandardGate::ALL {
            if gate.is_clifford() {
                compare(gate, &[]);
            }
        }
        compare(GPhase, &[0.123]);
        for k in -4..=4 {
            let angle = k as f64 * FRAC_PI_2;
            for gate in [P, Rx, Ry, Rz, Rxx, Ryy, Rzz] {
                compare(gate, &[angle]);
            }
            for gate in [Cp, Crx, Cry, Crz] {
                compare(gate, &[angle * 2.]);
            }
            compare(U, &[angle, FRAC_PI_2, -2. * FRAC_PI_2]);
        }
        compare(U, &[0., 0.123, -0.123]);
        compare(U, &[2. * FRAC_PI_2, 0.123, 0.123]);
    }

    #[test]
    fn quarter_turns_accept_only_canonical_products_within_bounds() {
        for k in -4096_i32..=4096 {
            let angle = f64::from(k) * FRAC_PI_2;
            assert_eq!(turns(angle, Span::DUMMY).unwrap(), k.rem_euclid(8) as usize);
            for near in [angle.next_down(), angle.next_up()] {
                assert!(turns(near, Span::DUMMY).is_err());
            }
        }
        for k in [-4097., 4097.] {
            assert!(turns(k * FRAC_PI_2, Span::DUMMY).is_err());
        }
        compare(Rx, &[11. * FRAC_PI_2]);
        compare(Crz, &[-11. * std::f64::consts::PI]);
    }

    #[test]
    fn rejects_non_cliffords_at_gate_span() {
        let span = Span::new(qasmkit_common::SourceId::new(3), 7, 20);
        let mut budget = Budget::new(&Default::default(), Default::default());
        let mut ops = Vec::new();
        for (gate, angles) in [
            (T, &[][..]),
            (Ch, &[]),
            (Ccx, &[]),
            (Cp, &[FRAC_PI_2]),
            (Rx, &[FRAC_PI_2.next_up()]),
            (Ry, &[f64::from_bits(1)]),
            (U, &[0., FRAC_PI_2, f64::from_bits(1)]),
            (Rzz, &[f64::INFINITY]),
            (Rz, &[FRAC_PI_2 * (1_u64 << 51) as f64]),
        ] {
            let targets = &[0, 1, 2][..gate.num_qubits()];
            assert!(
                matches!(decompose(gate,angles,targets,span,&mut budget,&mut ops),
                Err(SimError::Unsupported { span: found, .. }) if found == span)
            );
            assert!(ops.is_empty());
        }
    }

    #[test]
    fn expanded_instructions_are_bounded() {
        let mut budget = Budget::new(&Default::default(), Default::default());
        budget.options.max_instructions = 2;
        let mut ops = Vec::new();
        assert!(matches!(
            decompose(Swap, &[], &[0, 1], Span::DUMMY, &mut budget, &mut ops),
            Err(SimError::Limit {
                required: 3,
                limit: 2,
                ..
            })
        ));
    }
}
