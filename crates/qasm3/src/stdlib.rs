//! Mathematical definitions for the trusted, embedded `stdgates.inc`.
//!
//! The two release examples (spec/v3.0.0 and spec/v3.1.0) have the same
//! signatures. Both versions use the CNOT described in the language text
//! for `CX`. The example's controlled U would apply iX in the active block.
//! For `cu`, 3.0 follows its released example and 3.1 follows the explicit
//! matrix in source/language/standard_library.rst.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use qasmkit_common::Version;

/// Signature and mathematical identity of an embedded library gate.
/// A signature alone does not establish the origin of a user declaration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StandardGate {
    /// Case-sensitive source name.
    pub name: &'static str,
    /// Number of angle parameters.
    pub parameters: usize,
    /// Total qubit count, including controls.
    pub qubits: usize,
    operation: Operation,
}

/// Exact decomposition, including the phase inside any controls.
/// Leading operands are positive controls, followed by the target(s).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GateDecomposition {
    /// Apply exp(i phase) times the OpenQASM 3 built-in U to the last qubit
    /// when all controls are one. All angles are in radians.
    U {
        /// Number of controls.
        controls: usize,
        /// First U angle.
        theta: f64,
        /// Second U angle.
        phi: f64,
        /// Third U angle.
        lambda: f64,
        /// Phase in the active block only.
        phase: f64,
    },
    /// Exchange the last two qubits when all controls are one.
    Swap {
        /// Number of controls.
        controls: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    P,
    X,
    Y,
    Z,
    H,
    S,
    Sdg,
    T,
    Tdg,
    Sx,
    Rx,
    Ry,
    Rz,
    Cu30,
    Cu31,
    Swap,
    Id,
    U2,
    U3,
}

impl StandardGate {
    /// Evaluates this gate at the given angles in radians. Returns `None`
    /// for incorrect arity, non-finite angles or a non-finite phase.
    pub fn decomposition(&self, angles: &[f64]) -> Option<GateDecomposition> {
        use Operation::*;
        if angles.len() != self.parameters || !angles.iter().all(|a| a.is_finite()) {
            return None;
        }
        // U_Q3(t,p,l) already includes exp(i t/2).
        let (theta, phi, lambda, phase) = match (self.operation, angles) {
            (P, &[l]) => (0., 0., l, 0.),
            (X, []) => (PI, 0., PI, -FRAC_PI_2),
            (Y, []) => (PI, FRAC_PI_2, FRAC_PI_2, -FRAC_PI_2),
            (Z, []) => (0., 0., PI, 0.),
            (H, []) => (FRAC_PI_2, 0., PI, -FRAC_PI_4),
            (S, []) => (0., 0., FRAC_PI_2, 0.),
            (Sdg, []) => (0., 0., -FRAC_PI_2, 0.),
            (T, []) => (0., 0., FRAC_PI_4, 0.),
            (Tdg, []) => (0., 0., -FRAC_PI_4, 0.),
            (Sx, []) => (FRAC_PI_2, -FRAC_PI_2, FRAC_PI_2, 0.),
            (Rx, &[t]) => (t, -FRAC_PI_2, FRAC_PI_2, -t / 2.),
            (Ry, &[t]) => (t, 0., 0., -t / 2.),
            (Rz, &[l]) => (0., 0., l, -l / 2.),
            (Cu30, &[t, p, l, g]) => (t, p, l, g - t / 2.),
            (Cu31, &[t, p, l, g]) => (t, p, l, g),
            (Swap, []) => {
                return Some(GateDecomposition::Swap {
                    controls: self.qubits.checked_sub(2)?,
                });
            }
            (Id, []) => (0., 0., 0., 0.),
            (U2, &[p, l]) => (FRAC_PI_2, p, l, -p / 2. - l / 2. - FRAC_PI_4),
            (U3, &[t, p, l]) => (t, p, l, -p / 2. - l / 2. - t / 2.),
            _ => return None,
        };
        phase.is_finite().then_some(GateDecomposition::U {
            controls: self.qubits.checked_sub(1)?,
            theta,
            phi,
            lambda,
            phase,
        })
    }
}

const fn library(cu: Operation) -> [StandardGate; 32] {
    use Operation::*;
    const fn gate(
        name: &'static str,
        parameters: usize,
        qubits: usize,
        operation: Operation,
    ) -> StandardGate {
        StandardGate {
            name,
            parameters,
            qubits,
            operation,
        }
    }
    [
        gate("p", 1, 1, P),
        gate("x", 0, 1, X),
        gate("y", 0, 1, Y),
        gate("z", 0, 1, Z),
        gate("h", 0, 1, H),
        gate("s", 0, 1, S),
        gate("sdg", 0, 1, Sdg),
        gate("t", 0, 1, T),
        gate("tdg", 0, 1, Tdg),
        gate("sx", 0, 1, Sx),
        gate("rx", 1, 1, Rx),
        gate("ry", 1, 1, Ry),
        gate("rz", 1, 1, Rz),
        gate("cx", 0, 2, X),
        gate("cy", 0, 2, Y),
        gate("cz", 0, 2, Z),
        gate("cp", 1, 2, P),
        gate("crx", 1, 2, Rx),
        gate("cry", 1, 2, Ry),
        gate("crz", 1, 2, Rz),
        gate("ch", 0, 2, H),
        gate("cu", 4, 2, cu),
        gate("swap", 0, 2, Swap),
        gate("ccx", 0, 3, X),
        gate("cswap", 0, 3, Swap),
        gate("CX", 0, 2, X),
        gate("phase", 1, 1, P),
        gate("cphase", 1, 2, P),
        gate("id", 0, 1, Id),
        gate("u1", 1, 1, P),
        gate("u2", 2, 1, U2),
        gate("u3", 3, 1, U3),
    ]
}

pub(crate) fn gates(version: Version) -> &'static [StandardGate] {
    static V30: [StandardGate; 32] = library(Operation::Cu30);
    static V31: [StandardGate; 32] = library(Operation::Cu31);
    match (version.major, version.minor) {
        (3, None | Some(0)) => &V30,
        (3, Some(1)) => &V31,
        _ => &[],
    }
}

#[cfg(test)]
mod tests;
