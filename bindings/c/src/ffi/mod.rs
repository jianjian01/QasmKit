//! C11 ABI boundary for QasmKit.
//!
//! All `unsafe` pointer validation, `catch_unwind` panic isolation, and
//! `#[repr(C)]` ABI types live inside this module.

pub mod frontend;
pub mod ir;
pub mod ir_builder;
pub mod sim;

use std::any::Any;
use std::ffi::c_char;
use std::mem::size_of;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;

use crate::core::{
    DiagnosticData, ErrorPhase, ErrorStatus, LabelStyleKind, QasmError, SeverityKind, VersionKind,
};

/// Current C ABI major version.
pub const QK_ABI_MAJOR_VERSION: u32 = 1;
/// Current C ABI minor version.
pub const QK_ABI_MINOR_VERSION: u32 = 0;

/// Status code returned by fallible QasmKit C API functions.
pub type QkStatus = u32;
/// Operation succeeded.
pub const QK_STATUS_OK: QkStatus = 0;
/// Invalid argument (null pointer, invalid UTF-8, invalid `struct_size`, out-of-range index).
pub const QK_STATUS_INVALID_ARGUMENT: QkStatus = 1;
/// Lexing or parsing failed.
pub const QK_STATUS_PARSE_ERROR: QkStatus = 2;
/// Semantic analysis failed.
pub const QK_STATUS_SEMANTIC_ERROR: QkStatus = 3;
/// Frontend-to-IR lowering failed.
pub const QK_STATUS_LOWER_ERROR: QkStatus = 4;
/// IR verification failed.
pub const QK_STATUS_VERIFY_ERROR: QkStatus = 5;
/// IR construction or transformation failed.
pub const QK_STATUS_IR_ERROR: QkStatus = 6;
/// Source emission failed.
pub const QK_STATUS_EMIT_ERROR: QkStatus = 7;
/// Simulation compilation or execution failed.
pub const QK_STATUS_SIM_ERROR: QkStatus = 8;
/// Input, memory, output, or work budget exceeded.
pub const QK_STATUS_BUDGET_EXCEEDED: QkStatus = 9;
/// Caller-provided output buffer is too small (no partial write performed).
pub const QK_STATUS_BUFFER_TOO_SMALL: QkStatus = 10;
/// Operation or core variant is unsupported by this ABI version.
pub const QK_STATUS_UNSUPPORTED: QkStatus = 11;
/// Unexpected internal panic caught at the FFI boundary.
pub const QK_STATUS_INTERNAL_PANIC: QkStatus = 255;

/// Processing phase associated with a [`QkError`].
pub type QkErrorPhase = u32;
/// Caller-provided argument or option validation failed.
pub const QK_PHASE_INVALID_INPUT: QkErrorPhase = 0;
/// Lexing or parsing failed.
pub const QK_PHASE_PARSE: QkErrorPhase = 1;
/// Semantic analysis failed.
pub const QK_PHASE_SEMANTIC: QkErrorPhase = 2;
/// Frontend-to-IR lowering failed.
pub const QK_PHASE_LOWER: QkErrorPhase = 3;
/// IR verification failed.
pub const QK_PHASE_VERIFY: QkErrorPhase = 4;
/// Circuit statistics analysis failed.
pub const QK_PHASE_STATS: QkErrorPhase = 5;
/// Gate inlining or basis decomposition failed.
pub const QK_PHASE_INLINE: QkErrorPhase = 6;
/// IR-to-frontend lifting failed.
pub const QK_PHASE_LIFT: QkErrorPhase = 7;
/// Source emission failed.
pub const QK_PHASE_EMIT: QkErrorPhase = 8;
/// Simulator compilation failed.
pub const QK_PHASE_COMPILE: QkErrorPhase = 9;
/// Simulator execution failed.
pub const QK_PHASE_SIMULATE: QkErrorPhase = 10;
/// Input, memory, output, or work budget was exceeded.
pub const QK_PHASE_BUDGET: QkErrorPhase = 11;

/// OpenQASM language version identifier.
pub type QkVersion = u32;
/// Auto-detect version from leading `OPENQASM` header.
pub const QK_VERSION_AUTO: QkVersion = 0;
/// OpenQASM 2.0.
pub const QK_VERSION_QASM20: QkVersion = 20;
/// OpenQASM 3.0.
pub const QK_VERSION_QASM30: QkVersion = 30;
/// OpenQASM 3.1.
pub const QK_VERSION_QASM31: QkVersion = 31;

