use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};

use crate::guard::{Audience, GuardError, check, check_for};
use crate::speech::routes::path::SPEECH_TRANSCRIBE;

/// `check` for a route that takes JSON.
fn check_json(method: &Method, headers: &HeaderMap) -> Result<(), GuardError> {
    check(method, "/dev/scene", headers)
}

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in pairs {
        map.insert(
            header::HeaderName::from_bytes(name.as_bytes()).expect("a valid header name"),
            HeaderValue::from_str(value).expect("a valid header value"),
        );
    }
    map
}

#[test]
fn a_read_from_a_loopback_host_name_is_allowed_with_or_without_a_port() {
    for host in [
        "127.0.0.1",
        "127.0.0.1:7878",
        "localhost",
        "localhost:9",
        "[::1]",
        "[::1]:7878",
    ] {
        assert_eq!(
            check_json(&Method::GET, &headers(&[("host", host)])),
            Ok(()),
            "{host}"
        );
    }
}

#[test]
fn a_read_with_another_host_name_or_none_is_refused() {
    for host in [
        "example.com",
        "example.com:7878",
        "127.0.0.1.example.com",
        "localhost.evil.test",
        "10.0.0.5",
    ] {
        assert_eq!(
            check_json(&Method::GET, &headers(&[("host", host)])),
            Err(GuardError::ForeignHost),
            "{host}"
        );
    }
    assert_eq!(
        check_json(&Method::GET, &HeaderMap::new()),
        Err(GuardError::ForeignHost)
    );
}

#[test]
fn a_change_must_be_json() {
    let local = [("host", "127.0.0.1")];
    assert_eq!(
        check_json(&Method::POST, &headers(&local)),
        Err(GuardError::NotJson)
    );
    let form = [
        ("host", "127.0.0.1"),
        ("content-type", "application/x-www-form-urlencoded"),
    ];
    assert_eq!(
        check_json(&Method::POST, &headers(&form)),
        Err(GuardError::NotJson)
    );
    let json = [("host", "127.0.0.1"), ("content-type", "application/json")];
    assert_eq!(check_json(&Method::POST, &headers(&json)), Ok(()));
    let json_with_charset = [
        ("host", "localhost"),
        ("content-type", "Application/JSON; charset=utf-8"),
    ];
    assert_eq!(
        check_json(&Method::POST, &headers(&json_with_charset)),
        Ok(())
    );
}

#[test]
fn a_change_from_a_page_on_another_site_is_refused() {
    let base = [("host", "127.0.0.1"), ("content-type", "application/json")];
    let with = |name: &'static str, value: &'static str| {
        let mut all = base.to_vec();
        all.push((name, value));
        headers(&all)
    };
    assert_eq!(
        check_json(&Method::POST, &with("origin", "http://127.0.0.1:7878")),
        Ok(())
    );
    assert_eq!(
        check_json(&Method::POST, &with("origin", "http://localhost:3000")),
        Ok(())
    );
    for origin in [
        "http://evil.example",
        "null",
        "not a url",
        "http://127.0.0.1.evil.example",
    ] {
        assert_eq!(
            check_json(&Method::POST, &with("origin", origin)),
            Err(GuardError::ForeignOrigin),
            "{origin}"
        );
    }
    assert_eq!(
        check_json(&Method::POST, &with("sec-fetch-site", "same-origin")),
        Ok(())
    );
    assert_eq!(
        check_json(&Method::POST, &with("sec-fetch-site", "none")),
        Ok(())
    );
    assert_eq!(
        check_json(&Method::POST, &with("sec-fetch-site", "cross-site")),
        Err(GuardError::CrossSiteRequest)
    );
    assert_eq!(
        check_json(&Method::POST, &with("sec-fetch-site", "same-site")),
        Err(GuardError::CrossSiteRequest)
    );
}

