//! Frontend C11 ABI types and functions (version detection, include callback,
//! analysis, verified programs, normalization, and QASM 2 <-> QASM 3 conversion).

use std::ffi::c_void;
use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use qasmkit_common::IncludeError;

use crate::core::frontend::{
    AnalysisResult, AnalyzeMode, AnalyzeOptions, ConvertOptions, DynamicIncludeFn, EmitOptionsData,
    LowerOptions, Program, analyze, detect_version, normalize, qasm2_to_qasm3, qasm3_to_qasm2,
};
use crate::core::{
    DEFAULT_MAX_BYTES, DEFAULT_MAX_DIAGNOSTICS, DEFAULT_MAX_INCLUDES,
    DEFAULT_MAX_TOTAL_INCLUDE_BYTES, InputLimits, QasmError,
};

use super::ir::{
    QkCircuit, QkToQasm2Options, QkToQasm3Options, to_qasm2_options_to_core,
    to_qasm3_options_to_core,
};
use super::{
    OptionsStruct, QK_STATUS_INVALID_ARGUMENT, QK_STATUS_OK, QK_VERSION_AUTO,
    QkDiagnosticLabelView, QkDiagnosticView, QkError, QkStatus, QkStrView, QkString, QkVersion,
    clear_out_ptr, clear_out_string, ffi_try_status, ffi_try_with_err, fill_diagnostic_label_view,
    fill_diagnostic_note_view, fill_diagnostic_view, init_options_struct, read_options_struct,
    str_view_to_str, version_from_core, version_to_core,
};

/// Strictness preset for frontend analysis.
pub type QkAnalyzeMode = u32;
/// Strict OpenQASM specification checking (default).
pub const QK_ANALYZE_STRICT: QkAnalyzeMode = 0;
/// Relaxed OpenQASM 2 compatibility preset.
pub const QK_ANALYZE_RELAXED: QkAnalyzeMode = 1;

/// Status returned by a [`QkIncludeCallback`].
pub type QkIncludeStatus = u32;
/// Include file was found and content was written to [`QkIncludeSink`].
pub const QK_INCLUDE_FOUND: QkIncludeStatus = 0;
/// Include file was not found.
pub const QK_INCLUDE_NOT_FOUND: QkIncludeStatus = 1;
/// Access to the include file was denied.
pub const QK_INCLUDE_PERMISSION_DENIED: QkIncludeStatus = 2;
/// Requested include path is invalid.
pub const QK_INCLUDE_INVALID_PATH: QkIncludeStatus = 3;
/// Other host-side error occurred while resolving the include.
pub const QK_INCLUDE_OTHER_ERROR: QkIncludeStatus = 4;

/// Opaque sink passed to [`QkIncludeCallback`] for copying resolved include
/// contents or error details into Rust-owned storage.
pub struct QkIncludeSink {
    content: Option<String>,
    error_detail: Option<String>,
    max_bytes: usize,
}

/// Host callback for dynamic `include` resolution.
///
/// Invoked synchronously only during the enclosing frontend call. Pointers passed
/// into the callback must not be retained after it returns.
pub type QkIncludeCallback = Option<
    unsafe extern "C" fn(
        path: QkStrView,
        requester_id: QkStrView,
        user_data: *mut c_void,
        sink: *mut QkIncludeSink,
    ) -> QkIncludeStatus,
>;

/// Single static virtual include entry `(path, content)`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkIncludeEntry {
    /// Relative virtual file path.
    pub path: QkStrView,
    /// UTF-8 file contents.
    pub content: QkStrView,
}

/// Forward-compatible input size and diagnostic limits.
///
/// Callers must set `struct_size = sizeof(QkInputLimits)` and initialize via
/// [`qk_input_limits_init`].
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkInputLimits {
    /// Size of this struct in bytes (`sizeof(QkInputLimits)`).
    pub struct_size: usize,
    /// Maximum root source size in UTF-8 bytes (default 8 MiB).
    pub max_bytes: usize,
    /// Maximum combined include size in UTF-8 bytes (default 16 MiB).
    pub max_total_include_bytes: usize,
    /// Maximum number of resolved includes (default 256).
    pub max_includes: usize,
    /// Maximum number of diagnostics retained per call (default 1024).
    pub max_diagnostics: usize,
}