/// Diagnostic severity level.
pub type QkSeverity = u32;
/// Fatal error.
pub const QK_SEVERITY_ERROR: QkSeverity = 0;
/// Non-fatal warning.
pub const QK_SEVERITY_WARNING: QkSeverity = 1;
/// Informational note.
pub const QK_SEVERITY_NOTE: QkSeverity = 2;

/// Diagnostic label style.
pub type QkLabelStyle = u32;
/// Primary source span.
pub const QK_LABEL_PRIMARY: QkLabelStyle = 0;
/// Secondary related source span.
pub const QK_LABEL_SECONDARY: QkLabelStyle = 1;

/// Borrowed UTF-8 string slice (not required to be NUL-terminated).
///
/// For input views, `ptr == NULL && len == 0` represents an empty string;
/// `ptr == NULL && len > 0` is rejected with `QK_STATUS_INVALID_ARGUMENT`.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkStrView {
    /// Pointer to UTF-8 bytes (may be `NULL` only when `len == 0`).
    pub ptr: *const c_char,
    /// Length in UTF-8 bytes.
    pub len: usize,
}

impl QkStrView {
    /// Empty string view (`ptr = NULL, len = 0`).
    pub const EMPTY: Self = Self {
        ptr: ptr::null(),
        len: 0,
    };

    /// Creates a borrowed `QkStrView` from a Rust `&str`.
    pub const fn from_str(s: &str) -> Self {
        Self {
            ptr: s.as_ptr().cast::<c_char>(),
            len: s.len(),
        }
    }
}

/// Owned UTF-8 string allocated by QasmKit.
///
/// A trailing NUL byte is always written at `ptr[len]`, but valid UTF-8 content
/// may contain embedded NUL bytes; consumers must always use `len` as the
/// authoritative length and release the string via [`qk_string_free`].
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkString {
    /// Pointer to heap-allocated UTF-8 bytes (`NULL` if empty/uninitialized).
    pub ptr: *mut c_char,
    /// Length in UTF-8 bytes (excluding the trailing NUL).
    pub len: usize,
}

impl QkString {
    /// Empty owned string (`ptr = NULL, len = 0`).
    pub const EMPTY: Self = Self {
        ptr: ptr::null_mut(),
        len: 0,
    };

    /// Allocates a new `QkString` containing `s` plus a trailing NUL terminator.
    pub fn from_string(s: String) -> Self {
        let len = s.len();
        let mut bytes = s.into_bytes();
        bytes.push(0);
        let boxed = bytes.into_boxed_slice();
        let ptr = Box::into_raw(boxed).cast::<c_char>();
        Self { ptr, len }
    }
}

/// Raw IR source span (frozen layout in ABI Major v1).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct QkSpan {
    /// Source file index within the circuit's `SourceMap`.
    pub source_id: u32,
    /// Inclusive UTF-8 start byte offset.
    pub start: u32,
    /// Exclusive UTF-8 end byte offset.
    pub end: u32,
    /// `true` for synthetic nodes (`Span::DUMMY`).
    pub is_dummy: bool,
}

/// 0-based line and UTF-16 code unit column position.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct QkUtf16Pos {
    /// 0-based line index.
    pub line: u32,
    /// 0-based UTF-16 code unit offset within the line.
    pub character: u32,
}

/// Resolved source span attached to a diagnostic label.
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkDiagnosticSpan {
    /// Canonical virtual source identifier.
    pub source_id: QkStrView,
    /// Display filename.
    pub filename: QkStrView,
    /// Inclusive UTF-8 start byte offset.
    pub start_byte: u32,
    /// Exclusive UTF-8 end byte offset.
    pub end_byte: u32,
    /// Start position in UTF-16 coordinates.
    pub start_utf16: QkUtf16Pos,
    /// End position in UTF-16 coordinates.
    pub end_utf16: QkUtf16Pos,
}

/// Read-only view of a diagnostic label (borrowed from parent handle).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkDiagnosticLabelView {
    /// Label visual style (`QK_LABEL_PRIMARY` or `QK_LABEL_SECONDARY`).
    pub style: QkLabelStyle,
    /// Whether `message` is present.
    pub has_message: bool,
    /// Optional label message.
    pub message: QkStrView,
    /// Whether `span` is present.
    pub has_span: bool,
    /// Optional resolved source span.
    pub span: QkDiagnosticSpan,
}

