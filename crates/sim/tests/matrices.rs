use qasmkit_common::Span;
use qasmkit_ir::{GateTarget, IrBuilder, Param, QubitId, StandardGate, VerifyOptions};
use qasmkit_sim::{Complex, OutputKind, Simulator, Statevector};
use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, FRAC_PI_4, TAU};

// Directly evaluate a local matrix entry, independent of the simulator's
// complex arithmetic, target offsets and in-place update order.
fn entry(gate: StandardGate, angles: [f64; 4], row: usize, col: usize) -> (f64, f64) {
    use StandardGate::*;
    let [theta, phi, lambda, gamma] = angles;
    let polar = |r: f64, a: f64| (r * a.cos(), r * a.sin());
    let (s, c) = (theta / 2.).sin_cos();
    let delta = |r, c| if r == c { (1., 0.) } else { (0., 0.) };
    let controlled = |inner: StandardGate| {
        let half = 1 << inner.num_qubits();
        if row < half || col < half {
            delta(row, col)
        } else {
            entry(inner, angles, row - half, col - half)
        }
    };
    match gate {
        GPhase => polar(1., theta),
        Id => delta(row, col),
        X => delta(row, col ^ 1),
        Y => (0., row as f64 - col as f64),
        Z => [(1., 0.), (0., 0.), (0., 0.), (-1., 0.)][2 * row + col],
        H => (
            if row * col == 1 {
                -FRAC_1_SQRT_2
            } else {
                FRAC_1_SQRT_2
            },
            0.,
        ),
        S | Sdg | T | Tdg | P => {
            let angle = match gate {
                S => FRAC_PI_2,
                Sdg => -FRAC_PI_2,
                T => FRAC_PI_4,
                Tdg => -FRAC_PI_4,
                _ => theta,
            };
            if row * col == 1 {
                polar(1., angle)
            } else {
                delta(row, col)
            }
        }
        Sx | Sxdg => (
            0.5,
            if (row == col) == (gate == Sx) {
                0.5
            } else {
                -0.5
            },
        ),
        U | Cu => {
            if gate == Cu && (row < 2 || col < 2) {
                return delta(row, col);
            }
            let phase = if gate == Cu { gamma } else { 0. };
            match (row % 2, col % 2) {
                (0, 0) => polar(c, phase),
                (0, 1) => polar(-s, phase + lambda),
                (1, 0) => polar(s, phase + phi),
                _ => polar(c, phase + lambda + phi),
            }
        }
        Rx | Ry | Rz | Rxx | Ryy | Rzz => {
            // exp(-i theta A/2) = c I - i s A, since A^2 = I.
            let pauli = match gate {
                Rx | Rxx => X,
                Ry | Ryy => Y,
                _ => Z,
            };
            let (a, b) = entry(pauli, angles, row % 2, col % 2);
            let (x, y) = if gate.num_qubits() == 2 {
                entry(pauli, angles, row / 2, col / 2)
            } else {
                (1., 0.)
            };
            (
                c * delta(row, col).0 + s * (a * y + b * x),
                -s * (a * x - b * y),
            )
        }
        Swap => delta(row, [0, 2, 1, 3][col]),
        Cx => controlled(X),
        Cy => controlled(Y),
        Cz => controlled(Z),
        Ch => controlled(H),
        Csx => controlled(Sx),
        Cp => controlled(P),
        Crx => controlled(Rx),
        Cry => controlled(Ry),
        Crz => controlled(Rz),
        Ccx => controlled(Cx),
        Cswap => controlled(Swap),
        _ => panic!("missing reference matrix for {gate:?}"),
    }
}

fn append(builder: &mut IrBuilder, gate: StandardGate, params: &[f64], targets: &[usize]) {
    let wires: Vec<_> = targets.iter().map(|&q| QubitId::new(q as u32)).collect();
    let args = params.iter().copied().map(Param::Float).collect();
    builder
        .entry()
        .gate(GateTarget::Standard(gate), args, &wires, Span::DUMMY)
        .unwrap();
}

fn evolve(builder: IrBuilder) -> Statevector {
    let simulator = Simulator::default();
    let ir = builder.build_verified(&VerifyOptions::default()).unwrap();
    let plan = simulator.compile(&ir, OutputKind::Statevector).unwrap();
    simulator.evolve(&plan).unwrap()
}