impl OptionsStruct for QkInputLimits {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        Self {
            struct_size: size_of::<Self>(),
            max_bytes: DEFAULT_MAX_BYTES,
            max_total_include_bytes: DEFAULT_MAX_TOTAL_INCLUDE_BYTES,
            max_includes: DEFAULT_MAX_INCLUDES,
            max_diagnostics: DEFAULT_MAX_DIAGNOSTICS,
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Forward-compatible options for frontend analysis (`qk_analyze`).
///
/// Callers must set `struct_size = sizeof(QkAnalyzeOptions)` and initialize via
/// [`qk_analyze_options_init`].
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkAnalyzeOptions {
    /// Size of this struct in bytes (`sizeof(QkAnalyzeOptions)`).
    pub struct_size: usize,
    /// Explicit OpenQASM version (`QK_VERSION_AUTO` to auto-detect).
    pub version: QkVersion,
    /// Strictness mode (`QK_ANALYZE_STRICT` or `QK_ANALYZE_RELAXED`).
    pub mode: QkAnalyzeMode,
    /// Display filename shown in diagnostics (empty -> `"main.qasm"`).
    pub filename: QkStrView,
    /// Canonical virtual root identifier (empty -> `filename` or `"main.qasm"`).
    pub source_id: QkStrView,
    /// Static virtual include table (checked before `include_callback`).
    pub static_includes: *const QkIncludeEntry,
    /// Number of entries in `static_includes`.
    pub static_include_count: usize,
    /// Optional dynamic include resolver callback.
    pub include_callback: QkIncludeCallback,
    /// Opaque user data pointer passed to `include_callback`.
    pub include_user_data: *mut c_void,
    /// Optional input size and diagnostic limits (`NULL` uses defaults).
    pub limits: *const QkInputLimits,
}

impl OptionsStruct for QkAnalyzeOptions {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        Self {
            struct_size: size_of::<Self>(),
            version: QK_VERSION_AUTO,
            mode: QK_ANALYZE_STRICT,
            filename: QkStrView::EMPTY,
            source_id: QkStrView::EMPTY,
            static_includes: ptr::null(),
            static_include_count: 0,
            include_callback: None,
            include_user_data: ptr::null_mut(),
            limits: ptr::null(),
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Forward-compatible options for lowering a verified program into IR (`qk_program_to_ir`).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkLowerOptions {
    /// Size of this struct in bytes (`sizeof(QkLowerOptions)`).
    pub struct_size: usize,
    /// Whether `max_ops` overrides the default.
    pub has_max_ops: bool,
    /// Maximum operations allowed during lowering.
    pub max_ops: u64,
    /// Whether `max_work` overrides the default.
    pub has_max_work: bool,
    /// Maximum work budget during lowering.
    pub max_work: u64,
    /// Whether `allow_uninitialized` overrides the default.
    pub has_allow_uninitialized: bool,
    /// Assume qubits start in `|0>` instead of requiring explicit reset (OpenQASM 3).
    pub allow_uninitialized: bool,
}

impl OptionsStruct for QkLowerOptions {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        Self {
            struct_size: size_of::<Self>(),
            has_max_ops: false,
            max_ops: 0,
            has_max_work: false,
            max_work: 0,
            has_allow_uninitialized: false,
            allow_uninitialized: false,
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Forward-compatible options for canonical source emission (`qk_program_emit` / `qk_normalize`).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkEmitOptions {
    /// Size of this struct in bytes (`sizeof(QkEmitOptions)`).
    pub struct_size: usize,
    /// Whether `inline_includes` overrides the default.
    pub has_inline_includes: bool,
    /// Inline non-standard included files when emitting OpenQASM 3.
    pub inline_includes: bool,
    /// Whether `preserve_stdlib_include` overrides the default.
    pub has_preserve_stdlib_include: bool,
    /// Preserve `include "stdgates.inc";` when emitting OpenQASM 3.
    pub preserve_stdlib_include: bool,
    /// Whether `max_bytes` overrides the default.
    pub has_max_bytes: bool,
    /// Maximum UTF-8 output bytes.
    pub max_bytes: u64,
}

impl OptionsStruct for QkEmitOptions {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        Self {
            struct_size: size_of::<Self>(),
            has_inline_includes: false,
            inline_includes: false,
            has_preserve_stdlib_include: false,
            preserve_stdlib_include: true,
            has_max_bytes: false,
            max_bytes: 0,
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Forward-compatible options for cross-version conversion (`qk_qasm2_to_qasm3` / `qk_qasm3_to_qasm2`).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkConvertOptions {
    /// Size of this struct in bytes (`sizeof(QkConvertOptions)`).
    pub struct_size: usize,
    /// Optional frontend analysis options (`NULL` uses defaults).
    pub analyze: *const QkAnalyzeOptions,
    /// Optional lowering options (`NULL` uses defaults).
    pub lower: *const QkLowerOptions,
    /// Optional target OpenQASM 2 lifting/emission options (`NULL` uses defaults).
    pub to_qasm2: *const QkToQasm2Options,
    /// Optional target OpenQASM 3 lifting/emission options (`NULL` uses defaults).
    pub to_qasm3: *const QkToQasm3Options,
}

impl OptionsStruct for QkConvertOptions {
    const MIN_SIZE: usize = size_of::<Self>();