/// Read-only view of a structured diagnostic (borrowed from parent handle).
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct QkDiagnosticView {
    /// Diagnostic severity (`QK_SEVERITY_*`).
    pub severity: QkSeverity,
    /// Whether `code` is present.
    pub has_code: bool,
    /// Optional diagnostic code.
    pub code: QkStrView,
    /// Primary diagnostic message.
    pub message: QkStrView,
    /// Number of labels attached to this diagnostic.
    pub label_count: usize,
    /// Number of trailing notes attached to this diagnostic.
    pub note_count: usize,
}

/// Opaque structured error handle returned via `QkError **out_err`.
///
/// Immutable and thread-safe (`Send + Sync`) once constructed.
pub struct QkError {
    pub(crate) inner: QasmError,
}

impl QkError {
    pub(crate) fn into_raw(err: QasmError) -> *mut Self {
        Box::into_raw(Box::new(Self { inner: err }))
    }
}

/// Converts a core [`ErrorStatus`] into its C ABI [`QkStatus`] code.
pub(crate) const fn status_from_core(status: ErrorStatus) -> QkStatus {
    match status {
        ErrorStatus::InvalidArgument => QK_STATUS_INVALID_ARGUMENT,
        ErrorStatus::ParseError => QK_STATUS_PARSE_ERROR,
        ErrorStatus::SemanticError => QK_STATUS_SEMANTIC_ERROR,
        ErrorStatus::LowerError => QK_STATUS_LOWER_ERROR,
        ErrorStatus::VerifyError => QK_STATUS_VERIFY_ERROR,
        ErrorStatus::IrError => QK_STATUS_IR_ERROR,
        ErrorStatus::EmitError => QK_STATUS_EMIT_ERROR,
        ErrorStatus::SimError => QK_STATUS_SIM_ERROR,
        ErrorStatus::BudgetExceeded => QK_STATUS_BUDGET_EXCEEDED,
        ErrorStatus::BufferTooSmall => QK_STATUS_BUFFER_TOO_SMALL,
        ErrorStatus::Unsupported => QK_STATUS_UNSUPPORTED,
        ErrorStatus::InternalPanic => QK_STATUS_INTERNAL_PANIC,
    }
}

/// Converts a core [`ErrorPhase`] into its C ABI [`QkErrorPhase`] code.
pub(crate) const fn phase_from_core(phase: ErrorPhase) -> QkErrorPhase {
    match phase {
        ErrorPhase::InvalidInput => QK_PHASE_INVALID_INPUT,
        ErrorPhase::Parse => QK_PHASE_PARSE,
        ErrorPhase::Semantic => QK_PHASE_SEMANTIC,
        ErrorPhase::Lower => QK_PHASE_LOWER,
        ErrorPhase::Verify => QK_PHASE_VERIFY,
        ErrorPhase::Stats => QK_PHASE_STATS,
        ErrorPhase::Inline => QK_PHASE_INLINE,
        ErrorPhase::Lift => QK_PHASE_LIFT,
        ErrorPhase::Emit => QK_PHASE_EMIT,
        ErrorPhase::Compile => QK_PHASE_COMPILE,
        ErrorPhase::Simulate => QK_PHASE_SIMULATE,
        ErrorPhase::Budget => QK_PHASE_BUDGET,
    }
}

/// Converts a core [`VersionKind`] into its C ABI [`QkVersion`] code.
pub(crate) const fn version_from_core(version: VersionKind) -> QkVersion {
    match version {
        VersionKind::Qasm20 => QK_VERSION_QASM20,
        VersionKind::Qasm30 => QK_VERSION_QASM30,
        VersionKind::Qasm31 => QK_VERSION_QASM31,
    }
}

/// Converts a C ABI [`QkVersion`] code into an optional core [`VersionKind`].
pub(crate) fn version_to_core(version: QkVersion) -> Result<Option<VersionKind>, QasmError> {
    match version {
        QK_VERSION_AUTO => Ok(None),
        QK_VERSION_QASM20 => Ok(Some(VersionKind::Qasm20)),
        QK_VERSION_QASM30 => Ok(Some(VersionKind::Qasm30)),
        QK_VERSION_QASM31 => Ok(Some(VersionKind::Qasm31)),
        other => Err(QasmError::invalid_argument(format!(
            "invalid QkVersion value: {other}"
        ))),
    }
}