#[test]
fn a_refusal_names_its_status_and_says_why() {
    assert_eq!(
        GuardError::NotJson.status(),
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    assert_eq!(GuardError::ForeignHost.status(), StatusCode::FORBIDDEN);
    for error in GuardError::ALL {
        assert!(!error.message().is_empty());
        assert_eq!(error.to_string(), error.message());
    }
}

#[test]
fn the_recording_route_takes_audio_l16_and_no_other_route_does() {
    let audio = |content_type: &'static str| {
        headers(&[("host", "127.0.0.1"), ("content-type", content_type)])
    };
    for accepted in [
        "audio/L16;rate=16000",
        "Audio/l16; rate=16000; channels=1",
        "audio/L16",
    ] {
        assert_eq!(
            check(&Method::POST, SPEECH_TRANSCRIBE, &audio(accepted)),
            Ok(()),
            "{accepted}"
        );
    }
    for refused in [
        "application/json",
        "audio/wav",
        "application/x-www-form-urlencoded",
    ] {
        assert_eq!(
            check(&Method::POST, SPEECH_TRANSCRIBE, &audio(refused)),
            Err(GuardError::NotAudio),
            "{refused}"
        );
    }
    assert_eq!(
        check(
            &Method::POST,
            SPEECH_TRANSCRIBE,
            &headers(&[("host", "127.0.0.1")])
        ),
        Err(GuardError::NotAudio)
    );
    assert_eq!(
        check(&Method::POST, "/dev/scene", &audio("audio/L16;rate=16000")),
        Err(GuardError::NotJson),
        "a JSON route refuses audio"
    );
    assert!(GuardError::NotAudio.message().contains("audio/L16"));
    assert_eq!(
        GuardError::NotAudio.status(),
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
}

#[test]
fn the_recording_route_still_enforces_the_origin_and_the_fetch_site() {
    let with = |name: &'static str, value: &'static str| {
        headers(&[
            ("host", "127.0.0.1"),
            ("content-type", "audio/L16;rate=16000"),
            (name, value),
        ])
    };
    assert_eq!(
        check(
            &Method::POST,
            SPEECH_TRANSCRIBE,
            &with("origin", "http://localhost:3000")
        ),
        Ok(())
    );
    assert_eq!(
        check(
            &Method::POST,
            SPEECH_TRANSCRIBE,
            &with("origin", "http://evil.example")
        ),
        Err(GuardError::ForeignOrigin)
    );
    assert_eq!(
        check(
            &Method::POST,
            SPEECH_TRANSCRIBE,
            &with("sec-fetch-site", "cross-site")
        ),
        Err(GuardError::CrossSiteRequest)
    );
    assert_eq!(
        check(
            &Method::POST,
            SPEECH_TRANSCRIBE,
            &with("sec-fetch-site", "same-origin")
        ),
        Ok(())
    );
    let foreign_host = headers(&[
        ("host", "example.com"),
        ("content-type", "audio/L16;rate=16000"),
    ]);
    assert_eq!(
        check(&Method::POST, SPEECH_TRANSCRIBE, &foreign_host),
        Err(GuardError::ForeignHost)
    );
}

/// The player listener's audience: one network address, on port 7880.
fn players() -> Audience {
    Audience::Players {
        addresses: vec![std::net::IpAddr::from([192, 168, 1, 20])],
        port: 7880,
    }
}

#[test]
fn the_player_listener_answers_this_machines_address_and_loopback_on_its_port_only() {
    for host in [
        "192.168.1.20:7880",
        "127.0.0.1:7880",
        "localhost:7880",
        "[::1]:7880",
    ] {
        assert_eq!(
            check_for(
                &players(),
                &Method::GET,
                "/play",
                &headers(&[("host", host)])
            ),
            Ok(()),
            "{host}"
        );
    }
    for host in [
        "192.168.1.20",
        "192.168.1.20:7879",
        "192.168.1.21:7880",
        "evil.example:7880",
        "192.168.1.20:phone",
    ] {
        assert_eq!(
            check_for(
                &players(),
                &Method::GET,
                "/play",
                &headers(&[("host", host)])
            ),
            Err(GuardError::ForeignHost),
            "{host}"
        );
    }
}

#[test]
fn the_player_listener_takes_a_same_origin_report_and_refuses_a_cross_site_one() {
    let report = |origin: &str, site: &str| {
        headers(&[
            ("host", "192.168.1.20:7880"),
            ("content-type", "application/json"),
            ("origin", origin),
            ("sec-fetch-site", site),
        ])
    };
    let path = df_playground::path::CLIENT_REPORT;
    assert_eq!(
        check_for(
            &players(),
            &Method::POST,
            path,
            &report("http://192.168.1.20:7880", "same-origin")
        ),
        Ok(())
    );
    assert_eq!(
        check_for(
            &players(),
            &Method::POST,
            path,
            &report("http://evil.example", "cross-site")
        ),
        Err(GuardError::ForeignOrigin)
    );
    assert_eq!(
        check_for(
            &players(),
            &Method::POST,
            path,
            &report("http://192.168.1.20:7880", "cross-site")
        ),
        Err(GuardError::CrossSiteRequest)
    );
    let form = headers(&[
        ("host", "192.168.1.20:7880"),
        ("content-type", "text/plain"),
    ]);
    assert_eq!(
        check_for(&players(), &Method::POST, path, &form),
        Err(GuardError::NotJson)
    );
}

#[test]
fn the_developer_api_still_refuses_this_machines_network_address() {
    assert_eq!(
        check(
            &Method::GET,
            "/canvas.json",
            &headers(&[("host", "192.168.1.20:7879")])
        ),
        Err(GuardError::ForeignHost)
    );
}

#[test]
fn a_developer_header_is_refused_on_the_player_listener_and_taken_on_the_loopback_one() {
    let players = Audience::Players {
        addresses: Vec::new(),
        port: 7880,
    };
    let as_seat = headers(&[("host", "127.0.0.1:7880"), ("x-df-dev-seat", "3")]);
    assert_eq!(
        check_for(&players, &Method::GET, "/play/seat/view", &as_seat),
        Err(GuardError::DevHeader)
    );
    assert_eq!(GuardError::DevHeader.status(), StatusCode::FORBIDDEN);
    let loopback = headers(&[("host", "127.0.0.1:7879"), ("x-df-dev-seat", "3")]);
    assert_eq!(
        check_for(
            &Audience::Developer,
            &Method::GET,
            "/play/seat/view",
            &loopback
        ),
        Ok(())
    );
}

#[test]
fn a_table_audience_answers_only_requests_for_its_own_origin() {
    let table = Audience::table("https://abc123.tables.example");
    let get = |host: &str| check_for(&table, &Method::GET, "/play", &headers(&[("host", host)]));
    // The origin's host, with or without the scheme's default port, in any case.
    for host in [
        "abc123.tables.example",
        "abc123.tables.example:443",
        "ABC123.Tables.Example",
    ] {
        assert_eq!(get(host), Ok(()), "{host}");
    }
    // Nothing else: not another table, not the connected address, not a loopback name, not
    // another port, and no host at all.
    for host in [
        "abc124.tables.example",
        "abc123.tables.example:8443",
        "127.0.0.1:7100",
        "localhost",
        "abc123.tables.example.evil.test",
        "evil.test",
    ] {
        assert_eq!(get(host), Err(GuardError::ForeignHost), "{host}");
    }
    assert_eq!(
        check_for(&table, &Method::GET, "/play", &HeaderMap::new()),
        Err(GuardError::ForeignHost)
    );
    // A change must come from a page of that origin.
    let post = |origin: &str| {
        check_for(
            &table,
            &Method::POST,
            "/play/hello",
            &headers(&[
                ("host", "abc123.tables.example"),
                ("content-type", "application/json"),
                ("origin", origin),
            ]),
        )
    };
    assert_eq!(post("https://abc123.tables.example"), Ok(()));
    assert_eq!(post("https://evil.test"), Err(GuardError::ForeignOrigin));
    // A plain-http table's default port is 80.
    let plain = Audience::table("http://t.test");
    assert_eq!(
        check_for(
            &plain,
            &Method::GET,
            "/play",
            &headers(&[("host", "t.test:80")])
        ),
        Ok(())
    );
    // A port in the origin is the only port.
    let ported = Audience::table("https://t.test:8443");
    assert_eq!(
        check_for(
            &ported,
            &Method::GET,
            "/play",
            &headers(&[("host", "t.test:8443")])
        ),
        Ok(())
    );
    assert_eq!(
        check_for(
            &ported,
            &Method::GET,
            "/play",
            &headers(&[("host", "t.test")])
        ),
        Err(GuardError::ForeignHost)
    );
}

#[test]
fn origin_check_enforces_scheme_consistency_and_rejects_https_downgrade() {
    let table = Audience::table("https://abc123.tables.example");
    // Public HTTPS table refuses http:// Origin downgrade and non-HTTP schemes.
    for bad_origin in [
        "http://abc123.tables.example",
        "file://abc123.tables.example",
        "javascript://abc123.tables.example",
    ] {
        assert_eq!(
            check_for(
                &table,
                &Method::POST,
                "/play/hello",
                &headers(&[
                    ("host", "abc123.tables.example"),
                    ("content-type", "application/json"),
                    ("origin", bad_origin),
                ]),
            ),
            Err(GuardError::ForeignOrigin),
            "expected ForeignOrigin for {bad_origin}"
        );
    }

    // X-Forwarded-Proto: https rejects http:// Origin downgrade even on Players audience.
    assert_eq!(
        check_for(
            &players(),
            &Method::POST,
            "/play/hello",
            &headers(&[
                ("host", "192.168.1.20:7880"),
                ("content-type", "application/json"),
                ("x-forwarded-proto", "https"),
                ("origin", "http://192.168.1.20:7880"),
            ]),
        ),
        Err(GuardError::ForeignOrigin)
    );
    assert_eq!(
        check_for(
            &players(),
            &Method::POST,
            "/play/hello",
            &headers(&[
                ("host", "192.168.1.20:7880"),
                ("content-type", "application/json"),
                ("x-forwarded-proto", "https"),
                ("origin", "https://192.168.1.20:7880"),
            ]),
        ),
        Ok(())
    );
}

#[test]
fn origin_and_sec_fetch_site_fail_closed_on_non_ascii_paths_userinfo_and_spoofed_xfp() {
    use crate::guard::check_for_peer;

    // Non-ASCII Origin must fail closed with ForeignOrigin (never silently skipped).
    let mut bad_origin = headers(&[
        ("host", "192.168.1.20:7880"),
        ("content-type", "application/json"),
    ]);
    bad_origin.insert(
        header::ORIGIN,
        HeaderValue::from_bytes(b"http://192.168.1.20:7880\xff").unwrap(),
    );
    assert_eq!(
        check_for(&players(), &Method::POST, "/play/hello", &bad_origin),
        Err(GuardError::ForeignOrigin)
    );

    // Non-ASCII Sec-Fetch-Site must fail closed with CrossSiteRequest.
    let mut bad_site = headers(&[
        ("host", "192.168.1.20:7880"),
        ("content-type", "application/json"),
        ("origin", "http://192.168.1.20:7880"),
    ]);
    bad_site.insert(
        header::HeaderName::from_static("sec-fetch-site"),
        HeaderValue::from_bytes(b"cross\xffsite").unwrap(),
    );
    assert_eq!(
        check_for(&players(), &Method::POST, "/play/hello", &bad_site),
        Err(GuardError::CrossSiteRequest)
    );

    // Origin with path, query, fragment, or userinfo must be rejected (no truncation at '/').
    for tricky in [
        "http://192.168.1.20:7880/path",
        "http://192.168.1.20:7880?q=1",
        "http://192.168.1.20:7880#frag",
        "http://192.168.1.20:7880@evil.test",
        "http://user@192.168.1.20:7880",
    ] {
        assert_eq!(
            check_for(
                &players(),
                &Method::POST,
                "/play/hello",
                &headers(&[
                    ("host", "192.168.1.20:7880"),
                    ("content-type", "application/json"),
                    ("origin", tricky),
                ]),
            ),
            Err(GuardError::ForeignOrigin),
            "expected ForeignOrigin for {tricky}"
        );
    }

    // Leftmost client-spoofed `X-Forwarded-Proto: http, https` uses rightmost (`https`),
    // rejecting `http://` Origin downgrade.
    let spoofed_xfp = headers(&[
        ("host", "192.168.1.20:7880"),
        ("content-type", "application/json"),
        ("x-forwarded-proto", "http, https"),
        ("origin", "http://192.168.1.20:7880"),
    ]);
    assert_eq!(
        check_for_peer(
            &players(),
            &Method::POST,
            "/play/hello",
            &spoofed_xfp,
            Some(std::net::IpAddr::from([127, 0, 0, 1])),
        ),
        Err(GuardError::ForeignOrigin)
    );

    // Non-loopback peer on Players audience cannot spoof X-Forwarded-Proto.
    assert_eq!(
        check_for_peer(
            &players(),
            &Method::POST,
            "/play/hello",
            &spoofed_xfp,
            Some(std::net::IpAddr::from([192, 168, 1, 55])),
        ),
        Ok(())
    );

    // Alternative dev header prefix `x-dungeonflux-dev-*` is refused on non-Developer audiences.
    assert_eq!(
        check_for(
            &players(),
            &Method::GET,
            "/play/seat/view",
            &headers(&[
                ("host", "192.168.1.20:7880"),
                ("x-dungeonflux-dev-seat", "1"),
            ]),
        ),
        Err(GuardError::DevHeader)
    );
}