    fn default_options() -> Self {
        Self {
            struct_size: size_of::<Self>(),
            analyze: ptr::null(),
            lower: ptr::null(),
            to_qasm2: ptr::null(),
            to_qasm3: ptr::null(),
        }
    }

    fn set_struct_size(&mut self, size: usize) {
        self.struct_size = size;
    }
}

/// Opaque handle holding immutable frontend analysis results.
///
/// Immutable and thread-safe (`Send + Sync`) once constructed.
pub struct QkAnalysisResult {
    inner: AnalysisResult,
}

/// Opaque handle holding a verified OpenQASM 2/3 program.
///
/// Immutable and thread-safe (`Send + Sync`) once constructed.
pub struct QkProgram {
    inner: Program,
}

/// Copies UTF-8 include file content into a [`QkIncludeSink`] from inside a [`QkIncludeCallback`].
///
/// May be called at most once per callback invocation; calling it a second time
/// returns `QK_STATUS_INVALID_ARGUMENT` and preserves the original content.
///
/// # Safety
/// - `sink` must be the valid pointer passed into the currently executing [`QkIncludeCallback`].
/// - If `content.len > 0`, `content.ptr` must point to `content.len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_include_sink_set_content(
    sink: *mut QkIncludeSink,
    content: QkStrView,
) -> QkStatus {
    ffi_try_status(|| {
        if sink.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let sink_ref = unsafe { &mut *sink };
        if sink_ref.content.is_some() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Ok(text) = (unsafe { str_view_to_str(content) }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        if text.len() > sink_ref.max_bytes {
            return super::QK_STATUS_BUDGET_EXCEEDED;
        }
        let mut owned = String::new();
        if owned.try_reserve_exact(text.len()).is_err() {
            return super::QK_STATUS_BUDGET_EXCEEDED;
        }
        owned.push_str(text);
        sink_ref.content = Some(owned);
        QK_STATUS_OK
    })
}

/// Copies an optional UTF-8 error detail string into a [`QkIncludeSink`].
///
/// # Safety
/// - `sink` must be the valid pointer passed into the currently executing [`QkIncludeCallback`].
/// - If `detail.len > 0`, `detail.ptr` must point to `detail.len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_include_sink_set_error_detail(
    sink: *mut QkIncludeSink,
    detail: QkStrView,
) -> QkStatus {
    ffi_try_status(|| {
        if sink.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        let Ok(text) = (unsafe { str_view_to_str(detail) }) else {
            return QK_STATUS_INVALID_ARGUMENT;
        };
        let mut owned = String::new();
        if owned.try_reserve_exact(text.len()).is_err() {
            return super::QK_STATUS_BUDGET_EXCEEDED;
        }
        owned.push_str(text);
        unsafe {
            (*sink).error_detail = Some(owned);
        }
        QK_STATUS_OK
    })
}

/// Initializes a caller-allocated [`QkInputLimits`] struct up to `opts->struct_size`.
///
/// # Safety
/// `opts` must be a valid pointer to a [`QkInputLimits`] with `opts->struct_size`
/// pre-populated to the caller's struct size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_input_limits_init(opts: *mut QkInputLimits) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(opts) })
}

/// Initializes a caller-allocated [`QkAnalyzeOptions`] struct up to `opts->struct_size`.
///
/// # Safety
/// `opts` must be a valid pointer to a [`QkAnalyzeOptions`] with `opts->struct_size`
/// pre-populated to the caller's struct size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analyze_options_init(opts: *mut QkAnalyzeOptions) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(opts) })
}

/// Initializes a caller-allocated [`QkLowerOptions`] struct up to `opts->struct_size`.
///
/// # Safety
/// `opts` must be a valid pointer to a [`QkLowerOptions`] with `opts->struct_size`
/// pre-populated to the caller's struct size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_lower_options_init(opts: *mut QkLowerOptions) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(opts) })
}

/// Initializes a caller-allocated [`QkEmitOptions`] struct up to `opts->struct_size`.
///
/// # Safety
/// `opts` must be a valid pointer to a [`QkEmitOptions`] with `opts->struct_size`
/// pre-populated to the caller's struct size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_emit_options_init(opts: *mut QkEmitOptions) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(opts) })
}

/// Initializes a caller-allocated [`QkConvertOptions`] struct up to `opts->struct_size`.
///
/// # Safety
/// `opts` must be a valid pointer to a [`QkConvertOptions`] with `opts->struct_size`
/// pre-populated to the caller's struct size.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_convert_options_init(opts: *mut QkConvertOptions) -> QkStatus {
    ffi_try_status(|| unsafe { init_options_struct(opts) })
}

pub(crate) unsafe fn analyze_options_to_core(
    raw: &QkAnalyzeOptions,
) -> Result<AnalyzeOptions, QasmError> {
    let version = version_to_core(raw.version)?;
    let mode = match raw.mode {
        QK_ANALYZE_STRICT => AnalyzeMode::Strict,
        QK_ANALYZE_RELAXED => AnalyzeMode::Relaxed,
        other => {
            return Err(QasmError::invalid_argument(format!(
                "invalid QkAnalyzeMode value: {other}"
            )));
        }
    };
    let filename_str = unsafe { str_view_to_str(raw.filename)? };
    let source_id_str = unsafe { str_view_to_str(raw.source_id)? };
    let filename = if filename_str.is_empty() {
        None
    } else {
        Some(filename_str.to_string())
    };
    let source_id = if source_id_str.is_empty() {
        None
    } else {
        Some(source_id_str.to_string())
    };

    let raw_limits = unsafe { read_options_struct(raw.limits)? };
    let limits = InputLimits {
        max_bytes: raw_limits.max_bytes,
        max_total_include_bytes: raw_limits.max_total_include_bytes,
        max_includes: raw_limits.max_includes,
        max_diagnostics: raw_limits.max_diagnostics,
    };

    if raw.static_include_count > 0 && raw.static_includes.is_null() {
        return Err(QasmError::invalid_argument(
            "static_includes is null while static_include_count > 0",
        ));
    }
    if raw.static_include_count > limits.max_includes {
        return Err(QasmError::budget(format!(
            "include count {} exceeds max_includes limit of {}",
            raw.static_include_count, limits.max_includes
        )));
    }
    let mut includes = Vec::new();
    if raw.static_include_count > 0 {
        includes
            .try_reserve_exact(raw.static_include_count)
            .map_err(|_| QasmError::budget("cannot allocate static_includes buffer"))?;
        let entries =
            unsafe { std::slice::from_raw_parts(raw.static_includes, raw.static_include_count) };
        let mut total_include_bytes: usize = 0;
        for entry in entries {
            let p = unsafe { str_view_to_str(entry.path)? };
            let c = unsafe { str_view_to_str(entry.content)? };
            total_include_bytes = total_include_bytes
                .checked_add(c.len())
                .ok_or_else(|| QasmError::budget("total include size overflow"))?;
            if total_include_bytes > limits.max_total_include_bytes {
                return Err(QasmError::budget(format!(
                    "total include size {total_include_bytes} bytes exceeds max_total_include_bytes limit of {} bytes",
                    limits.max_total_include_bytes
                )));
            }
            let mut owned_path = String::new();
            owned_path
                .try_reserve_exact(p.len())
                .map_err(|_| QasmError::budget("cannot allocate static include path"))?;
            owned_path.push_str(p);
            let mut owned_content = String::new();
            owned_content
                .try_reserve_exact(c.len())
                .map_err(|_| QasmError::budget("cannot allocate static include content"))?;
            owned_content.push_str(c);
            includes.push((owned_path, owned_content));
        }
    }

    Ok(AnalyzeOptions {
        version,
        filename,
        source_id,
        mode,
        includes,
        limits,
    })
}

pub(crate) fn lower_options_to_core(raw: &QkLowerOptions) -> LowerOptions {
    LowerOptions {
        max_ops: raw.has_max_ops.then_some(raw.max_ops),
        max_work: raw.has_max_work.then_some(raw.max_work),
        allow_uninitialized: raw
            .has_allow_uninitialized
            .then_some(raw.allow_uninitialized),
    }
}

pub(crate) fn emit_options_to_core(raw: &QkEmitOptions) -> EmitOptionsData {
    EmitOptionsData {
        inline_includes: raw.has_inline_includes.then_some(raw.inline_includes),
        preserve_stdlib_include: raw
            .has_preserve_stdlib_include
            .then_some(raw.preserve_stdlib_include),
        max_bytes: raw.has_max_bytes.then_some(raw.max_bytes),
    }
}

/// Runs a closure with an optional C include callback bridged into a synchronous Rust `DynamicIncludeFn`.
fn with_c_include_callback<R>(
    cb: QkIncludeCallback,
    user_data: *mut c_void,
    f: impl FnOnce(Option<DynamicIncludeFn<'_>>) -> R,
) -> R {
    let Some(callback_fn) = cb else {
        return f(None);
    };
    let bridge = move |path: &str,
                       requester: Option<&str>,
                       max_bytes: usize|
          -> Result<String, IncludeError> {
        let mut sink = QkIncludeSink {
            content: None,
            error_detail: None,
            max_bytes,
        };
        let path_view = QkStrView::from_str(path);
        let req_view = match requester {
            Some(r) => QkStrView::from_str(r),
            None => QkStrView::EMPTY,
        };
        let status = unsafe { callback_fn(path_view, req_view, user_data, &mut sink) };
        match status {
            QK_INCLUDE_FOUND => match sink.content {
                Some(content) => Ok(content),
                None => Err(IncludeError::Other {
                    path: path.to_string(),
                    detail: "include callback returned FOUND without content".to_string(),
                }),
            },
            QK_INCLUDE_NOT_FOUND => Err(IncludeError::NotFound {
                path: path.to_string(),
            }),
            QK_INCLUDE_PERMISSION_DENIED => Err(IncludeError::PermissionDenied {
                path: path.to_string(),
                detail: sink
                    .error_detail
                    .unwrap_or_else(|| "permission denied by host callback".to_string()),
            }),
            QK_INCLUDE_INVALID_PATH => Err(IncludeError::InvalidPath {
                path: path.to_string(),
                detail: sink
                    .error_detail
                    .unwrap_or_else(|| "invalid include path".to_string()),
            }),
            _ => Err(IncludeError::Other {
                path: path.to_string(),
                detail: sink
                    .error_detail
                    .unwrap_or_else(|| "host include callback error".to_string()),
            }),
        }
    };
    f(Some(&bridge))
}

/// Validates a caller-provided [`QkAnalyzeOptions`] struct without running analysis.
///
/// # Safety
/// If `opts` is non-null, it must point to a readable [`QkAnalyzeOptions`] whose
/// `struct_size` accurately reflects the caller's allocation.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analyze_options_validate(
    opts: *const QkAnalyzeOptions,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            let raw = read_options_struct(opts)?;
            let _ = analyze_options_to_core(&raw)?;
            Ok(())
        })
    }
}