/// Converts a core `qasmkit_common::Span` into a frozen C ABI [`QkSpan`].
pub(crate) fn span_from_core(span: qasmkit_common::Span) -> QkSpan {
    let is_dummy = span == qasmkit_common::Span::DUMMY || span.source.is_synthetic();
    QkSpan {
        source_id: span.source.as_u32(),
        start: span.start,
        end: span.end,
        is_dummy,
    }
}

pub(crate) const fn severity_from_core(severity: SeverityKind) -> QkSeverity {
    match severity {
        SeverityKind::Error => QK_SEVERITY_ERROR,
        SeverityKind::Warning => QK_SEVERITY_WARNING,
        SeverityKind::Note => QK_SEVERITY_NOTE,
    }
}

pub(crate) const fn label_style_from_core(style: LabelStyleKind) -> QkLabelStyle {
    match style {
        LabelStyleKind::Primary => QK_LABEL_PRIMARY,
        LabelStyleKind::Secondary => QK_LABEL_SECONDARY,
    }
}

/// Validates and borrows a [`QkStrView`] as a Rust `&str`.
///
/// # Safety
/// If `view.len > 0`, `view.ptr` must point to `view.len` readable bytes valid
/// for lifetime `'a`.
pub(crate) unsafe fn str_view_to_str<'a>(view: QkStrView) -> Result<&'a str, QasmError> {
    if view.len == 0 {
        return Ok("");
    }
    if view.ptr.is_null() {
        return Err(QasmError::invalid_argument(
            "non-empty QkStrView has null ptr",
        ));
    }
    let bytes = unsafe { std::slice::from_raw_parts(view.ptr.cast::<u8>(), view.len) };
    std::str::from_utf8(bytes)
        .map_err(|err| QasmError::invalid_argument(format!("input is not valid UTF-8: {err}")))
}

/// Clears `*out_err` to `NULL` if `out_err` is non-null.
///
/// # Safety
/// If `out_err` is non-null, it must be a valid writable pointer.
pub(crate) unsafe fn clear_out_err(out_err: *mut *mut QkError) {
    if !out_err.is_null() {
        unsafe {
            *out_err = ptr::null_mut();
        }
    }
}

/// Clears `*out` to `NULL` if `out` is non-null.
///
/// # Safety
/// If `out` is non-null, it must be a valid writable pointer.
pub(crate) unsafe fn clear_out_ptr<T>(out: *mut *mut T) {
    if !out.is_null() {
        unsafe {
            *out = ptr::null_mut();
        }
    }
}

/// Clears `*out` to [`QkString::EMPTY`] if `out` is non-null.
///
/// # Safety
/// If `out` is non-null, it must be a valid writable pointer.
pub(crate) unsafe fn clear_out_string(out: *mut QkString) {
    if !out.is_null() {
        unsafe {
            *out = QkString::EMPTY;
        }
    }
}

/// Writes `err` into `*out_err` if `out_err` is non-null.
///
/// # Safety
/// If `out_err` is non-null, it must be a valid writable pointer.
pub(crate) unsafe fn write_out_err(out_err: *mut *mut QkError, err: QasmError) -> QkStatus {
    let status = status_from_core(err.status);
    if !out_err.is_null() {
        unsafe {
            *out_err = QkError::into_raw(err);
        }
    }
    status
}

/// Formats a caught panic payload into a human-readable string.
pub(crate) fn panic_payload_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        format!("internal panic: {msg}")
    } else if let Some(msg) = payload.downcast_ref::<String>() {
        format!("internal panic: {msg}")
    } else {
        "internal panic: unknown payload".to_string()
    }
}

/// Executes an FFI body inside `catch_unwind`, ensuring `*out_err` is cleared on
/// entry and converting both `Err(QasmError)` and unexpected panics into
/// [`QkStatus`] + optional [`QkError`].
///
/// # Safety
/// If `out_err` is non-null, it must be a valid writable pointer.
pub(crate) unsafe fn ffi_try_with_err<F>(out_err: *mut *mut QkError, f: F) -> QkStatus
where
    F: FnOnce() -> Result<(), QasmError>,
{
    unsafe {
        clear_out_err(out_err);
    }
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => QK_STATUS_OK,
        Ok(Err(err)) => unsafe { write_out_err(out_err, err) },
        Err(payload) => {
            let err = QasmError::internal_panic(panic_payload_message(payload));
            unsafe { write_out_err(out_err, err) }
        }
    }
}

