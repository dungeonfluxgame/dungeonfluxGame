use crate::qr_scan::{QrScanProblem, ScannedQr, parse_qr_payload};

const ORIGIN: &str = "https://dungeonfluxdnd.com";
const SESSION_ID: &str = "876409b8c17f8e6e82b84440d40df575";

#[test]
fn same_origin_session_and_portal_join_urls_are_accepted() {
    assert_eq!(
        parse_qr_payload(&format!("{ORIGIN}/s/{SESSION_ID}/play?code=PJHDX4"), ORIGIN),
        Ok(ScannedQr::Navigate(format!(
            "/s/{SESSION_ID}/play?code=PJHDX4"
        )))
    );
    assert_eq!(
        parse_qr_payload(&format!("{ORIGIN}/app/join#token=inv123"), ORIGIN),
        Ok(ScannedQr::Navigate("/app/join#token=inv123".to_owned()))
    );
    assert_eq!(
        parse_qr_payload(&format!("{ORIGIN}/app/join?code=PJHDX4"), ORIGIN),
        Ok(ScannedQr::RoomCode("PJHDX4".to_owned()))
    );
    assert_eq!(
        parse_qr_payload(&format!("{ORIGIN}/app/join#code=pjh-dx4"), ORIGIN),
        Ok(ScannedQr::RoomCode("PJHDX4".to_owned()))
    );
}

#[test]
fn raw_room_codes_and_query_params_extract_normalized_code() {
    assert_eq!(
        parse_qr_payload("PJHDX4", ORIGIN),
        Ok(ScannedQr::RoomCode("PJHDX4".to_owned()))
    );
    assert_eq!(
        parse_qr_payload("pjh dx4", ORIGIN),
        Ok(ScannedQr::RoomCode("PJHDX4".to_owned()))
    );
    assert_eq!(
        parse_qr_payload("?code=abc234", ORIGIN),
        Ok(ScannedQr::RoomCode("ABC234".to_owned()))
    );
    assert_eq!(
        parse_qr_payload("#code=abc234", ORIGIN),
        Ok(ScannedQr::RoomCode("ABC234".to_owned()))
    );
}

#[test]
fn cross_origin_and_non_join_urls_are_rejected() {
    assert_eq!(
        parse_qr_payload(
            &format!("https://evil.example/s/{SESSION_ID}/play?code=PJHDX4"),
            ORIGIN
        ),
        Err(QrScanProblem::CrossOrigin)
    );
    assert_eq!(
        parse_qr_payload(&format!("//evil.example/s/{SESSION_ID}/play"), ORIGIN),
        Err(QrScanProblem::CrossOrigin)
    );
    assert_eq!(
        parse_qr_payload(
            &format!("https://dungeonfluxdnd.com@evil.example/s/{SESSION_ID}/play"),
            ORIGIN
        ),
        Err(QrScanProblem::CrossOrigin)
    );
    assert_eq!(
        parse_qr_payload("javascript:alert(1)", ORIGIN),
        Err(QrScanProblem::CrossOrigin)
    );
    assert_eq!(
        parse_qr_payload(&format!("{ORIGIN}/app/dashboard"), ORIGIN),
        Err(QrScanProblem::Unrecognized)
    );
    assert_eq!(
        parse_qr_payload("not-a-code", ORIGIN),
        Err(QrScanProblem::Unrecognized)
    );
}
