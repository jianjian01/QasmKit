use std::ffi::c_char;
use std::mem::{align_of, offset_of, size_of};
use std::ptr;

use qasmkit_c::ffi::frontend::{
    QK_ANALYZE_STRICT, QkAnalyzeOptions, QkInputLimits, qk_analyze_options_init,
    qk_analyze_options_validate, qk_detect_version, qk_input_limits_init,
};
use qasmkit_c::ffi::ir::{QkOpView, QkParam};
use qasmkit_c::ffi::sim::{QkComplexF32, QkComplexF64};
use qasmkit_c::ffi::{
    QK_ABI_MAJOR_VERSION, QK_ABI_MINOR_VERSION, QK_PHASE_INVALID_INPUT, QK_STATUS_INVALID_ARGUMENT,
    QK_STATUS_OK, QK_VERSION_AUTO, QK_VERSION_QASM20, QK_VERSION_QASM30, QK_VERSION_QASM31,
    QkError, QkSpan, QkStrView, QkString, qk_abi_major, qk_abi_minor, qk_error_diagnostic_count,
    qk_error_diagnostics_truncated, qk_error_free, qk_error_message, qk_error_phase,
    qk_error_rendered, qk_error_status, qk_string_free, qk_version_string,
};
use qasmkit_sim::{Complex, Complex32};

unsafe fn view_to_string(v: QkStrView) -> String {
    if v.ptr.is_null() || v.len == 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(v.ptr.cast::<u8>(), v.len) };
    std::str::from_utf8(bytes).expect("valid utf-8").to_string()
}

#[test]
fn abi_version_and_package_version() {
    assert_eq!(qk_abi_major(), QK_ABI_MAJOR_VERSION);
    assert_eq!(qk_abi_minor(), QK_ABI_MINOR_VERSION);
    let ver = unsafe { view_to_string(qk_version_string()) };
    assert!(!ver.is_empty());
    assert_eq!(ver, env!("CARGO_PKG_VERSION"));
}

#[test]
fn detect_version_valid_and_invalid_inputs() {
    let cases = [
        ("OPENQASM 2.0;\nqreg q[1];", true, QK_VERSION_QASM20),
        (
            "// comment\nOPENQASM 3.0;\nqubit q;",
            true,
            QK_VERSION_QASM30,
        ),
        (
            "\u{feff}/* header */ OPENQASM 3.1;",
            true,
            QK_VERSION_QASM31,
        ),
        ("qreg q[1];", false, QK_VERSION_AUTO),
        ("", false, QK_VERSION_AUTO),
    ];

    for (src, expect_found, expect_ver) in cases {
        let mut found = false;
        let mut version = 999;
        let mut err: *mut QkError = ptr::null_mut();
        let st = unsafe {
            qk_detect_version(QkStrView::from_str(src), &mut found, &mut version, &mut err)
        };
        assert_eq!(st, QK_STATUS_OK, "source={src:?}");
        assert!(err.is_null());
        assert_eq!(found, expect_found);
        assert_eq!(version, expect_ver);
    }

    // ptr == NULL && len == 0 is a valid empty string.
    {
        let mut found = true;
        let mut version = QK_VERSION_QASM20;
        let mut err: *mut QkError = ptr::null_mut();
        let st = unsafe { qk_detect_version(QkStrView::EMPTY, &mut found, &mut version, &mut err) };
        assert_eq!(st, QK_STATUS_OK);
        assert!(err.is_null());
        assert!(!found);
        assert_eq!(version, QK_VERSION_AUTO);
    }

    // ptr == NULL && len > 0 must fail with INVALID_ARGUMENT.
    {
        let mut found = false;
        let mut version = QK_VERSION_AUTO;
        let mut err: *mut QkError = ptr::null_mut();
        let bad = QkStrView {
            ptr: ptr::null(),
            len: 5,
        };
        let st = unsafe { qk_detect_version(bad, &mut found, &mut version, &mut err) };
        assert_eq!(st, QK_STATUS_INVALID_ARGUMENT);
        assert!(!err.is_null());
        unsafe {
            assert_eq!(qk_error_status(err), QK_STATUS_INVALID_ARGUMENT);
            assert_eq!(qk_error_phase(err), QK_PHASE_INVALID_INPUT);
            assert!(!view_to_string(qk_error_message(err)).is_empty());
            assert!(!view_to_string(qk_error_rendered(err)).is_empty());
            assert!(!qk_error_diagnostics_truncated(err));
            assert_eq!(qk_error_diagnostic_count(err), 0);
            qk_error_free(err);
        }
    }

    // Invalid UTF-8 must fail with INVALID_ARGUMENT and populate out_err.
    {
        let bad_utf8: [u8; 3] = [0xFF, 0xFE, 0xFD];
        let mut found = false;
        let mut version = QK_VERSION_AUTO;
        let mut err: *mut QkError = ptr::null_mut();
        let view = QkStrView {
            ptr: bad_utf8.as_ptr().cast::<c_char>(),
            len: bad_utf8.len(),
        };
        let st = unsafe { qk_detect_version(view, &mut found, &mut version, &mut err) };
        assert_eq!(st, QK_STATUS_INVALID_ARGUMENT);
        assert!(!err.is_null());
        unsafe {
            assert!(view_to_string(qk_error_message(err)).contains("UTF-8"));
            qk_error_free(err);
        }
    }

    // Null output pointers must fail cleanly.
    {
        let mut err: *mut QkError = ptr::null_mut();
        let st = unsafe {
            qk_detect_version(
                QkStrView::from_str("OPENQASM 2.0;"),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut err,
            )
        };
        assert_eq!(st, QK_STATUS_INVALID_ARGUMENT);
        assert!(!err.is_null());
        unsafe { qk_error_free(err) };
    }
}

