use super::*;

#[test]
fn wire_secret_types_redact_sensitive_fields_in_debug() {
    let csrf = "csrf-secret-value-999";
    let password = "dev-password-secret-888";
    let token = "staff-enrol-token-777";
    let code = "654321";

    let session = SessionView {
        google_enabled: false,
        csrf: csrf.to_owned(),
        account: None,
        dev_sign_in: Some(vec![DevSignIn {
            label: "Dev".to_owned(),
            email: "dev@example.test".to_owned(),
            password: password.to_owned(),
        }]),
        live_session_available: false,
    };
    let session_dbg = format!("{session:?}");
    assert!(!session_dbg.contains(csrf), "leaked csrf: {session_dbg}");
    assert!(
        !session_dbg.contains(password),
        "leaked password: {session_dbg}"
    );
    assert!(session_dbg.contains("[redacted]"), "got: {session_dbg}");

    let enrol = StaffEnrolmentRequest {
        token: token.to_owned(),
    };
    let enrol_dbg = format!("{enrol:?}");
    assert!(!enrol_dbg.contains(token), "leaked token: {enrol_dbg}");
    assert!(enrol_dbg.contains("[redacted]"), "got: {enrol_dbg}");

    let confirm = StaffConfirmRequest {
        token: token.to_owned(),
        code: code.to_owned(),
    };
    let confirm_dbg = format!("{confirm:?}");
    assert!(!confirm_dbg.contains(token), "leaked token: {confirm_dbg}");
    assert!(!confirm_dbg.contains(code), "leaked code: {confirm_dbg}");
    assert!(confirm_dbg.contains("[redacted]"), "got: {confirm_dbg}");

    let second_step = StaffCodeRequest {
        code: code.to_owned(),
    };
    let second_step_dbg = format!("{second_step:?}");
    assert!(
        !second_step_dbg.contains(code),
        "leaked code: {second_step_dbg}"
    );
    assert!(
        second_step_dbg.contains("[redacted]"),
        "got: {second_step_dbg}"
    );
}
