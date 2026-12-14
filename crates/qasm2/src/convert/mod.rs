//! Conversion between verified OpenQASM 2 and language-independent IR.
mod lift;
mod lift_phase;
mod lower;
mod synth;

pub use lift::{FromIrError, FromIrOptions, FromIrOutput, PhaseLoss, from_ir};
pub use lower::{StdlibRecognition, ToIrError, ToIrOptions, to_ir};

impl crate::VerifiedProgram {
    /// Convert this verified program to verified IR with [`to_ir`].
    ///
    /// # Errors
    ///
    /// Returns the same conversion and verification errors as [`to_ir`].
    pub fn to_ir(&self, options: &ToIrOptions) -> Result<qasmkit_ir::VerifiedIr, ToIrError> {
        to_ir(self, options)
    }

    /// Convert this verified program to verified IR using default [`ToIrOptions`].
    ///
    /// # Errors
    ///
    /// Returns the same conversion and verification errors as [`to_ir`].
    pub fn to_ir_default(&self) -> Result<qasmkit_ir::VerifiedIr, ToIrError> {
        to_ir(self, &ToIrOptions::default())
    }
}

/// Convert a verified OpenQASM 2 program to verified IR using default [`ToIrOptions`].
///
/// # Errors
///
/// Returns the same conversion and verification errors as [`to_ir`].
pub fn to_ir_default(
    program: &crate::VerifiedProgram,
) -> Result<qasmkit_ir::VerifiedIr, ToIrError> {
    to_ir(program, &ToIrOptions::default())
}

/// Interpretation of primitive U, independent of the selected header.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub enum UGateConvention {
    /// Qiskit real-leading-entry convention (default for this bridge).
    #[default]
    Qiskit,
    /// OpenQASM 2 paper (arXiv:1707.03429 Eq. 2) SU(2) `U(theta, phi, lambda)` convention.
    /// Adds a global phase of `-phi/2 - lambda/2` to the IR `U`.
    /// Gate bodies emit the two corrections separately so that binding a large
    /// argument cannot round away the other rotation.
    SpecSu2,
}

/// The configured ceiling reached during conversion.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConversionLimitKind {
    /// Conversion work, including visited source expressions.
    Work,
    /// Instructions allowed by the expansion policy.
    ExpandedOps,
    /// Unique qubits across explicit barriers (counted per barrier).
    BarrierQubits,
    /// IR instruction count.
    Ops,
    /// IR operand count, including expression edges.
    Operands,
    /// Logical qubit pool.
    Qubits,
    /// IR blocks, including the entry.
    Blocks,
    /// IR expression pool.
    ExprNodes,
    /// IR declarations and gate formals.
    TableEntries,
    /// Emitted OpenQASM 2 statements during lifting.
    Statements,
}

struct Budget {
    kind: ConversionLimitKind,
    limit: usize,
    left: usize,
}
impl Budget {
    fn new(kind: ConversionLimitKind, limit: usize) -> Self {
        Self {
            kind,
            limit,
            left: limit,
        }
    }
}

// Reduce only phase contributions after scaling. Using % TAU on a large
// angle would amplify the rounding error in the f64 representation of TAU.
fn reduce_phase(angle: f64) -> f64 {
    if angle.abs() <= std::f64::consts::TAU {
        return angle;
    }
    let (sin, cos) = angle.sin_cos();
    sin.atan2(cos)
}
