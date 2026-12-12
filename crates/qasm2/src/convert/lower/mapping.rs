//! Exact substitutions for the two verified header revisions. The relative
//! phase of a controlled U belongs in its fourth argument or on its control wire.
use super::{Angle, Lower, Result, UGateConvention, push, reserved};
use crate as q;
use qasmkit_common::Span;
use qasmkit_ir::{GateTarget, Param, StandardGate};
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, FRAC_PI_8, PI};

#[derive(Clone, Copy)]
enum Arguments {
    Original,
    IgnoreFinite,
    U2,
    Cu3 { spec: bool },
}

/// An affine combination of source angles, or a fixed phase in radians.
#[derive(Clone, Copy)]
enum Phase {
    Fixed(f64),
    Linear(&'static [(usize, f64)]),
}
use Phase::{Fixed, Linear};

#[derive(Clone, Copy)]
pub(super) struct Recipe {
    pub target: GateTarget,
    args: Arguments,
    phase: Phase,
}

impl Recipe {
    pub fn new(target: GateTarget) -> Self {
        Self {
            target,
            args: Arguments::Original,
            phase: Fixed(0.),
        }
    }
    pub fn native_u(convention: UGateConvention) -> Self {
        Self {
            phase: if convention == UGateConvention::SpecSu2 {
                Linear(&[(1, -0.5), (2, -0.5)])
            } else {
                Fixed(0.)
            },
            ..Self::new(GateTarget::Standard(StandardGate::U))
        }
    }
    pub fn library(lib: q::Qelib1, name: &str, convention: UGateConvention) -> Option<Self> {
        use StandardGate::*;
        let su = convention == UGateConvention::SpecSu2;
        let correction = |phase| if su { phase } else { Fixed(0.) };
        let mut args = Arguments::Original;
        // The SU(2) correction is the sum of -(phi+lambda)/2 over
        // primitive U calls in the actual decomposition, including helpers.
        let (gate, phase) = match name {
            "u" | "u3" => return Some(Self::native_u(convention)),
            "u2" => {
                args = Arguments::U2;
                (U, correction(Linear(&[(0, -0.5), (1, -0.5)])))
            }
            "p" | "u1" => (P, correction(Linear(&[(0, -0.5)]))),
            "cx" => (Cx, Fixed(0.)),
            "id" => (Id, Fixed(0.)),
            "u0" => {
                args = Arguments::IgnoreFinite;
                (Id, Fixed(0.))
            }
            "x" => (X, correction(Fixed(-FRAC_PI_2))),
            "y" => (Y, correction(Fixed(-FRAC_PI_2))),
            "z" => (Z, correction(Fixed(-FRAC_PI_2))),
            "h" => (H, correction(Fixed(-FRAC_PI_2))),
            "s" => (S, correction(Fixed(-FRAC_PI_4))),
            "sdg" => (Sdg, correction(Fixed(FRAC_PI_4))),
            "t" => (T, correction(Fixed(-FRAC_PI_8))),
            "tdg" => (Tdg, correction(Fixed(FRAC_PI_8))),
            "rx" => (Rx, Fixed(0.)),
            "ry" => (Ry, Fixed(0.)),
            "rz" => (Rz, if su { Fixed(0.) } else { Linear(&[(0, 0.5)]) }),
            "sx" => (Sx, Fixed(-FRAC_PI_4)),
            "sxdg" => (Sxdg, Fixed(if su { -3. * FRAC_PI_4 } else { FRAC_PI_4 })),
            "cz" => (Cz, correction(Fixed(-PI))),
            "cy" => (Cy, Fixed(0.)),
            "swap" => (Swap, Fixed(0.)),
            // The header implements exp(i pi/4) CH before SU(2) corrections.
            "ch" => (Ch, Fixed(if su { -FRAC_PI_4 } else { FRAC_PI_4 })),
            "ccx" => (Ccx, correction(Fixed(-9. * FRAC_PI_8))),
            "cswap" => (Cswap, correction(Fixed(-9. * FRAC_PI_8))),
            "crx" => (Crx, Fixed(0.)),
            "cry" => (Cry, Fixed(0.)),
            "crz" => (Crz, Fixed(0.)),
            "cu1" | "cp" => (Cp, correction(Linear(&[(0, -0.25)]))),
            "cu3" => {
                let spec = lib == q::Qelib1::Spec;
                args = Arguments::Cu3 { spec };
                (
                    Cu,
                    if spec {
                        Fixed(0.)
                    } else {
                        correction(Linear(&[(1, -0.25), (2, -0.25)]))
                    },
                )
            }
            "csx" => (Csx, correction(Fixed(-9. * FRAC_PI_8))),
            "cu" => (Cu, correction(Linear(&[(1, -0.25), (2, -0.25), (3, -0.5)]))),
            "rxx" => (Rxx, if su { Fixed(-PI) } else { Linear(&[(0, -0.5)]) }),
            "rzz" => (Rzz, if su { Fixed(0.) } else { Linear(&[(0, 0.5)]) }),
            // Relative-phase and multi-controlled gates have no exact catalog entry.
            _ => return None,
        };
        Some(Self {
            target: GateTarget::Standard(gate),
            args,
            phase,
        })
    }
    /// Split generated symbolic phase sums before binding can round away
    /// a term. For spec cu3 the extra phase belongs on the control qubit.
    pub fn split_body_phase(mut self) -> (Self, StandardGate, &'static [(usize, f64)]) {
        if matches!(self.args, Arguments::Cu3 { spec: true }) {
            self.args = Arguments::Cu3 { spec: false };
            return (self, StandardGate::P, &[(1, -0.5), (2, -0.5)]);
        }
        if let Linear(terms) = self.phase {
            let (first, rest) = terms.split_at(1);
            self.phase = Linear(first);
            return (self, StandardGate::GPhase, rest);
        }
        (self, StandardGate::GPhase, &[])
    }
    // A symbolic or unevaluated u0 argument must survive until binding.
    pub fn requires_finite_argument(self) -> bool {
        matches!(self.args, Arguments::IgnoreFinite)
    }
    pub fn has_phase(self) -> bool {
        !matches!(self.phase, Fixed(0.))
    }
    pub fn param_count(self, original: usize) -> usize {
        match self.args {
            Arguments::Original => original,
            Arguments::IgnoreFinite => 0,
            Arguments::U2 => 3,
            Arguments::Cu3 { .. } => 4,
        }
    }
    pub fn parameters(
        self,
        lower: &mut Lower<'_>,
        angles: &[Angle<'_>],
        span: Span,
    ) -> Result<(Vec<Param>, Option<Param>)> {
        let mut params = reserved(self.param_count(angles.len()), span)?;
        if matches!(self.args, Arguments::U2) {
            push(&mut params, Param::Float(FRAC_PI_2), span)?;
        }
        for &arg in angles {
            if !self.requires_finite_argument() {
                params.push(lower.angle(arg, span)?);
            }
        }
        if let Arguments::Cu3 { spec } = self.args {
            let gamma = if spec {
                lower.linear(angles, &[(1, -0.5), (2, -0.5)], span)?
            } else {
                Param::Float(0.)
            };
            push(&mut params, gamma, span)?;
        }
        let phase = match self.phase {
            Fixed(0.) => None,
            Fixed(x) => Some(Param::Float(x)),
            Linear(terms) => Some(lower.linear(angles, terms, span)?),
        };
        Ok((params, phase))
    }
}