/// Detects the leading `OPENQASM <major>[.<minor>]` version header.
///
/// Distinguishes call-level failures (null output pointer, invalid UTF-8) from
/// absence of a version header (`QK_STATUS_OK` with `*out_found = false`).
///
/// # Safety
/// - `out_found` and `out_version` must be valid writable pointers.
/// - If `source.len > 0`, `source.ptr` must point to `source.len` readable bytes.
/// - If `out_err` is non-null, it must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_detect_version(
    source: QkStrView,
    out_found: *mut bool,
    out_version: *mut QkVersion,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            if out_found.is_null() || out_version.is_null() {
                return Err(QasmError::invalid_argument(
                    "out_found and out_version must not be null",
                ));
            }
            let src = str_view_to_str(source)?;
            match detect_version(src) {
                Some(ver) => {
                    *out_found = true;
                    *out_version = version_from_core(ver);
                }
                None => {
                    *out_found = false;
                    *out_version = QK_VERSION_AUTO;
                }
            }
            Ok(())
        })
    }
}

/// Performs lexing, parsing, include expansion, and semantic analysis.
///
/// Returns `QK_STATUS_OK` whenever analysis completes (even when source diagnostics
/// are present); check [`qk_analysis_ok`] to determine whether verification succeeded.
///
/// # Safety
/// - `out_result` must be a valid writable pointer.
/// - `options` may be `NULL`, or must point to a valid [`QkAnalyzeOptions`].
/// - `out_err` may be `NULL`, or must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analyze(
    source: QkStrView,
    options: *const QkAnalyzeOptions,
    out_result: *mut *mut QkAnalysisResult,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_result);
        ffi_try_with_err(out_err, || {
            if out_result.is_null() {
                return Err(QasmError::invalid_argument("out_result must not be null"));
            }
            let src = str_view_to_str(source)?;
            let raw_opts = read_options_struct(options)?;
            let core_opts = analyze_options_to_core(&raw_opts)?;
            let res = with_c_include_callback(
                raw_opts.include_callback,
                raw_opts.include_user_data,
                |cb| analyze(src, &core_opts, cb),
            )?;
            *out_result = Box::into_raw(Box::new(QkAnalysisResult { inner: res }));
            Ok(())
        })
    }
}

