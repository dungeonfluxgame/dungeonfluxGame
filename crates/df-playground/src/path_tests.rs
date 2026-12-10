use crate::limits::MEDIA_LINK_LIFETIME_S;
use crate::path::{forget_media_links, keeps_link, media_file, remember_media_links};

fn link(expires: u64) -> String {
    format!("{expires}.abcdef")
}

#[test]
fn a_kept_link_stays_until_a_newer_one_lasts_half_a_lifetime_longer() {
    let kept = link(10_000);
    let half = MEDIA_LINK_LIFETIME_S / 2;
    assert!(keeps_link(&kept, &link(10_000)));
    assert!(keeps_link(&kept, &link(10_000 + half - 1)));
    assert!(!keeps_link(&kept, &link(10_000 + half)));
    // An older link never replaces a newer one.
    assert!(keeps_link(&kept, &link(9_000)));
    // A link that cannot be read is replaced, and an unreadable offer is not kept over nothing.
    assert!(!keeps_link("garbage", &link(10_000)));
    assert!(!keeps_link(&kept, "garbage"));
}

#[test]
fn a_files_address_stays_the_same_across_answers_and_a_new_host_forgets_it() {
    forget_media_links();
    remember_media_links(&format!("plate.png={}", link(1_000)));
    let first = media_file("plate.png");
    assert_eq!(
        first,
        format!("/playground/media/plate.png?ml={}", link(1_000))
    );
    remember_media_links(&format!(
        "plate.png={};hero.png={}",
        link(1_001),
        link(1_001)
    ));
    assert_eq!(
        media_file("plate.png"),
        first,
        "a poll later the address is the same"
    );
    assert_eq!(
        media_file("hero.png"),
        format!("/playground/media/hero.png?ml={}", link(1_001))
    );
    let later = link(1_000 + MEDIA_LINK_LIFETIME_S / 2);
    remember_media_links(&format!("plate.png={later}"));
    assert_eq!(
        media_file("plate.png"),
        format!("/playground/media/plate.png?ml={later}")
    );
    forget_media_links();
    assert_eq!(media_file("plate.png"), "/playground/media/plate.png");
}

#[test]
fn scrub_secret_query_params_strips_bearer_secrets_and_preserves_safe_params() {
    use crate::path::{scrub_secret_query_params, url_param_value};

    // Strips ?code=, ?host=, and ?account_token= while preserving pathname and safe query params.
    assert_eq!(
        scrub_secret_query_params(
            "/play",
            "?code=ABC234&host=secret-host-key&account_token=DFACCT1:sig",
            "",
        ),
        Some("/play".to_owned())
    );
    assert_eq!(
        scrub_secret_query_params(
            "/play",
            "?view=compact&host=secret&code=ABC234&theme=dark&account_token=tok",
            "#section",
        ),
        Some("/play?view=compact&theme=dark#section".to_owned())
    );

    // Case-insensitive secret parameter names are also scrubbed.
    assert_eq!(
        scrub_secret_query_params("/play", "?CODE=ABC234&Host=sec&safe=1", ""),
        Some("/play?safe=1".to_owned())
    );

    // Fragment-delivered secrets are readable via url_param_value and scrubbed from hash.
    assert_eq!(
        url_param_value(
            "?host=query_host",
            "#host=hash_host&code=XYZ789&account_token=DFACCT1:h",
            "host"
        ),
        Some("hash_host")
    );
    assert_eq!(url_param_value("?code=ABC234", "", "code"), Some("ABC234"));
    assert_eq!(
        scrub_secret_query_params(
            "/play",
            "?view=compact",
            "#host=hash_host&tab=sheet&account_token=tok",
        ),
        Some("/play?view=compact#tab=sheet".to_owned())
    );

    // Safe URLs without secret parameters return None (no unnecessary history replacement).
    assert_eq!(
        scrub_secret_query_params("/play", "?view=compact&theme=dark", "#section"),
        None
    );
    assert_eq!(scrub_secret_query_params("/play", "", ""), None);
}