/// Executes an FFI body without an `out_err` parameter inside `catch_unwind`.
pub(crate) fn ffi_try_status<F>(f: F) -> QkStatus
where
    F: FnOnce() -> QkStatus,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(status) => status,
        Err(_) => QK_STATUS_INTERNAL_PANIC,
    }
}

/// Trait implemented by all forward-compatible `Qk*Options` structs whose first
/// field is `struct_size: usize`.
pub(crate) trait OptionsStruct: Copy {
    /// Minimum accepted `struct_size` (ABI v1.0 baseline size).
    const MIN_SIZE: usize;

    /// Returns the current library's default options with `struct_size = size_of::<Self>()`.
    fn default_options() -> Self;

    /// Sets the leading `struct_size` field.
    fn set_struct_size(&mut self, size: usize);
}

/// Initializes a caller-allocated options struct up to `opts->struct_size` bytes.
///
/// # Safety
/// If `opts` is non-null, it must point to at least `size_of::<usize>()` readable
/// bytes aligned for `usize`, and if `struct_size` is valid, at least
/// `struct_size` writable bytes.
pub(crate) unsafe fn init_options_struct<T: OptionsStruct>(opts: *mut T) -> QkStatus {
    if opts.is_null() {
        return QK_STATUS_INVALID_ARGUMENT;
    }
    let caller_size = unsafe { ptr::read(opts.cast::<usize>()) };
    if caller_size < T::MIN_SIZE || caller_size > size_of::<T>() {
        return QK_STATUS_INVALID_ARGUMENT;
    }
    let mut defaults = T::default_options();
    defaults.set_struct_size(caller_size);
    unsafe {
        ptr::copy_nonoverlapping(
            (&defaults as *const T).cast::<u8>(),
            opts.cast::<u8>(),
            caller_size,
        );
    }
    QK_STATUS_OK
}

/// Reads a caller-provided options struct (or returns defaults if `opts == NULL`).
///
/// # Safety
/// If `opts` is non-null, it must point to at least `size_of::<usize>()` readable
/// bytes aligned for `usize`, and if `struct_size` is valid, at least
/// `struct_size` readable bytes.
pub(crate) unsafe fn read_options_struct<T: OptionsStruct>(opts: *const T) -> Result<T, QasmError> {
    if opts.is_null() {
        return Ok(T::default_options());
    }
    let caller_size = unsafe { ptr::read(opts.cast::<usize>()) };
    if caller_size < T::MIN_SIZE || caller_size > size_of::<T>() {
        return Err(QasmError::invalid_argument(format!(
            "invalid options struct_size {caller_size}; expected {}..={}",
            T::MIN_SIZE,
            size_of::<T>()
        )));
    }
    let mut out = T::default_options();
    unsafe {
        ptr::copy_nonoverlapping(
            opts.cast::<u8>(),
            (&mut out as *mut T).cast::<u8>(),
            caller_size,
        );
    }
    out.set_struct_size(caller_size);
    Ok(out)
}

pub(crate) fn fill_diagnostic_view(
    diags: &[DiagnosticData],
    idx: usize,
    out: *mut QkDiagnosticView,
) -> QkStatus {
    if out.is_null() {
        return QK_STATUS_INVALID_ARGUMENT;
    }
    let Some(diag) = diags.get(idx) else {
        return QK_STATUS_INVALID_ARGUMENT;
    };
    let (has_code, code) = match diag.code.as_deref() {
        Some(c) => (true, QkStrView::from_str(c)),
        None => (false, QkStrView::EMPTY),
    };
    unsafe {
        *out = QkDiagnosticView {
            severity: severity_from_core(diag.severity),
            has_code,
            code,
            message: QkStrView::from_str(&diag.message),
            label_count: diag.labels.len(),
            note_count: diag.notes.len(),
        };
    }
    QK_STATUS_OK
}