/// Returns `true` if analysis succeeded with a verified program (`false` if `res == NULL`).
///
/// # Safety
/// `res` must be `NULL` or a valid pointer to a [`QkAnalysisResult`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analysis_ok(res: *const QkAnalysisResult) -> bool {
    if res.is_null() {
        return false;
    }
    unsafe { (*res).inner.ok() }
}

/// Queries the resolved OpenQASM version of an analysis result.
///
/// # Safety
/// `res`, `out_has_version`, and `out_version` must be valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analysis_version(
    res: *const QkAnalysisResult,
    out_has_version: *mut bool,
    out_version: *mut QkVersion,
) -> QkStatus {
    ffi_try_status(|| {
        if res.is_null() || out_has_version.is_null() || out_version.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        match unsafe { (*res).inner.version() } {
            Some(v) => unsafe {
                *out_has_version = true;
                *out_version = version_from_core(v);
            },
            None => unsafe {
                *out_has_version = false;
                *out_version = QK_VERSION_AUTO;
            },
        }
        QK_STATUS_OK
    })
}

/// Returns whether diagnostics in `res` were truncated (`false` if `res == NULL`).
///
/// # Safety
/// `res` must be `NULL` or a valid pointer to a [`QkAnalysisResult`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analysis_diagnostics_truncated(res: *const QkAnalysisResult) -> bool {
    if res.is_null() {
        return false;
    }
    unsafe { (*res).inner.diagnostics_truncated() }
}

