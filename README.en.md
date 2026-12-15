# QasmKit

[![Release](https://github.com/jianjian01/QasmKit/actions/workflows/release.yml/badge.svg)](https://github.com/jianjian01/QasmKit/actions/workflows/release.yml)

[简体中文](./README.md) | English

QasmKit is a pure-Rust OpenQASM 2.0, 3.0, and 3.1 frontend and circuit toolchain. It provides error-recovering parsing, semantic analysis and diagnostics, a language-independent circuit IR, gate inlining and basis decomposition, CPU simulation, and Rust, Python, WebAssembly, C / C++, and CLI entry points.

You can adopt only the stage you need via individual crates or APIs, or use the `qasmkit` crate / `qasmkit` CLI for end-to-end workflows.

## Quick Start

Install the CLI (requires Rust 1.91 or newer; the installed binary is named `qasmkit`):

```sh
cargo install qasmkit-cli
```

Save the following program as `bell.qasm`:

```qasm
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
```

Then run:

```sh
qasmkit check --strict bell.qasm
qasmkit sample bell.qasm --shots 1024 --seed 42
qasmkit convert --to qasm3 bell.qasm
```

`check` performs parsing, `include` expansion, and semantic analysis; `sample` lowers the executable circuit to IR and samples bitstrings (`00` and `11`); `convert` emits OpenQASM 3 via the IR. Run `qasmkit --help` for all subcommands, or see the [CLI Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/cli.md).

## Rust Usage

```sh
cargo add qasmkit
# Add qasmkit-sim separately for sampling, statevector, or expectation values:
cargo add qasmkit-sim
```

`qasmkit-sim` is a separate dependency. The following example converts OpenQASM 2 source into OpenQASM 3 and lowers it into a verified IR circuit:

```rust
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = r#"
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0], q[1];
measure q -> c;
"#;

    let qasm3 = qasmkit::qasm2_to_qasm3(source)?;
    let circuit = qasmkit::to_ir(&qasm3)?;
    assert_eq!(circuit.num_qubits(), 2);

    Ok(())
}
```

`qasmkit` re-exports `common`, `ir`, `qasm2`, and `qasm3`; `qasmkit-qasm2`, `qasmkit-qasm3`, `qasmkit-ir`, and `qasmkit-sim` can also be used independently. See [Rust Getting Started](https://github.com/jianjian01/QasmKit/blob/main/docs/getting-started.md) and the [IR Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/ir.md).

## Python Usage

The Python bindings require CPython 3.11 or newer:

```sh
python -m pip install qasmkit
```

```python
import qasmkit as q

circuit = q.loads_circuit("""
OPENQASM 3.0;
include "stdgates.inc";
qubit[2] q;
bit[2] c;
reset q;
h q[0];
cx q[0], q[1];
c = measure q;
""")
print(circuit.sample(shots=1024, seed=42))
```

The Python package also exposes parsing, symbol inspection, source editing, and frontend extension APIs; `Circuit` supports statistics, sampling, statevector, expectation values, gate inlining, and QASM emission. See the [Python Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/python.md).

## Capabilities

- **Parsing & Analysis**: `lex`, `parse`, and `analyze` provide tokenization, error-recovering syntax trees, semantic checking, and source-mapped diagnostics suited for editors, linters, and IDEs. Both dialect frontends are implemented independently; `IncludeResolver` is host-injected, `qelib1.inc` and `stdgates.inc` are embedded, and the core crates do not read the filesystem directly.
- **Construction & Emission**: Each dialect provides `ProgramBuilder` and `emit` / `emit_resolved` for programmatic AST construction and canonical source generation.
- **IR Conversion & Transforms**: `to_ir` and `from_ir` convert between dialect frontends and IR; the root crate also provides one-step helpers (`qasmkit::to_ir`, `qasm2_to_qasm3`, `qasm3_to_qasm2`, `normalize`). The IR supports verification, gate inlining, basis decomposition, capability queries, and circuit statistics.
- **CPU Simulation**: `qasmkit-sim` provides statevector evolution, Pauli expectation values, static and dynamic sampling, Clifford stabilizer sampling, and parameter sweeps.
- **CLI & Language Bindings**: The CLI covers checking, statistics, sampling, statevector, expectation values, normalization, expansion, decomposition, and dialect conversion; Python, WebAssembly (JS/TS and WASI Preview 2), and C11 / C++17 bindings expose a consistent API from source analysis and IR construction to simulation.

## Frontend Analysis & Diagnostics

`lex`, `parse`, and `analyze` return tokens, partial error-recovered ASTs, and full semantic results respectively. Even when analysis fails, expanded sources and partial symbol tables remain available, with diagnostics carrying spans across `include` boundaries—ideal for editors, linters, and code generators.

The example below injects an in-memory include file with `MemoryIncludeResolver`, analyzes an OpenQASM 3 program, and renders rich diagnostics on failure:

```rust
use qasmkit::common::{MemoryIncludeResolver, RenderOptions, render_diagnostics_with};
use qasmkit::qasm3::{self, AnalyzeOptions, StdlibPolicy};

fn main() {
    let mut resolver = MemoryIncludeResolver::new();
    resolver.insert("lib/bell.inc", "gate bell a, b { h a; cx a, b; }\n");

    let source = r#"
OPENQASM 3.0;
include "stdgates.inc";
include "lib/bell.inc";
qubit[2] q;
reset q;
bell q[0], q[1];
"#;

    let mut options = AnalyzeOptions::default();
    options.stdlib = StdlibPolicy::BuiltinFirst;
    let output = qasm3::analyze_with_options("main.qasm", source, &resolver, &options);

    if let Some(program) = output.verified() {
        println!("Symbols: {}", program.resolved().symbols.len());
    } else {
        eprintln!(
            "{}",
            render_diagnostics_with(
                &output.diagnostics,
                &output.expansion().sources,
                &RenderOptions::rich(),
            )
        );
    }
}
```

`IncludeResolver` can be backed by disk, a virtual filesystem, or a host cache, using the same interface for both OpenQASM 2 and OpenQASM 3. The corresponding Python entry points are `q.lex`, `q.parse`, and `q.analyze`, and the CLI equivalent is `qasmkit check`.

## Scope & Boundaries

- **OpenQASM 2.0**: Supports `qelib1.inc`, `include` expansion, permissive/strict presets, canonical emission, and bidirectional IR conversion; lifting back to QASM 2 enforces gate representability and global phase constraints.
- **OpenQASM 3.0 / 3.1**: The frontend covers types, control flow, subroutines, timing, and calibrations; **lowering to executable IR covers only the executable circuit subset**, including restricted measurement-feedback `if` blocks. Loops, timing, calibrations, and similar constructs do not lower into IR.
- **QASM 3 Initialization**: Passing semantic analysis does not guarantee lowering succeeds. By default, lowering requires proving that qubits and classical storage are initialized (for example, via explicit `reset` before gate operations).
- **IR Is Not Always Liftable to QASM**: A `VerifiedIr` passing IR verification is not guaranteed to be representable in OpenQASM. The IR is intentionally broader than a single source dialect (e.g., general boolean conditions or real expressions over gate parameters); unsupported constructs return an explicit diagnostic in `from_ir` (typically `Q3C001`) instead of silently emitting non-equivalent source.
- **Emission vs. Semantic Checking**: `ProgramBuilder` and `emit` construct ASTs and format syntax; run the corresponding `analyze` pass if you need to verify dialect semantics on generated code.

Detailed compatibility matrices, conversion rules, and rejection lists:

- **OpenQASM 2.0**: [Compatibility](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/compatibility.md) · [IR Conversion](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm2/ir-conversion.md)
- **OpenQASM 3.0 / 3.1**: [Compatibility](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/compatibility.md) · [IR Conversion](https://github.com/jianjian01/QasmKit/blob/main/docs/qasm3/ir-conversion.md)

## Documentation

| Goal | Start Here |
| --- | --- |
| Check, convert, inspect, or sample from a terminal or CI | [CLI Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/cli.md) |
| Analyze, construct, or run circuits in Rust | [Rust Getting Started](https://github.com/jianjian01/QasmKit/blob/main/docs/getting-started.md) |
| Process source, edit code, or sample in Python | [Python Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/python.md) |
| Analyze, convert, or simulate circuits in browsers, Node.js, or WASI | [WebAssembly Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/wasm.md) |
| Analyze, traverse IR, or run simulations from C11 or C++17 | [C / C++ Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/c-cpp.md) |
| Understand the IR, gate inlining, or basis decomposition | [IR Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/ir.md) |
| Run statevector, sampling, expectation values, or parameter sweeps | [CPU Simulation Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/sim.md) |
| Browse all guides and references | [Documentation Index](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md) |

To inspect Rust types, method signatures, and diagnostics locally, run `cargo doc --workspace --no-deps --open`.

## Workspace Structure

| Crate | Responsibility |
| --- | --- |
| `qasmkit` | Unified Rust facade re-exporting `common`, `ir`, `qasm2`, and `qasm3` |
| `qasmkit-common` | Source spans, diagnostics, UTF-16 line/column mapping, and `include` abstractions |
| `qasmkit-qasm2` / `qasmkit-qasm3` | Standalone dialect parsing, analysis, emission, and IR conversion |
| `qasmkit-ir` | Language-independent circuit construction, verification, inlining, decomposition, and stats |
| `qasmkit-sim` | Standalone Rust dependency for statevector, Pauli expectation, static/dynamic sampling, Clifford stabilizer sampling, and parameter sweeps |
| `qasmkit-cli` | Builds the `qasmkit` CLI executable |
| `qasmkit-python` | PyO3 bindings building the Python `qasmkit` package |
| `qasmkit-wasm` | WebAssembly bindings for JS/TS (browsers / Node.js / Edge) and WASI Preview 2 |
| `qasmkit-c` | Stable C11 ABI (`cdylib` / `staticlib`) and header-only C++17 wrapper with CMake / `pkg-config` integration |

The core Rust libraries depend only on `std` and workspace crates. The CLI uses `rustix` for Unix file access; the Python, WASM, and C / C++ bindings connect to the core crates via PyO3, `wasm-bindgen` / `wit-bindgen`, and the C11 FFI respectively.

## Development & Verification

```sh
cargo test --locked --workspace
cargo clippy --locked --workspace --all-targets
cargo fmt --all -- --check
cargo doc --locked --workspace --no-deps
python3 scripts/verify-doc-examples.py
```

For building and verifying Python wheels, WebAssembly artifacts, and C / C++ bindings, see the [Python Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/python.md), [WebAssembly Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/wasm.md), and [C / C++ Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/c-cpp.md). Contributors should review [AGENTS.md](https://github.com/jianjian01/QasmKit/blob/main/AGENTS.md) first.

## References

- [OpenQASM](https://github.com/openqasm/openqasm)
- [Microsoft QDK](https://github.com/microsoft/qdk) · [qdk_openqasm](https://github.com/microsoft/qdk/blob/main/source/qdk_openqasm/README.md)

## License

Licensed under the Apache-2.0 License. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
