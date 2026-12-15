//! C11 ABI and C++17 header-only bindings for QasmKit.
//!
//! The crate is strictly split into two layers:
//! - [`core`]: `#![forbid(unsafe_code)]` pure-Rust facade implementing unified
//!   error handling, input/memory budgets, frontend workflows, IR access, and
//!   simulation orchestration.
//! - [`ffi`]: thin `extern "C"` boundary concentrating all `unsafe` pointer
//!   validation, `catch_unwind` panic isolation, and C11 ABI layouts.

#![warn(missing_docs)]

pub mod core;
pub mod ffi;