#[test]
fn all_standard_gate_columns_include_spectators_and_global_phase() {
    for gate in StandardGate::ALL {
        for order in [[0, 3, 1], [3, 0, 2]] {
            let targets = &order[..gate.num_qubits()];
            let local = |index: usize| {
                targets
                    .iter()
                    .fold(0usize, |acc, q| 2 * acc + ((index >> q) & 1))
            };
            let spectators = targets.iter().fold(15usize, |mask, q| mask ^ (1 << q));
            for angles in [[0.71, -0.37, 1.29, -0.23], [-TAU, 8.65, 2.13, -4.6]] {
                for col in 0..16 {
                    let mut basis = vec![Complex::new(0., 0.); 16];
                    basis[col] = Complex::new(1., 0.);
                    let mut state = Statevector::from_amplitudes(basis).unwrap();
                    state
                        .apply(gate, &angles[..gate.num_params()], targets)
                        .unwrap();
                    let mut builder = IrBuilder::new();
                    builder.add_qreg("q", 4, Span::DUMMY).unwrap();
                    for q in 0..4 {
                        if col & (1 << q) != 0 {
                            append(&mut builder, StandardGate::X, &[], &[q]);
                        }
                    }
                    append(&mut builder, gate, &angles[..gate.num_params()], targets);
                    let compiled = evolve(builder);
                    assert_eq!(compiled.amplitudes().len(), 16);
                    assert_eq!(state.amplitudes().len(), 16);
                    for (row, actual) in state.amplitudes().iter().enumerate() {
                        let expected = if (row ^ col) & spectators == 0 {
                            entry(gate, angles, local(row), local(col))
                        } else {
                            (0., 0.)
                        };
                        for (path, actual) in
                            [("apply", actual), ("evolve", &compiled.amplitudes()[row])]
                        {
                            assert!(
                                (actual.re - expected.0).abs() <= 1e-12
                                    && (actual.im - expected.1).abs() <= 1e-12,
                                "{path} {gate:?} {angles:?} {targets:?} ({row},{col}): {actual:?} vs {expected:?}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn deep_rotations_followed_by_their_inverse() {
    use StandardGate::*;
    let sequence: &[(StandardGate, &[usize])] = &[
        (Rx, &[2]),
        (Ryy, &[2, 0]),
        (Ry, &[1]),
        (Crx, &[0, 1]),
        (Rzz, &[1, 2]),
        (GPhase, &[]),
    ];
    for depth in [100, 1_000, 10_000] {
        let mut builder = IrBuilder::new();
        builder.add_qreg("q", 3, Span::DUMMY).unwrap();
        for (i, sign) in (0..depth)
            .map(|i| (i, 1.))
            .chain((0..depth).rev().map(|i| (i, -1.)))
        {
            let (gate, targets) = sequence[i % sequence.len()];
            append(
                &mut builder,
                gate,
                &[sign * (0.17 + (i % 17) as f64 * 0.13)],
                targets,
            );
        }
        let state = evolve(builder);
        let limit = (1e-12 + 32. * (2 * depth) as f64 * f64::EPSILON).min(1e-8);
        let drift = (state.norm_squared() - 1.).abs();
        let mut error = 0_f64;
        for (i, a) in state.amplitudes().iter().enumerate() {
            let expected = if i == 0 { 1. } else { 0. };
            error = error.max((a.re - expected).abs()).max(a.im.abs());
        }
        eprintln!("depth={depth} max_component_error={error:e} norm_squared_drift={drift:e}");
        assert!(error <= limit && drift <= limit);
    }
}

#[test]
fn compile_preserves_sub_tolerance_rotations_and_global_phase() {
    // Keep the tiny components on orthogonal axes so cancellation cannot hide either one.
    let angle = 1e-16;
    let mut builder = IrBuilder::new();
    builder.add_qreg("q", 1, Span::DUMMY).unwrap();
    append(&mut builder, StandardGate::Ry, &[angle], &[0]);
    append(&mut builder, StandardGate::GPhase, &[angle], &[]);
    let state = evolve(builder);
    let amplitudes = state.amplitudes();
    assert!((amplitudes[0].im - angle).abs() <= angle * f64::EPSILON);
    assert!((amplitudes[1].re - angle / 2.).abs() <= angle * f64::EPSILON);
}
