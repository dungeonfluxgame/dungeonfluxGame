//! The page's role: read from the address, the devices it draws and the names it keeps.

use crate::controls::Device;
use crate::role::PageRole;

#[test]
fn each_role_key_is_its_serde_name_and_reads_back() {
    for role in PageRole::ALL {
        let serde_name = serde_json::to_string(&role).unwrap();
        assert_eq!(serde_name, format!("\"{}\"", role.key()));
        assert_eq!(PageRole::from_key(role.key()), Some(role));
    }
}

#[test]
#[cfg(feature = "studio")]
fn the_play_and_tv_addresses_pick_their_roles_and_playground_stays_studio() {
    assert_eq!(PageRole::of_path("/play"), PageRole::Phone);
    assert_eq!(PageRole::of_path("/play/"), PageRole::Phone);
    assert_eq!(PageRole::of_path("/tv"), PageRole::Tv);
    assert_eq!(PageRole::of_path("/tv/"), PageRole::Tv);
    assert_eq!(PageRole::of_path("/playground"), PageRole::Playground);
    assert_eq!(PageRole::of_path("/playground/"), PageRole::Playground);
    assert_eq!(PageRole::of_path("/player"), PageRole::Playground);
    assert_eq!(PageRole::of_path("/tvshow"), PageRole::Playground);
    assert_eq!(PageRole::of_path("/"), PageRole::Playground);
}

#[test]
#[cfg(not(feature = "studio"))]
fn without_the_studio_tv_is_tv_and_every_other_address_is_a_phone() {
    assert_eq!(PageRole::of_path("/tv"), PageRole::Tv);
    assert_eq!(PageRole::of_path("/tv/"), PageRole::Tv);
    for address in ["/play", "/playground", "/player", "/tvshow", "/"] {
        assert_eq!(PageRole::of_path(address), PageRole::Phone, "{address}");
    }
}

#[test]
fn a_phone_draws_only_the_phone_and_a_tv_draws_only_the_tv() {
    for chosen in Device::ALL {
        assert_eq!(PageRole::Phone.shown_device(chosen), Device::Phone);
        assert_eq!(PageRole::Tv.shown_device(chosen), Device::Tv);
        assert_eq!(PageRole::Playground.shown_device(chosen), chosen);
    }
    assert!(!PageRole::Phone.reads_canvas());
    assert!(PageRole::Tv.reads_canvas());
    assert!(PageRole::Playground.reads_canvas());
    assert!(PageRole::Tv.keeps_screen_awake());
    assert!(PageRole::Phone.keeps_screen_awake());
    assert!(!PageRole::Playground.keeps_screen_awake());
    assert_eq!(PageRole::Tv.frame_path(), crate::path::DISPLAY_FRAME);
    assert_eq!(PageRole::Phone.frame_path(), crate::path::FRAME);
    assert_eq!(PageRole::Playground.frame_path(), crate::path::FRAME);
}

#[test]
fn session_scoped_tv_and_play_paths_pick_expected_roles() {
    let sid = "0123456789abcdef0123456789abcdef";
    assert_eq!(PageRole::of_path(&format!("/s/{sid}/tv")), PageRole::Tv);
    assert_eq!(PageRole::of_path(&format!("/s/{sid}/tv/")), PageRole::Tv);
    assert_eq!(
        PageRole::of_path(&format!("/s/{sid}/play")),
        PageRole::Phone
    );
    assert_eq!(
        PageRole::of_path(&format!("/s/{sid}/play/")),
        PageRole::Phone
    );
}

#[test]
fn a_kept_phone_name_is_used_only_when_it_is_one_the_phone_makes() {
    let name = PageRole::Phone.client_name(0x00c0_ffee);
    assert_eq!(name, "phone-00c0ffee");
    assert!(PageRole::Phone.is_client_name(&name));
    assert!(!PageRole::Playground.is_client_name(&name));
    assert!(!PageRole::Tv.is_client_name(&name));
    let tv_name = PageRole::Tv.client_name(0x00c0_ffee);
    assert_eq!(tv_name, "tv-00c0ffee");
    assert!(PageRole::Tv.is_client_name(&tv_name));
    assert!(!PageRole::Phone.is_client_name(&tv_name));
    assert!(!PageRole::Phone.is_client_name("phone-00c0ffe"));
    assert!(!PageRole::Phone.is_client_name("phone-00c0ffeg"));
    assert!(!PageRole::Phone.is_client_name("phone-00c0ffee0"));
    assert!(!PageRole::Phone.is_client_name("phone00c0ffee"));
    assert!(!PageRole::Phone.is_client_name(""));
}
