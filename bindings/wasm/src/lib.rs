//! WebAssembly bindings for QasmKit supporting both JS/TS (`--features js`)
//! and WASI Preview 2 Components (`--features wasi`).
//!
//! The pure-Rust [`core`] module is always compiled with `#![forbid(unsafe_code)]`
//! so host-side `cargo test --locked --workspace` exercises all shared logic
//! without requiring WASM linkers.

#![warn(missing_docs)]

#[cfg(all(feature = "js", feature = "wasi"))]
compile_error!("features `js` and `wasi` are mutually exclusive; build each target separately");

/// Pure-Rust shared facade used by both JS/TS and WASI bindings.
pub mod core;

#[cfg(feature = "js")]
#[allow(missing_docs)]
mod js;

#[cfg(feature = "wasi")]
#[allow(missing_docs)]
mod wasi;
