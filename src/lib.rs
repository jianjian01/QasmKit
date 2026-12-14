//! QasmKit provides Rust frontends for OpenQASM 2.0, 3.0, and 3.1 and a shared circuit IR.
//!
//! QasmKit is designed as reusable frontend infrastructure for quantum SDKs,
//! compilers, simulators, linters, and language servers (LSP):
//!
//! - **Decoupled frontends**: OpenQASM 2 ([`qasm2`]) and OpenQASM 3 ([`qasm3`])
//!   are implemented independently and do not depend on each other.
//! - **Error recovery**: parsers report structured diagnostics and retain partial
//!   syntax where recovery is possible. Configurable limits bound frontend work.
//! - **No filesystem coupling**: `include` resolution is injected via
//!   [`common::IncludeResolver`], with embedded `qelib1.inc` and `stdgates.inc` support for
//!   WASM, FFI, and sandboxed hosts.
//! - **Owned value semantics**: public ASTs, resolved programs, diagnostics, and
//!   options avoid borrowed lifetimes for clean PyO3 / WASM / C ABI bindings.
//!
//! # Crate Map
//!
//! - [`common`]: source maps, byte/line/UTF-16 positions, diagnostics and
//!   text/ANSI rendering, version representation, and `include` resolvers.
//! - [`ir`]: language-independent circuits, construction, verification,
//!   gate inlining, basis decomposition, and circuit statistics.
//! - [`qasm2`]: OpenQASM 2.0 frontend (lexer, parser, `include` expander,
//!   embedded `qelib1.inc`, semantic analyzer, broadcast expansion, builder, and
//!   canonical strict OpenQASM 2.0 emitter),
//!   with IR conversion via [`qasm2::to_ir`] and [`qasm2::from_ir`].
//! - [`qasm3`]: OpenQASM 3.0 and 3.1 frontend (lossless lexer,
//!   recoverable parser, include expansion, embedded `stdgates.inc`, classical
//!   types/arrays/control-flow, subroutines, timing, calibration boundaries,
//!   builder, and canonical emitter). Calibration bodies are preserved as opaque text.
//!   [`qasm3::to_ir`] and [`qasm3::from_ir`] convert the supported circuit subset,
//!   including restricted measurement feedback. The default lowering options
//!   require explicit qubit initialization.
//!
//! For ideal CPU simulation, Pauli expectation values, and Clifford stabilizer
//! sampling, the workspace also provides the standalone `qasmkit-sim` crate
//! (not re-exported by `qasmkit`; add it directly as a dependency when needed).
//!
//! # Examples
//!
//! Parsing, verifying, and inspecting an OpenQASM 2 circuit with built-in
//! `qelib1.inc` support:
//!
//! ```
//! use qasmkit::common::RenderOptions;
//! use qasmkit::qasm2::{self, ExpandedOp};
//!
//! let src = r#"
//! OPENQASM 2.0;
//! include "qelib1.inc";
//! qreg q[2];
//! creg c[2];
//! h q[0];
//! cx q[0], q[1];
//! measure q -> c;
//! "#;
//!
//! let out = qasm2::analyze("bell.qasm", src);
//! let Some(verified) = out.verified() else {
//!     panic!("{}", out.render_diagnostics_with(&RenderOptions::rich()));
//! };
//!
//! assert_eq!(verified.total_qubits(), 2);
//! assert_eq!(verified.total_clbits(), 2);
//!
//! let mut expanded_count = 0;
//! for op in verified.operations() {
//!     let group = verified.collect_expanded(op, 1024).unwrap();
//!     for item in group.ops {
//!         if matches!(item, ExpandedOp::GateCall { .. } | ExpandedOp::Measure { .. }) {
//!             expanded_count += 1;
//!         }
//!     }
//! }
//! assert_eq!(expanded_count, 4);
//! ```
//!
//! Inlining a custom gate, measuring logical depth, and exporting the result:
//!
//! ```
//! use qasmkit::{ir, qasm2};
//!
//! let src = "OPENQASM 2.0; gate pair a,b { U(pi/2,0,pi) a; CX a,b; } qreg q[2]; pair q[0],q[1];";
//! let parsed = qasm2::analyze("pair.qasm", src);
//! let circuit = qasm2::to_ir(parsed.verified().unwrap(), &Default::default()).unwrap();
//! let flat = ir::inline_gates(&circuit, &Default::default()).unwrap();
//! let stats = ir::analyze_stats(&flat, &Default::default()).unwrap();
//! assert_eq!(stats.depth, ir::DepthEstimate::Exact(2));
//! let lifted = qasm2::from_ir(&flat, &Default::default()).unwrap();
//! let text = qasm2::emit(&lifted.into_program()).unwrap();
//! assert!(qasm2::analyze("flat.qasm", &text).verified().is_some());
//! ```
//!
//! Resolving custom `include` files in memory and normalizing lenient source
//! into strict OpenQASM 2.0:
//!
//! ```
//! use qasmkit::common::MemoryIncludeResolver;
//! use qasmkit::qasm2::{self, AnalyzeOptions, EmitOptions};
//!
//! let mut resolver = MemoryIncludeResolver::new();
//! resolver.insert("helpers.inc", "gate prep a { h a; }");
//!
//! let src = "include 'qelib1.inc'; include 'helpers.inc'; qreg q[1]; prep q[0];";
//! let out = qasm2::analyze_with_options("main.qasm", src, &resolver, &AnalyzeOptions::relaxed());
//! let verified = out.verified().expect("valid circuit");
//!
//! let strict = qasm2::emit_resolved(verified, &EmitOptions::default()).unwrap();
//! assert!(strict.starts_with("OPENQASM 2.0;\n"));
//! assert!(strict.contains("gate prep a {"));
//! ```
//!
//! Constructing a circuit programmatically with [`qasm2::ProgramBuilder`]:
//!
//! ```
//! use qasmkit::qasm2::{self, Argument, Expr, ProgramBuilder};
//!
//! let mut b = ProgramBuilder::new();
//! b.include("qelib1.inc")
//!     .qreg("q", 1)
//!     .call("rx", vec![Expr::div(Expr::pi_lit(), Expr::int(4))], vec![Argument::indexed("q", 0)]);
//!
//! let qasm = qasm2::emit(&b.build()).unwrap();
//! assert!(qasm.contains("rx(pi / 4) q[0];"));
//! ```

#![warn(missing_docs)]

/// Shared version-agnostic primitives (spans, source maps, diagnostics, `include` resolvers).
pub use qasmkit_common as common;
/// Language-independent circuit representation and validation.
pub use qasmkit_ir as ir;
/// OpenQASM 2 frontend (lexer, parser, expander, semantic analyzer, builder, emitter, and IR conversion).
pub use qasmkit_qasm2 as qasm2;
/// OpenQASM 3.0 and 3.1 frontend with circuit-subset IR conversion.
pub use qasmkit_qasm3 as qasm3;

mod workflow;
pub use workflow::{
    WorkflowError, detect_version, normalize, qasm2_to_qasm3, qasm3_to_qasm2, to_ir,
};