pub(crate) fn fill_diagnostic_label_view(
    diags: &[DiagnosticData],
    diag_idx: usize,
    label_idx: usize,
    out: *mut QkDiagnosticLabelView,
) -> QkStatus {
    if out.is_null() {
        return QK_STATUS_INVALID_ARGUMENT;
    }
    let Some(diag) = diags.get(diag_idx) else {
        return QK_STATUS_INVALID_ARGUMENT;
    };
    let Some(label) = diag.labels.get(label_idx) else {
        return QK_STATUS_INVALID_ARGUMENT;
    };
    let (has_message, message) = match label.message.as_deref() {
        Some(m) => (true, QkStrView::from_str(m)),
        None => (false, QkStrView::EMPTY),
    };
    let (has_span, span) = match &label.span {
        Some(s) => (
            true,
            QkDiagnosticSpan {
                source_id: QkStrView::from_str(&s.source_id),
                filename: QkStrView::from_str(&s.filename),
                start_byte: s.start_byte,
                end_byte: s.end_byte,
                start_utf16: QkUtf16Pos {
                    line: s.start_utf16.line,
                    character: s.start_utf16.character,
                },
                end_utf16: QkUtf16Pos {
                    line: s.end_utf16.line,
                    character: s.end_utf16.character,
                },
            },
        ),
        None => (
            false,
            QkDiagnosticSpan {
                source_id: QkStrView::EMPTY,
                filename: QkStrView::EMPTY,
                start_byte: 0,
                end_byte: 0,
                start_utf16: QkUtf16Pos {
                    line: 0,
                    character: 0,
                },
                end_utf16: QkUtf16Pos {
                    line: 0,
                    character: 0,
                },
            },
        ),
    };
    unsafe {
        *out = QkDiagnosticLabelView {
            style: label_style_from_core(label.style),
            has_message,
            message,
            has_span,
            span,
        };
    }
    QK_STATUS_OK
}

pub(crate) fn fill_diagnostic_note_view(
    diags: &[DiagnosticData],
    diag_idx: usize,
    note_idx: usize,
    out: *mut QkStrView,
) -> QkStatus {
    if out.is_null() {
        return QK_STATUS_INVALID_ARGUMENT;
    }
    let Some(diag) = diags.get(diag_idx) else {
        return QK_STATUS_INVALID_ARGUMENT;
    };
    let Some(note) = diag.notes.get(note_idx) else {
        return QK_STATUS_INVALID_ARGUMENT;
    };
    unsafe {
        *out = QkStrView::from_str(note);
    }
    QK_STATUS_OK
}

/// Returns the C ABI major version of the loaded QasmKit library.
#[unsafe(no_mangle)]
pub extern "C" fn qk_abi_major() -> u32 {
    QK_ABI_MAJOR_VERSION
}

/// Returns the C ABI minor version of the loaded QasmKit library.
#[unsafe(no_mangle)]
pub extern "C" fn qk_abi_minor() -> u32 {
    QK_ABI_MINOR_VERSION
}

/// Returns the QasmKit package version string (borrowed static UTF-8 slice).
#[unsafe(no_mangle)]
pub extern "C" fn qk_version_string() -> QkStrView {
    QkStrView::from_str(env!("CARGO_PKG_VERSION"))
}

/// Frees an owned [`QkString`] allocated by QasmKit.
///
/// Passing `{ NULL, 0 }` is a safe no-op.
///
/// # Safety
/// `s` must have been returned by a QasmKit C API function and must not be freed
/// more than once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_string_free(s: QkString) {
    if s.ptr.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        let slice = ptr::slice_from_raw_parts_mut(s.ptr.cast::<u8>(), s.len + 1);
        drop(Box::from_raw(slice));
    }));
}

/// Returns the [`QkStatus`] code of an error handle (`QK_STATUS_INVALID_ARGUMENT` if `err == NULL`).
///
/// # Safety
/// `err` must be `NULL` or a valid pointer to a [`QkError`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_error_status(err: *const QkError) -> QkStatus {
    if err.is_null() {
        return QK_STATUS_INVALID_ARGUMENT;
    }
    status_from_core(unsafe { (*err).inner.status })
}

