use super::*;

const SESSION: &str = "0123456789abcdef0123456789abcdef";

fn refused(tables: &str, portal: &str) -> TableOriginError {
    TableOrigin::configured(tables, portal).expect_err("the pair is refused")
}

fn passes(tables: &str, portal: &str) {
    TableOrigin::configured(tables, portal).expect("the pair is accepted");
}

#[test]
fn a_sibling_a_parent_a_child_and_the_same_host_share_a_registrable_domain() {
    for (tables, portal) in [
        ("tables.example.com", "https://portal.example.com"),
        ("example.com", "https://portal.example.com"),
        ("t.portal.example.com", "https://portal.example.com"),
        ("portal.example.com", "https://portal.example.com"),
        ("a.example.co.uk", "https://b.example.co.uk"),
    ] {
        assert_eq!(
            refused(tables, portal),
            TableOriginError::SameRegistrableDomain,
            "{tables} {portal}"
        );
    }
}

#[test]
fn another_registrable_domain_passes_including_under_a_multi_label_suffix() {
    passes("tables.example.net", "https://portal.example.com");
    passes("example.co.uk", "https://example.com");
    passes("tables.example.co.uk", "https://portal.example.com:8443");
}

#[test]
fn a_private_suffix_makes_each_name_under_it_its_own_registrable_domain() {
    passes("a.github.io", "https://b.github.io");
    assert_eq!(
        refused("github.io", "https://portal.example.com"),
        TableOriginError::NoRegistrableDomain,
        "a suffix itself has none"
    );
}

#[test]
fn wildcard_and_exception_rules_decide_the_registrable_domain() {
    // `*.ck` makes `a.ck` a suffix; `!www.ck` makes `www.ck` a registrable domain.
    passes("x.a.ck", "https://y.a.ck");
    assert_eq!(
        refused("a.www.ck", "https://b.www.ck"),
        TableOriginError::SameRegistrableDomain
    );
    assert_eq!(
        refused("a.ck", "https://portal.example.com"),
        TableOriginError::NoRegistrableDomain
    );
}

#[test]
fn case_a_trailing_dot_and_punycode_are_canonical_and_other_non_ascii_is_refused() {
    assert_eq!(
        refused("Tables.EXAMPLE.com.", "https://PORTAL.example.com"),
        TableOriginError::SameRegistrableDomain
    );
    passes("xn--bcher-kva.example.net", "https://portal.example.com");
    assert_eq!(
        refused("b\u{fc}cher.example.net", "https://portal.example.com"),
        TableOriginError::NotAscii
    );
    assert_eq!(
        refused("tables..example.net", "https://portal.example.com"),
        TableOriginError::Malformed
    );
}

#[test]
fn a_local_host_or_a_bad_origin_has_no_configuration() {
    assert_eq!(
        refused("tables.example.net", "http://localhost:8099"),
        TableOriginError::NoRegistrableDomain
    );
    assert_eq!(
        refused("tables.example.net", "portal.example.com"),
        TableOriginError::Malformed
    );
}

fn production() -> TableOrigin {
    TableOrigin::configured("tables.example.net", "https://portal.example.com").unwrap()
}

fn display() -> String {
    format!("https://{SESSION}.tables.example.net/tv?k=abc-DEF_1.2~3")
}

fn join() -> String {
    format!("https://{SESSION}.tables.example.net/play?k=abc&code=ABC234")
}

#[test]
fn the_exact_display_and_join_links_pass_and_urls_are_built_on_the_session_host() {
    let origin = production();
    assert_eq!(origin.check_display(SESSION, &display()), Ok(()));
    assert_eq!(origin.check_join(SESSION, &join(), "ABC234"), Ok(()));
    assert_eq!(
        origin.url_for(SESSION, "/tv", "k=abc-DEF_1.2~3"),
        Some(display())
    );
    assert_eq!(TableOrigin::none().url_for(SESSION, "/tv", "k=a"), None);
}

