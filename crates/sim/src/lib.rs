//! Single- and double-precision CPU state-vector simulation, Pauli expectation
//! values, and Clifford stabilizer sampling for QasmKit IR.
//!
//! `qasmkit-sim` is a pure-Rust, zero-dependency, `#![forbid(unsafe_code)]`
//! simulator crate that compiles immutable [`qasmkit_ir::VerifiedIr`] circuits
//! into reusable [`ExecutionPlan`]s with upfront memory and work budgets. No
//! filesystem I/O is performed.
//!
//! # API Map
//!
//! - **Compilation & execution**: [`Simulator`], [`OutputKind`],
//!   [`ExecutionPlan`].
//! - **Parameter sweeps**: [`ParameterizedPlan`], [`ParameterSlot`],
//!   [`Simulator::compile_parameterized`], [`Simulator::compile_bound`].
//! - **Direct state manipulation**: [`State`], [`Statevector`] (`f64`),
//!   [`Statevector32`] (`f32`), [`Amplitude`], [`Complex`], [`Complex32`].
//! - **Observables**: [`Pauli`], [`PauliTerm`], [`Simulator::expectation`],
//!   [`Simulator::expectation_batch`], [`State::expectation`].
//! - **Sampling & results**: [`RunOptions`], [`SampleResult`],
//!   [`SampleMetadata`], [`SamplingAlgorithm`], [`ClassicalRegister`],
//!   [`BitString`].
//! - **Configuration & budgets**: [`CompileOptions`], [`Precision`],
//!   [`ResourceLimits`], [`ResourceEstimate`].
//! - **Errors**: [`SimError`] (with [`SimError::to_diagnostics`] emitting
//!   `SIM001` / `SIM002` or preserving underlying IR diagnostics).
//!
//! # Bit and Operand Order
//!
//! Logical qubit `0` is the least significant bit of a computational basis
//! index. Within a multi-qubit gate, the first target operand is the most
//! significant bit of the local matrix (for example, `Cx(q[0], q[2])` flips
//! bit `2` when bit `0` is `1`, mapping basis index `1` to `5`).
//!
//! Classical registers follow IR declaration order from least significant bit
//! upward; [`BitString`] displays the highest bit on the left while
//! [`BitString::words`] returns least-significant `u64` words first.
//!
//! # Precision, Optimizations, and Reproducibility
//!
//! Plans default to [`Precision::Double`], single-threaded execution, and all
//! opt-in optimizations disabled. Both the compiling and executing [`Simulator`]
//! instances contribute limits; the per-field minimum applies. On `wasm` targets
//! concurrency degrades to one thread.
//!
//! Fixed seeds reproduce identical shot sequences across thread counts,
//! [`CompileOptions::cache_prefix`], and [`CompileOptions::stabilizer_joint`].
//! Enabling [`CompileOptions::split_components`] assigns independent Philox
//! streams per component, preserving the joint distribution while changing
//! individual shots.
//!
//! # Examples
//!
//! Direct state-vector evolution without constructing IR:
//!
//! ```
//! use qasmkit_ir::StandardGate::{Cx, H};
//! use qasmkit_sim::Statevector;
//!
//! let mut state = Statevector::zero(3)?;
//! state.apply(H, &[], &[0])?;
//! state.apply(Cx, &[], &[0, 2])?;
//! assert!((state.probability(5)? - 0.5).abs() < 1e-12);
//! # Ok::<(), qasmkit_sim::SimError>(())
//! ```
//!
//! Compiling a verified IR circuit, checking resource budgets before allocation,
//! and sampling with a fixed seed:
//!
//! ```
//! use qasmkit_common::Span;
//! use qasmkit_ir::{GateTarget, IrBuilder, StandardGate};
//! use qasmkit_sim::{OutputKind, RunOptions, Simulator};
//!
//! let mut b = IrBuilder::new();
//! let s = Span::DUMMY;
//! let reg = b.add_qreg("q", 2, s)?;
//! let q0 = b.qubit(reg, 0, s)?;
//! let q1 = b.qubit(reg, 1, s)?;
//! let c = b.add_bit_reg("c", 2, s)?;
//! b.entry()
//!     .gate(GateTarget::Standard(StandardGate::H), vec![], &[q0], s)?
//!     .gate(GateTarget::Standard(StandardGate::Cx), vec![], &[q0, q1], s)?
//!     .measure(q0, Some(qasmkit_ir::ClbitRef::new(c, 0)), s)?
//!     .measure(q1, Some(qasmkit_ir::ClbitRef::new(c, 1)), s)?;
//! let ir = b.build_verified(&Default::default()).unwrap();
//!
//! let sim = Simulator::default();
//! let plan = sim.compile(&ir, OutputKind::Samples)?;
//! let mut run = RunOptions::default();
//! run.shots = 4096;
//! run.seed = 42;
//! sim.estimate_run_resources(&plan, &run)?.check()?;
//!
//! let result = sim.run(&plan, &run)?;
//! assert_eq!(result.metadata.evolutions, 1);
//! assert_eq!(result.counts.iter().map(|(_, n)| n).sum::<u64>(), run.shots);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Enabling opt-in optimizations, single precision, and multi-threading:
//!
//! ```
//! use qasmkit_sim::{CompileOptions, Precision, ResourceLimits, Simulator};
//!
//! let mut options = CompileOptions::default();
//! options.precision = Precision::Single;
//! options.fusion = true;
//! options.cache_prefix = true;
//! options.stabilizer_joint = true;
//! options.compress_qubits = true;
//! options.split_components = true;
//!
//! let mut limits = ResourceLimits::default();
//! limits.max_threads = 4;
//!
//! let _sim = Simulator::new(options, limits);
//! ```
#![forbid(unsafe_code)]
#![warn(missing_docs)]

mod binding;
mod budget;
mod clifford;
mod compile;
mod components;
mod condition;
mod draw;
mod error;
mod estimate;
mod expectation;
mod histogram;
mod kernel;
mod layout;
mod lower;
mod parallel;
mod program;
mod sampling;
mod stabilizer;
mod state;
mod tableau;
mod trajectory;
mod wide_index;

pub use binding::{ParameterSlot, ParameterizedPlan};
use budget::Budget;
pub use budget::{CompileOptions, Precision, ResourceEstimate, ResourceLimits};
pub use compile::{ExecutionPlan, OutputKind, Simulator};
pub use draw::SamplingAlgorithm;
pub use error::SimError;
pub use expectation::{Pauli, PauliTerm};
pub use kernel::{Amplitude, Complex, Complex32};
pub use sampling::{BitString, ClassicalRegister, RunOptions, SampleMetadata, SampleResult};
pub use state::{State, Statevector, Statevector32};
