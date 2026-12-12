use crate::limits::MEDIA_LINK_LIFETIME_S;
use crate::path::{
    forget_media_links, keeps_link, mark_media_links_stale, media_file, remember_media_links,
};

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
fn host_restart_keeps_signed_urls_until_fresh_media_links_replace_them_atomically() {
    forget_media_links();
    let old_head = "10000.oldsig";
    let old_plate = "10000.oldplate";
    remember_media_links(&format!("head-3.png={old_head};plate.png={old_plate}"));

    // On boot change, existing signed links stay in place (never emitting unsigned /media/ URLs).
    mark_media_links_stale();
    assert_eq!(
        media_file("head-3.png"),
        format!("/playground/media/head-3.png?ml={old_head}")
    );
    assert_eq!(
        media_file("plate.png"),
        format!("/playground/media/plate.png?ml={old_plate}")
    );

    // Fresh links from the restarted host replace stale entries immediately even when the expiry
    // is within half a lifetime of the old link (which `keeps_link` would normally hold).
    let fresh_plate = "10005.newsig";
    remember_media_links(&format!("plate.png={fresh_plate}"));
    assert_eq!(
        media_file("plate.png"),
        format!("/playground/media/plate.png?ml={fresh_plate}")
    );
    // Phone portrait link still waits for `/play/seat/view`, keeping its signed URL rather than
    // falling back to an unsigned URL.
    assert_eq!(
        media_file("head-3.png"),
        format!("/playground/media/head-3.png?ml={old_head}")
    );

    // Once `/play/seat/view` returns with fresh `x-df-media-links`, `head-3.png` swaps atomically.
    let fresh_head = "10006.newhead";
    remember_media_links(&format!("head-3.png={fresh_head}"));
    assert_eq!(
        media_file("head-3.png"),
        format!("/playground/media/head-3.png?ml={fresh_head}")
    );

    // Subsequent polls while fresh obey normal `keeps_link` caching hysteresis.
    remember_media_links("head-3.png=10010.ignored");
    assert_eq!(
        media_file("head-3.png"),
        format!("/playground/media/head-3.png?ml={fresh_head}")
    );
    forget_media_links();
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
    assert_eq!(
        scrub_secret_query_params(
            "/s/0123456789abcdef0123456789abcdef/tv",
            "",
            "#display_token=DFDISP1:abc.123",
        ),
        Some("/s/0123456789abcdef0123456789abcdef/tv".to_owned())
    );
}

#[test]
fn session_scoped_paths_prefix_stateful_routes_and_leave_static_assets_global() {
    use crate::path::{
        PLAY_ROOM, PLAY_SEAT_HOST_BATTLE, PLAY_SEAT_HOST_BATTLE_FINISH, PLAY_SEAT_TRANSCRIBE,
        THEME, TV_AUTH, current_session_id, is_valid_session_id, media_file, scoped_path,
        session_id_of_path, set_session_id, strip_session_prefix,
    };

    let sid = "0123456789abcdef0123456789abcdef";
    assert!(is_valid_session_id(sid));
    assert!(!is_valid_session_id("123"));
    assert!(!is_valid_session_id("../escape/session"));
    assert_eq!(session_id_of_path(&format!("/s/{sid}/tv")), Some(sid));
    assert_eq!(session_id_of_path(&format!("/s/{sid}/play")), Some(sid));
    assert_eq!(session_id_of_path("/tv"), None);
    assert_eq!(
        strip_session_prefix(&format!("/s/{sid}/tv/frame")),
        "/tv/frame"
    );
    assert_eq!(strip_session_prefix("/tv/frame"), "/tv/frame");

    set_session_id(Some(sid));
    assert_eq!(current_session_id().as_deref(), Some(sid));
    assert_eq!(scoped_path(PLAY_ROOM), format!("/s/{sid}/play/room"));
    assert_eq!(
        scoped_path(PLAY_SEAT_TRANSCRIBE),
        format!("/s/{sid}/play/seat/transcribe")
    );
    assert_eq!(scoped_path(TV_AUTH), format!("/s/{sid}/tv/auth"));
    assert_eq!(
        scoped_path("/playground/grpc"),
        format!("/s/{sid}/playground/grpc")
    );
    assert_eq!(
        media_file("plate.png"),
        format!("/s/{sid}/playground/media/plate.png")
    );
    assert_eq!(
        scoped_path("/battle?level=34eb266d&embedded=1"),
        format!("/s/{sid}/battle?level=34eb266d&embedded=1")
    );
    assert_eq!(
        scoped_path("/hand?level=34eb266d&hero=hero-1&embedded=1"),
        format!("/s/{sid}/hand?level=34eb266d&hero=hero-1&embedded=1")
    );
    assert_eq!(
        scoped_path(PLAY_SEAT_HOST_BATTLE),
        format!("/s/{sid}/play/seat/host/battle")
    );
    assert_eq!(
        scoped_path(PLAY_SEAT_HOST_BATTLE_FINISH),
        format!("/s/{sid}/play/seat/host/battle/finish")
    );
    // Static cacheable assets stay at root.
    assert_eq!(scoped_path(THEME), THEME);
    set_session_id(None);
    assert_eq!(scoped_path(PLAY_ROOM), PLAY_ROOM);
}
