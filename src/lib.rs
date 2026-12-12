//! QasmKit: a pure-Rust, zero-dependency OpenQASM frontend library.
//!
//! QasmKit is designed as reusable frontend infrastructure for quantum SDKs,
//! compilers, simulators, linters, and language servers (LSP):
//!
//! - **Decoupled frontends**: OpenQASM 2 ([`qasm2`]) and OpenQASM 3 ([`qasm3`])
//!   are implemented independently and share only version-agnostic primitives in
//!   [`common`].
//! - **Panic-free parsing & error recovery**: arbitrary malformed input produces
//!   structured diagnostics and partial ASTs instead of panicking.
//! - **No filesystem coupling**: `include` resolution is injected via
//!   [`common::IncludeResolver`], with embedded `qelib1.inc` presets ready for
//!   WASM, FFI, and sandboxed hosts.
//! - **Owned value semantics**: public ASTs, resolved programs, diagnostics, and
//!   options avoid borrowed lifetimes for clean PyO3 / WASM / C ABI bindings.
//!
//! # Crate Map
//!
//! - [`common`]: source maps, byte/line/UTF-16 positions, diagnostics and
//!   text/ANSI rendering, version representation, and `include` resolvers.
//! - [`qasm2`]: complete OpenQASM 2 frontend (lexer, parser, `include` expander,
//!   embedded `qelib1.inc`, semantic analyzer, broadcast expansion, builder, and
//!   canonical strict OpenQASM 2.0 emitter).
//! - [`qasm3`]: reserved crate for the upcoming OpenQASM 3 frontend.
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
/// OpenQASM 2 frontend (lexer, parser, expander, semantic analyzer, builder, and emitter).
pub use qasmkit_qasm2 as qasm2;
/// OpenQASM 3 frontend (reserved for upcoming implementation).
pub use qasmkit_qasm3 as qasm3;