#[test]
fn error_null_handle_sentinels_and_string_free() {
    unsafe {
        assert_eq!(qk_error_status(ptr::null()), QK_STATUS_INVALID_ARGUMENT);
        assert_eq!(qk_error_phase(ptr::null()), QK_PHASE_INVALID_INPUT);
        assert_eq!(qk_error_message(ptr::null()).len, 0);
        assert_eq!(qk_error_rendered(ptr::null()).len, 0);
        assert!(!qk_error_diagnostics_truncated(ptr::null()));
        assert_eq!(qk_error_diagnostic_count(ptr::null()), 0);
        qk_error_free(ptr::null_mut());
        qk_string_free(QkString::EMPTY);

        // QkString with embedded NUL must allocate and free cleanly by `len`.
        let s = QkString::from_string("ab\0cd".to_string());
        assert_eq!(s.len, 5);
        assert!(!s.ptr.is_null());
        assert_eq!(*s.ptr.add(5), 0);
        qk_string_free(s);
    }
}

#[test]
fn options_init_and_struct_size_validation() {
    unsafe {
        // Null pointer rejected.
        assert_eq!(
            qk_analyze_options_init(ptr::null_mut()),
            QK_STATUS_INVALID_ARGUMENT
        );
        assert_eq!(
            qk_input_limits_init(ptr::null_mut()),
            QK_STATUS_INVALID_ARGUMENT
        );

        // Zero struct_size rejected.
        let mut opts: QkAnalyzeOptions = std::mem::zeroed();
        assert_eq!(
            qk_analyze_options_init(&mut opts),
            QK_STATUS_INVALID_ARGUMENT
        );

        // Oversized struct_size rejected (new caller + old library).
        opts.struct_size = size_of::<QkAnalyzeOptions>() + 16;
        assert_eq!(
            qk_analyze_options_init(&mut opts),
            QK_STATUS_INVALID_ARGUMENT
        );

        // Valid struct_size succeeds and populates defaults.
        opts.struct_size = size_of::<QkAnalyzeOptions>();
        assert_eq!(qk_analyze_options_init(&mut opts), QK_STATUS_OK);
        assert_eq!(opts.struct_size, size_of::<QkAnalyzeOptions>());
        assert_eq!(opts.version, QK_VERSION_AUTO);
        assert_eq!(opts.mode, QK_ANALYZE_STRICT);
        assert!(opts.limits.is_null());

        let mut limits: QkInputLimits = std::mem::zeroed();
        limits.struct_size = size_of::<QkInputLimits>();
        assert_eq!(qk_input_limits_init(&mut limits), QK_STATUS_OK);
        assert_eq!(limits.struct_size, size_of::<QkInputLimits>());
        assert_eq!(limits.max_bytes, 8 << 20);

        // Validate accepts NULL (defaults) and initialized options.
        let mut err: *mut QkError = ptr::null_mut();
        assert_eq!(
            qk_analyze_options_validate(ptr::null(), &mut err),
            QK_STATUS_OK
        );
        assert!(err.is_null());
        assert_eq!(qk_analyze_options_validate(&opts, &mut err), QK_STATUS_OK);
        assert!(err.is_null());

        // Attached valid limits pass validation; uninitialized nested limits fail.
        opts.limits = &limits;
        assert_eq!(qk_analyze_options_validate(&opts, &mut err), QK_STATUS_OK);
        assert!(err.is_null());

        let bad_limits: QkInputLimits = std::mem::zeroed();
        opts.limits = &bad_limits;
        assert_eq!(
            qk_analyze_options_validate(&opts, &mut err),
            QK_STATUS_INVALID_ARGUMENT
        );
        assert!(!err.is_null());
        qk_error_free(err);
        err = ptr::null_mut();
        opts.limits = ptr::null();

        // Invalid static_includes (null ptr with non-zero count) is rejected.
        opts.static_include_count = 1;
        assert_eq!(
            qk_analyze_options_validate(&opts, &mut err),
            QK_STATUS_INVALID_ARGUMENT
        );
        assert!(!err.is_null());
        qk_error_free(err);
    }
}