/// Returns the number of structured diagnostics attached to `res` (`0` if `res == NULL`).
///
/// # Safety
/// `res` must be `NULL` or a valid pointer to a [`QkAnalysisResult`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analysis_diagnostic_count(res: *const QkAnalysisResult) -> usize {
    if res.is_null() {
        return 0;
    }
    unsafe { (*res).inner.diagnostics().len() }
}

/// Reads the `idx`-th structured diagnostic from `res`.
///
/// # Safety
/// `res` must be a valid pointer to a [`QkAnalysisResult`] and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analysis_diagnostic_get(
    res: *const QkAnalysisResult,
    idx: usize,
    out: *mut QkDiagnosticView,
) -> QkStatus {
    ffi_try_status(|| {
        if res.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        fill_diagnostic_view(unsafe { (*res).inner.diagnostics() }, idx, out)
    })
}

/// Reads the `label_idx`-th label of the `diag_idx`-th diagnostic from `res`.
///
/// # Safety
/// `res` must be a valid pointer to a [`QkAnalysisResult`] and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analysis_diagnostic_label_get(
    res: *const QkAnalysisResult,
    diag_idx: usize,
    label_idx: usize,
    out: *mut QkDiagnosticLabelView,
) -> QkStatus {
    ffi_try_status(|| {
        if res.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        fill_diagnostic_label_view(
            unsafe { (*res).inner.diagnostics() },
            diag_idx,
            label_idx,
            out,
        )
    })
}

