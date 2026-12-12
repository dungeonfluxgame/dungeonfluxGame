use crate::wire::{ActRequest, CombatantVisual, HandError, OptionId, WeaponLoadout};

#[test]
fn act_request_and_visual_loadout_round_trip_with_optional_fields() {
    let req = ActRequest {
        hero: "hero_fighter".to_owned(),
        option: OptionId { stamp: 4, index: 2 },
        client_request_id: Some("bh-1000-1".to_owned()),
    };
    let encoded = serde_json::to_string(&req).expect("encoded");
    let decoded: ActRequest = serde_json::from_str(&encoded).expect("decoded");
    assert_eq!(decoded, req);

    let visual = CombatantVisual {
        loadout: Some(WeaponLoadout {
            main_hand: Some("longsword".to_owned()),
            off_hand: Some("shield".to_owned()),
            ranged: Some("javelin".to_owned()),
            focus: None,
            versatile_two_handed: false,
        }),
        ..CombatantVisual::default()
    };
    let v_json = serde_json::to_string(&visual).expect("visual json");
    let v_back: CombatantVisual = serde_json::from_str(&v_json).expect("visual back");
    assert_eq!(v_back, visual);
}

#[test]
fn an_option_id_travels_as_stamp_colon_index_and_reads_back() {
    let id = OptionId {
        stamp: 12,
        index: 3,
    };
    let text = serde_json::to_string(&id).expect("written");
    assert_eq!(text, "\"12:3\"");
    assert_eq!(serde_json::from_str::<OptionId>(&text).expect("read"), id);
}

#[test]
fn an_option_id_without_two_numbers_is_refused() {
    for text in ["\"12\"", "\"a:3\"", "\"12:-1\"", "\"\""] {
        assert!(serde_json::from_str::<OptionId>(text).is_err(), "{text}");
    }
}

#[test]
fn an_act_request_with_an_unknown_field_is_refused() {
    let body = r#"{"hero":"hero_fighter","option":"1:2","rules":"mine"}"#;
    assert!(serde_json::from_str::<ActRequest>(body).is_err());
}

#[test]
fn every_hand_error_key_is_its_serde_name() {
    for error in HandError::ALL {
        let written = serde_json::to_string(&error).expect("written");
        assert_eq!(written, format!("\"{}\"", error.key()));
        assert_eq!(HandError::from_key(error.key()), Some(error));
    }
}