#[test]
fn abi_layouts_match_core_and_frozen_contracts() {
    assert_eq!(size_of::<QkComplexF64>(), size_of::<Complex>());
    assert_eq!(align_of::<QkComplexF64>(), align_of::<Complex>());
    assert_eq!(offset_of!(QkComplexF64, re), offset_of!(Complex, re));
    assert_eq!(offset_of!(QkComplexF64, im), offset_of!(Complex, im));

    assert_eq!(size_of::<QkComplexF32>(), size_of::<Complex32>());
    assert_eq!(align_of::<QkComplexF32>(), align_of::<Complex32>());
    assert_eq!(offset_of!(QkComplexF32, re), offset_of!(Complex32, re));
    assert_eq!(offset_of!(QkComplexF32, im), offset_of!(Complex32, im));

    assert_eq!(offset_of!(QkAnalyzeOptions, struct_size), 0);
    assert_eq!(offset_of!(QkInputLimits, struct_size), 0);
    assert_eq!(offset_of!(QkOpView, kind), 0);
    assert_eq!(offset_of!(QkSpan, source_id), 0);
    assert_eq!(offset_of!(QkParam, kind), 0);
}

#[cfg(feature = "test-hooks")]
#[test]
fn panic_isolation_catches_unwind_and_populates_out_err() {
    use qasmkit_c::ffi::{QK_STATUS_INTERNAL_PANIC, qk_test_trigger_panic};

    let mut err: *mut QkError = ptr::null_mut();
    let st = unsafe { qk_test_trigger_panic(&mut err) };
    assert_eq!(st, QK_STATUS_INTERNAL_PANIC);
    assert!(!err.is_null());
    unsafe {
        assert_eq!(qk_error_status(err), QK_STATUS_INTERNAL_PANIC);
        let msg = view_to_string(qk_error_message(err));
        assert!(msg.contains("synthetic FFI panic test"), "msg={msg}");
        qk_error_free(err);
    }
}
