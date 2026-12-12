//! Flat, language-independent circuit IR.
//!
//! Recommended usage layers:
//! - [`IrBuilder`]: checked incremental construction for SDKs, tests, and bindings.
//! - [`IrProgram`]: editable flat table representation for converters and passes.
//! - [`VerifiedIr`]: immutable validated circuit with cached [`IrCapabilities`]
//!   and [`IrProfile`] for downstream consumers.
//!
//! Use [`analyze_stats`] on the original circuit to count calls as written.
//! To count operations in a target basis, run [`inline_gates`] first and
//! analyze its result. Each pass has an independent work budget.
//!
//! # Bit and operand order
//!
//! Registers are little-endian. Index zero is the least significant bit,
//! and bit `q` of a state-vector index corresponds to logical qubit `q`.
//! In a gate's local matrix the first operand is the most significant bit.
//! For example, `Cx(q[0], q[2])` flips bit 2 when bit 0 is set, taking
//! state-vector index 1 to 5. See [`StandardGate`] for exact phases and
//! [`Modifier`] for control binding and the principal power branch.
//!
//! No source files are read in this crate.
//!
//! # Example
//!
//! ```
//! use qasmkit_common::Span;
//! use qasmkit_ir::{ClbitRef, GateTarget, IrBuilder, IrProfile, StandardGate, VerifyOptions};
//!
//! let mut b = IrBuilder::new();
//! let s = Span::DUMMY;
//! let reg = b.add_qreg("q", 2, s).unwrap();
//! let a = b.qubit(reg, 0, s).unwrap();
//! let z = b.qubit(reg, 1, s).unwrap();
//! let c = b.add_bit_reg("c", 2, s).unwrap();
//! b.entry()
//!     .gate(GateTarget::Standard(StandardGate::H), vec![], &[a], s).unwrap()
//!     .gate(GateTarget::Standard(StandardGate::Cx), vec![], &[a, z], s).unwrap()
//!     .measure(a, Some(ClbitRef::new(c, 0)), s).unwrap()
//!     .measure(z, Some(ClbitRef::new(c, 1)), s).unwrap();
//! let circuit = b.build_verified(&VerifyOptions::default()).unwrap();
//! assert_eq!(circuit.profile(), IrProfile::Static);
//!
//! let stats = qasmkit_ir::analyze_stats(&circuit, &Default::default()).unwrap();
//! assert_eq!(stats.measure_count, 2);
//! assert_eq!(stats.depth, qasmkit_ir::DepthEstimate::Exact(3));
//! ```

#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod builder;
mod capabilities;
mod error;
mod gate;
mod ids;
mod inline;
mod power;
mod program;
mod stats;
mod verify;

pub use builder::{BlockBuilder, IrBuilder};
pub use capabilities::{IrCapabilities, IrProfile};
pub use error::{IrError, VerifyOptions};
pub use gate::{
    Control, GateBarrierTargets, GateBodyOp, GateDef, GateDefKind, GateTarget, Modifier,
    StandardGate,
};
pub use ids::{BlockId, ExprId, GateId, GateParamId, GateQubitId, QubitId, QubitRegId, VarId};
pub use inline::{InlineBasis, InlineError, InlineLimitKind, InlineOptions, inline_gates};
pub use program::{
    AssignTarget, BarrierTargets, BinaryOp, Block, ClassicalType, ClassicalVar, ClbitRef, ExprNode,
    IoKind, IrProgram, MathFunc, Op, Param, QubitOperand, QubitReg, UnaryOp, VarScope,
};
pub use stats::{CircuitStats, DepthEstimate, StatsError, StatsOptions, analyze_stats};
pub use verify::VerifiedIr;