/// Reads the `note_idx`-th note of the `diag_idx`-th diagnostic from `res`.
///
/// # Safety
/// `res` must be a valid pointer to a [`QkAnalysisResult`] and `out` must be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analysis_diagnostic_note_get(
    res: *const QkAnalysisResult,
    diag_idx: usize,
    note_idx: usize,
    out: *mut QkStrView,
) -> QkStatus {
    ffi_try_status(|| {
        if res.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        fill_diagnostic_note_view(
            unsafe { (*res).inner.diagnostics() },
            diag_idx,
            note_idx,
            out,
        )
    })
}

/// Renders all retained diagnostics in `res` to plain (`rich == false`) or rich (`rich == true`) text.
///
/// # Safety
/// `res` and `out_text` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analysis_render_diagnostics(
    res: *const QkAnalysisResult,
    rich: bool,
    out_text: *mut QkString,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_string(out_text);
        ffi_try_with_err(out_err, || {
            if res.is_null() || out_text.is_null() {
                return Err(QasmError::invalid_argument(
                    "res and out_text must not be null",
                ));
            }
            let rendered = (*res).inner.render_diagnostics(rich);
            *out_text = QkString::from_string(rendered);
            Ok(())
        })
    }
}

/// Acquires a shared read-only handle to the verified [`QkProgram`] from `res`.
///
/// Does not mutate or consume `res`; safe to call repeatedly and concurrently.
/// Returns `QK_STATUS_PARSE_ERROR` or `QK_STATUS_SEMANTIC_ERROR` with diagnostics
/// if `res` did not verify.
///
/// # Safety
/// `res` and `out_program` must be valid pointers; `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analysis_program(
    res: *const QkAnalysisResult,
    out_program: *mut *mut QkProgram,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_program);
        ffi_try_with_err(out_err, || {
            if res.is_null() || out_program.is_null() {
                return Err(QasmError::invalid_argument(
                    "res and out_program must not be null",
                ));
            }
            let prog = (*res).inner.program()?;
            *out_program = Box::into_raw(Box::new(QkProgram { inner: prog }));
            Ok(())
        })
    }
}

/// Frees a [`QkAnalysisResult`] handle. Passing `NULL` is a safe no-op.
///
/// # Safety
/// `res` must be `NULL` or a valid pointer returned by [`qk_analyze`] and must not be freed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_analysis_free(res: *mut QkAnalysisResult) {
    if res.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(res));
    }));
}

/// Returns the OpenQASM version of a verified [`QkProgram`] (`QK_VERSION_AUTO` if `prog == NULL`).
///
/// # Safety
/// `prog` must be `NULL` or a valid pointer to a [`QkProgram`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_program_version(prog: *const QkProgram) -> QkVersion {
    if prog.is_null() {
        return QK_VERSION_AUTO;
    }
    version_from_core(unsafe { (*prog).inner.version() })
}

/// Lowers a verified [`QkProgram`] into an immutable verified [`QkCircuit`].
///
/// # Safety
/// `prog` and `out_circuit` must be valid pointers; `options` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_program_to_ir(
    prog: *const QkProgram,
    options: *const QkLowerOptions,
    out_circuit: *mut *mut QkCircuit,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_ptr(out_circuit);
        ffi_try_with_err(out_err, || {
            if prog.is_null() || out_circuit.is_null() {
                return Err(QasmError::invalid_argument(
                    "prog and out_circuit must not be null",
                ));
            }
            let raw_opts = read_options_struct(options)?;
            let core_opts = lower_options_to_core(&raw_opts);
            let circuit = (*prog).inner.to_ir(&core_opts)?;
            *out_circuit = QkCircuit::into_raw(circuit);
            Ok(())
        })
    }
}

/// Emits a verified [`QkProgram`] as canonical OpenQASM source text.
///
/// # Safety
/// `prog` and `out_source` must be valid pointers; `options` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_program_emit(
    prog: *const QkProgram,
    options: *const QkEmitOptions,
    out_source: *mut QkString,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_string(out_source);
        ffi_try_with_err(out_err, || {
            if prog.is_null() || out_source.is_null() {
                return Err(QasmError::invalid_argument(
                    "prog and out_source must not be null",
                ));
            }
            let raw_opts = read_options_struct(options)?;
            let core_opts = emit_options_to_core(&raw_opts);
            let text = (*prog).inner.emit(&core_opts)?;
            *out_source = QkString::from_string(text);
            Ok(())
        })
    }
}

