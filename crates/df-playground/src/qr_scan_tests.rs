use crate::qr_scan::{QrParseError, ScannedQr, parse_qr_payload};

const ORIGIN: &str = "https://dungeonfluxdnd.com";
const SESSION_ID: &str = "876409b8c17f8e6e82b84440d40df575";

#[test]
fn same_origin_session_play_url_navigates_to_relative_path() {
    let url = format!("{ORIGIN}/s/{SESSION_ID}/play?code=PJHDX4");
    assert_eq!(
        parse_qr_payload(&url, ORIGIN),
        Ok(ScannedQr::Navigate(format!(
            "/s/{SESSION_ID}/play?code=PJHDX4"
        )))
    );
    let with_hash = format!("{ORIGIN}/s/{SESSION_ID}/play#code=PJHDX4");
    assert_eq!(
        parse_qr_payload(&with_hash, ORIGIN),
        Ok(ScannedQr::Navigate(format!(
            "/s/{SESSION_ID}/play#code=PJHDX4"
        )))
    );
    let root_play = format!("{ORIGIN}/play?k=tok123&code=ABC234");
    assert_eq!(
        parse_qr_payload(&root_play, ORIGIN),
        Ok(ScannedQr::Navigate("/play?k=tok123&code=ABC234".to_owned()))
    );
}

#[test]
fn same_origin_portal_join_url_extracts_room_code_or_navigates_for_token() {
    assert_eq!(
        parse_qr_payload(&format!("{ORIGIN}/app/join?code=pjh-dx4"), ORIGIN),
        Ok(ScannedQr::RoomCode("PJHDX4".to_owned()))
    );
    assert_eq!(
        parse_qr_payload(&format!("{ORIGIN}/app/join#code=ABC234"), ORIGIN),
        Ok(ScannedQr::RoomCode("ABC234".to_owned()))
    );
    assert_eq!(
        parse_qr_payload(&format!("{ORIGIN}/app/join#token=invite-secret"), ORIGIN),
        Ok(ScannedQr::Navigate(
            "/app/join#token=invite-secret".to_owned()
        ))
    );
}

#[test]
fn raw_room_codes_and_bare_code_params_are_normalized() {
    assert_eq!(
        parse_qr_payload("PJHDX4", ORIGIN),
        Ok(ScannedQr::RoomCode("PJHDX4".to_owned()))
    );
    assert_eq!(
        parse_qr_payload("  pjh-dx4  ", ORIGIN),
        Ok(ScannedQr::RoomCode("PJHDX4".to_owned()))
    );
    assert_eq!(
        parse_qr_payload("?code=abc234", ORIGIN),
        Ok(ScannedQr::RoomCode("ABC234".to_owned()))
    );
    assert_eq!(
        parse_qr_payload("#code=abc-234", ORIGIN),
        Ok(ScannedQr::RoomCode("ABC234".to_owned()))
    );
}

#[test]
fn cross_origin_and_unsafe_urls_are_rejected_to_prevent_open_redirects() {
    let evil_session = format!("https://evil.example/s/{SESSION_ID}/play?code=PJHDX4");
    assert_eq!(
        parse_qr_payload(&evil_session, ORIGIN),
        Err(QrParseError::CrossOrigin)
    );
    assert_eq!(
        parse_qr_payload(
            &format!("https://dungeonfluxdnd.com@evil.example/s/{SESSION_ID}/play"),
            ORIGIN
        ),
        Err(QrParseError::CrossOrigin)
    );
    assert_eq!(
        parse_qr_payload(&format!("//evil.example/s/{SESSION_ID}/play"), ORIGIN),
        Err(QrParseError::CrossOrigin)
    );
    assert_eq!(
        parse_qr_payload(
            &format!("http://dungeonfluxdnd.com/s/{SESSION_ID}/play"),
            ORIGIN
        ),
        Err(QrParseError::CrossOrigin)
    );
    assert_eq!(
        parse_qr_payload("javascript:alert(1)", ORIGIN),
        Err(QrParseError::UnsupportedUrl)
    );
    assert_eq!(
        parse_qr_payload("data:text/html,<script>alert(1)</script>", ORIGIN),
        Err(QrParseError::UnsupportedUrl)
    );
    assert_eq!(
        parse_qr_payload(&format!("{ORIGIN}/app/sign-out"), ORIGIN),
        Err(QrParseError::Unrecognized)
    );
    assert_eq!(
        parse_qr_payload("ABC0O1", ORIGIN),
        Err(QrParseError::Unrecognized)
    );
}