/// Returns the [`QkErrorPhase`] of an error handle (`QK_PHASE_INVALID_INPUT` if `err == NULL`).
///
/// # Safety
/// `err` must be `NULL` or a valid pointer to a [`QkError`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_error_phase(err: *const QkError) -> QkErrorPhase {
    if err.is_null() {
        return QK_PHASE_INVALID_INPUT;
    }
    phase_from_core(unsafe { (*err).inner.phase })
}

/// Returns the primary message of an error handle (empty view if `err == NULL`).
///
/// The returned view is borrowed from `err` and stays valid until [`qk_error_free`].
///
/// # Safety
/// `err` must be `NULL` or a valid pointer to a [`QkError`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_error_message(err: *const QkError) -> QkStrView {
    if err.is_null() {
        return QkStrView::EMPTY;
    }
    QkStrView::from_str(unsafe { &(*err).inner.message })
}

/// Returns the pre-rendered diagnostic summary of an error handle (empty view if `err == NULL`).
///
/// The returned view is borrowed from `err` and stays valid until [`qk_error_free`].
///
/// # Safety
/// `err` must be `NULL` or a valid pointer to a [`QkError`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_error_rendered(err: *const QkError) -> QkStrView {
    if err.is_null() {
        return QkStrView::EMPTY;
    }
    QkStrView::from_str(unsafe { &(*err).inner.rendered })
}

/// Returns whether diagnostics in `err` were truncated (`false` if `err == NULL`).
///
/// # Safety
/// `err` must be `NULL` or a valid pointer to a [`QkError`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_error_diagnostics_truncated(err: *const QkError) -> bool {
    if err.is_null() {
        return false;
    }
    unsafe { (*err).inner.diagnostics_truncated }
}

/// Returns the number of structured diagnostics attached to `err` (`0` if `err == NULL`).
///
/// # Safety
/// `err` must be `NULL` or a valid pointer to a [`QkError`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_error_diagnostic_count(err: *const QkError) -> usize {
    if err.is_null() {
        return 0;
    }
    unsafe { (*err).inner.diagnostics.len() }
}

/// Reads the `idx`-th structured diagnostic from `err`.
///
/// # Safety
/// `err` must be a valid pointer to a [`QkError`] and `out` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_error_diagnostic_get(
    err: *const QkError,
    idx: usize,
    out: *mut QkDiagnosticView,
) -> QkStatus {
    ffi_try_status(|| {
        if err.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        fill_diagnostic_view(unsafe { &(*err).inner.diagnostics }, idx, out)
    })
}

/// Reads the `label_idx`-th label of the `diag_idx`-th diagnostic from `err`.
///
/// # Safety
/// `err` must be a valid pointer to a [`QkError`] and `out` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_error_diagnostic_label_get(
    err: *const QkError,
    diag_idx: usize,
    label_idx: usize,
    out: *mut QkDiagnosticLabelView,
) -> QkStatus {
    ffi_try_status(|| {
        if err.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        fill_diagnostic_label_view(
            unsafe { &(*err).inner.diagnostics },
            diag_idx,
            label_idx,
            out,
        )
    })
}

/// Reads the `note_idx`-th note of the `diag_idx`-th diagnostic from `err`.
///
/// # Safety
/// `err` must be a valid pointer to a [`QkError`] and `out` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_error_diagnostic_note_get(
    err: *const QkError,
    diag_idx: usize,
    note_idx: usize,
    out: *mut QkStrView,
) -> QkStatus {
    ffi_try_status(|| {
        if err.is_null() {
            return QK_STATUS_INVALID_ARGUMENT;
        }
        fill_diagnostic_note_view(
            unsafe { &(*err).inner.diagnostics },
            diag_idx,
            note_idx,
            out,
        )
    })
}

/// Frees a [`QkError`] handle. Passing `NULL` is a safe no-op.
///
/// # Safety
/// `err` must be `NULL` or a valid pointer returned by a QasmKit C API function
/// and must not be freed more than once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_error_free(err: *mut QkError) {
    if err.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(err));
    }));
}

/// Internal test hook that intentionally triggers a Rust panic across the FFI
/// boundary to verify `catch_unwind` isolation and error cleanup.
///
/// # Safety
/// If `out_err` is non-null, it must be a valid writable pointer.
#[cfg(feature = "test-hooks")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn qk_test_trigger_panic(out_err: *mut *mut QkError) -> QkStatus {
    unsafe {
        ffi_try_with_err(out_err, || {
            panic!("synthetic FFI panic test");
        })
    }
}