/// Frees a [`QkProgram`] handle. Passing `NULL` is a safe no-op.
///
/// # Safety
/// `prog` must be `NULL` or a valid pointer returned by [`qk_analysis_program`] and must not be freed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_program_free(prog: *mut QkProgram) {
    if prog.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(prog));
    }));
}

/// Syntax-checks and canonically formats OpenQASM 2.0 / 3.0 / 3.1 source text.
///
/// # Safety
/// `out_source` must be a valid writable pointer; `analyze_opts`, `emit_opts`, and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_normalize(
    source: QkStrView,
    analyze_opts: *const QkAnalyzeOptions,
    emit_opts: *const QkEmitOptions,
    out_source: *mut QkString,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_string(out_source);
        ffi_try_with_err(out_err, || {
            if out_source.is_null() {
                return Err(QasmError::invalid_argument("out_source must not be null"));
            }
            let src = str_view_to_str(source)?;
            let raw_analyze = read_options_struct(analyze_opts)?;
            let core_analyze = analyze_options_to_core(&raw_analyze)?;
            let raw_emit = read_options_struct(emit_opts)?;
            let core_emit = emit_options_to_core(&raw_emit);
            let text = normalize(src, &core_analyze, &core_emit)?;
            *out_source = QkString::from_string(text);
            Ok(())
        })
    }
}

/// Converts OpenQASM 2.0 source text into OpenQASM 3.0 / 3.1 via verified IR.
///
/// # Safety
/// `out_source` must be a valid writable pointer; `options` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_qasm2_to_qasm3(
    source: QkStrView,
    options: *const QkConvertOptions,
    out_source: *mut QkString,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_string(out_source);
        ffi_try_with_err(out_err, || {
            if out_source.is_null() {
                return Err(QasmError::invalid_argument("out_source must not be null"));
            }
            let src = str_view_to_str(source)?;
            let raw_opts = read_options_struct(options)?;
            let raw_analyze = read_options_struct(raw_opts.analyze)?;
            let raw_lower = read_options_struct(raw_opts.lower)?;
            let raw_to_qasm2 = read_options_struct(raw_opts.to_qasm2)?;
            let raw_to_qasm3 = read_options_struct(raw_opts.to_qasm3)?;
            let core_opts = ConvertOptions {
                analyze: analyze_options_to_core(&raw_analyze)?,
                lower: lower_options_to_core(&raw_lower),
                to_qasm2: to_qasm2_options_to_core(&raw_to_qasm2)?,
                to_qasm3: to_qasm3_options_to_core(&raw_to_qasm3)?,
            };
            let text = with_c_include_callback(
                raw_analyze.include_callback,
                raw_analyze.include_user_data,
                |cb| qasm2_to_qasm3(src, &core_opts, cb),
            )?;
            *out_source = QkString::from_string(text);
            Ok(())
        })
    }
}

/// Converts OpenQASM 3.0 / 3.1 source text into OpenQASM 2.0 via verified IR.
///
/// # Safety
/// `out_source` must be a valid writable pointer; `options` and `out_err` may be `NULL`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_qasm3_to_qasm2(
    source: QkStrView,
    options: *const QkConvertOptions,
    out_source: *mut QkString,
    out_err: *mut *mut QkError,
) -> QkStatus {
    unsafe {
        clear_out_string(out_source);
        ffi_try_with_err(out_err, || {
            if out_source.is_null() {
                return Err(QasmError::invalid_argument("out_source must not be null"));
            }
            let src = str_view_to_str(source)?;
            let raw_opts = read_options_struct(options)?;
            let raw_analyze = read_options_struct(raw_opts.analyze)?;
            let raw_lower = read_options_struct(raw_opts.lower)?;
            let raw_to_qasm2 = read_options_struct(raw_opts.to_qasm2)?;
            let raw_to_qasm3 = read_options_struct(raw_opts.to_qasm3)?;
            let core_opts = ConvertOptions {
                analyze: analyze_options_to_core(&raw_analyze)?,
                lower: lower_options_to_core(&raw_lower),
                to_qasm2: to_qasm2_options_to_core(&raw_to_qasm2)?,
                to_qasm3: to_qasm3_options_to_core(&raw_to_qasm3)?,
            };
            let text = with_c_include_callback(
                raw_analyze.include_callback,
                raw_analyze.include_user_data,
                |cb| qasm3_to_qasm2(src, &core_opts, cb),
            )?;
            *out_source = QkString::from_string(text);
            Ok(())
        })
    }
}