#[test]
fn every_departure_from_the_display_shape_is_refused() {
    let origin = production();
    let tv = |tail: &str| format!("https://{SESSION}.tables.example.net{tail}");
    for (url, why) in [
        (
            format!("http://{SESSION}.tables.example.net/tv?k=a"),
            LinkRefusal::Scheme,
        ),
        (
            format!("https://{SESSION}.tables.example.net:8443/tv?k=a"),
            LinkRefusal::Host,
        ),
        (
            format!("https://{SESSION}.tables.example.net:443/tv?k=a"),
            LinkRefusal::Host,
        ),
        (
            format!("https://x@{SESSION}.tables.example.net/tv?k=a"),
            LinkRefusal::Host,
        ),
        (
            format!("https://{SESSION}.tables.example.com/tv?k=a"),
            LinkRefusal::Host,
        ),
        (
            format!("https://{SESSION}.sub.tables.example.net/tv?k=a"),
            LinkRefusal::Host,
        ),
        (
            "https://0000.tables.example.net/tv?k=a".to_owned(),
            LinkRefusal::Host,
        ),
        ("/tv?k=a".to_owned(), LinkRefusal::Scheme),
        (tv("/play?k=a"), LinkRefusal::Path),
        (tv("/tv/?k=a"), LinkRefusal::Path),
        (tv("/tv/x?k=a"), LinkRefusal::Path),
        (tv("/tv"), LinkRefusal::Query),
        (tv("/tv?k="), LinkRefusal::Query),
        (tv("/tv?k=a&k=b"), LinkRefusal::Query),
        (tv("/tv?k=a&code=ABC234"), LinkRefusal::Query),
        (tv("/tv?code=a"), LinkRefusal::Query),
        (tv("/tv?k=a#frag"), LinkRefusal::Query),
        (tv("/tv?k=a%20b"), LinkRefusal::Query),
        (tv("/tv?k=a b"), LinkRefusal::Host),
    ] {
        assert_eq!(origin.check_display(SESSION, &url), Err(why), "{url}");
    }
    assert_eq!(
        origin.check_display("ffffffffffffffffffffffffffffffff", &display()),
        Err(LinkRefusal::Host),
        "another session's host"
    );
}

#[test]
fn every_departure_from_the_join_shape_is_refused() {
    let origin = production();
    let play = |tail: &str| format!("https://{SESSION}.tables.example.net{tail}");
    for (url, room, why) in [
        (play("/play?k=a"), "ABC234", LinkRefusal::RoomCode),
        (
            play("/play?k=a&code=ABC234&code=ABC234"),
            "ABC234",
            LinkRefusal::Query,
        ),
        (
            play("/play?k=a&k=b&code=ABC234"),
            "ABC234",
            LinkRefusal::Query,
        ),
        (play("/play?code=ABC234"), "ABC234", LinkRefusal::Query),
        (play("/play?k=&code=ABC234"), "ABC234", LinkRefusal::Query),
        (
            play("/play?k=a&code=ABC234&x=1"),
            "ABC234",
            LinkRefusal::Query,
        ),
        (
            play("/play?k=a&code=ABC235"),
            "ABC234",
            LinkRefusal::RoomCode,
        ),
        (
            play("/play?k=a&code=abc234"),
            "abc234",
            LinkRefusal::RoomCode,
        ),
        // The phone refuses 0, O, 1 and I: a code with one is not a code.
        (
            play("/play?k=a&code=ABC0O1"),
            "ABC0O1",
            LinkRefusal::RoomCode,
        ),
        (
            play("/play?k=a&code=ABCI23"),
            "ABCI23",
            LinkRefusal::RoomCode,
        ),
        (play("/play?k=a&code=ABC23"), "ABC23", LinkRefusal::RoomCode),
        (play("/tv?k=a&code=ABC234"), "ABC234", LinkRefusal::Path),
    ] {
        assert_eq!(origin.check_join(SESSION, &url, room), Err(why), "{url}");
    }
}

#[test]
fn an_unconfigured_origin_validates_nothing() {
    let none = TableOrigin::none();
    assert!(!none.is_configured());
    assert!(none.check_display(SESSION, &display()).is_err());
    assert!(none.check_join(SESSION, &join(), "ABC234").is_err());
}

#[test]
fn a_configured_port_is_part_of_the_origin_and_the_default_port_is_not_written() {
    let on_port =
        TableOrigin::configured("tables.example.net:8443", "https://portal.example.com").unwrap();
    let link = format!("https://{SESSION}.tables.example.net:8443/tv?k=a");
    assert_eq!(on_port.check_display(SESSION, &link), Ok(()));
    assert_eq!(
        on_port.check_display(
            SESSION,
            &format!("https://{SESSION}.tables.example.net/tv?k=a")
        ),
        Err(LinkRefusal::Host)
    );
    let default_port =
        TableOrigin::configured("tables.example.net:443", "https://portal.example.com").unwrap();
    assert_eq!(default_port.check_display(SESSION, &display()), Ok(()));
}

#[test]
fn only_a_preview_origin_accepts_http_and_only_on_its_port() {
    let preview = TableOrigin::preview("localtables.localhost", 8800);
    let link = format!("http://{SESSION}.localtables.localhost:8800/tv?k=a");
    assert_eq!(preview.check_display(SESSION, &link), Ok(()));
    assert_eq!(
        preview.check_display(
            SESSION,
            &format!("http://{SESSION}.localtables.localhost:8801/tv?k=a")
        ),
        Err(LinkRefusal::Host)
    );
    assert_eq!(
        preview.check_display(
            SESSION,
            &format!("https://{SESSION}.localtables.localhost:8800/tv?k=a")
        ),
        Err(LinkRefusal::Scheme)
    );
    assert_eq!(
        production().check_display(SESSION, &link),
        Err(LinkRefusal::Scheme)
    );
}
