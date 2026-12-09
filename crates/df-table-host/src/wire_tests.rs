use serde_json::json;

use df_table::event::RejectionCause;

use crate::dev_http::DevReply;
use crate::limits::MAXIMUM_LISTED_PROBLEMS;
use crate::server::request::{HostError, HostReply};
use crate::wire::{Changed, EffectRequest, MediaAdd, ValueForm, capped};

#[test]
fn a_request_without_a_value_form_reads_its_values_as_json() {
    let request: EffectRequest =
        serde_json::from_value(json!({"op": "set", "id": "pip", "field": "hp", "value": 3}))
            .expect("parses");
    assert!(matches!(
        request,
        EffectRequest::Set {
            values: ValueForm::Json,
            ..
        }
    ));
}

#[test]
fn every_request_survives_being_written_and_read_back() {
    let requests = vec![
        EffectRequest::Spawn {
            id: "pip".into(),
            kind: "character".into(),
            x: Some(1.5),
            y: None,
            fields: serde_json::Map::from_iter([("name".to_owned(), json!("Pip"))]),
            values: ValueForm::Text,
        },
        EffectRequest::Despawn { id: "pip".into() },
        EffectRequest::Set {
            id: "pip".into(),
            field: "hp".into(),
            value: json!(3),
            values: ValueForm::Json,
        },
        EffectRequest::Move {
            id: "pip".into(),
            x: 1.0,
            y: 2.0,
        },
        EffectRequest::Clear {},
    ];
    for request in requests {
        let text = serde_json::to_string(&request).expect("writes");
        let back: EffectRequest = serde_json::from_str(&text).expect("reads");
        assert_eq!(back, request);
    }
}

#[test]
fn a_clear_request_with_an_extra_key_is_refused_like_every_other_request() {
    for text in [
        r#"{"op": "clear", "everything": true}"#,
        r#"{"op": "despawn", "id": "pip", "force": true}"#,
        r#"{"op": "teleport"}"#,
    ] {
        assert!(
            serde_json::from_str::<EffectRequest>(text).is_err(),
            "{text}"
        );
    }
}

#[test]
fn a_change_reply_is_the_dev_envelope_and_reads_back_the_same() {
    let done: HostReply<Changed> = DevReply::Done {
        value: Changed {
            revision: 4,
            notices: vec!["note".into()],
        },
    };
    assert_eq!(
        serde_json::to_value(&done).expect("writes"),
        json!({"outcome": "done", "value": {"revision": 4, "notices": ["note"]}})
    );
    let rejected: HostReply<Changed> = DevReply::rejected(HostError::InvalidEffect {
        cause: RejectionCause::DuplicateElement,
        detail: "no".into(),
    });
    let text = serde_json::to_string(&rejected).expect("writes");
    assert!(text.contains(r#""error":{"error":"invalid_effect","cause":"duplicate_element""#));
    assert_eq!(
        serde_json::from_str::<HostReply<Changed>>(&text).expect("reads"),
        rejected
    );
}

#[test]
fn a_long_list_of_problems_is_cut_with_a_count_of_the_rest() {
    let many: Vec<String> = (0..MAXIMUM_LISTED_PROBLEMS + 7)
        .map(|index| index.to_string())
        .collect();
    let cut = capped(many);
    assert_eq!(cut.len(), MAXIMUM_LISTED_PROBLEMS + 1);
    assert_eq!(cut.last().map(String::as_str), Some("and 7 more"));
    let few = vec!["a".to_owned()];
    assert_eq!(capped(few.clone()), few);
}

#[test]
fn a_media_add_sent_in_pieces_reads_back_as_the_same_add() {
    let (opening, closing) = MediaAdd::streamed_ends("say \"hi\".png").unwrap();
    let body = format!("{opening}aGk={closing}");
    let read: MediaAdd = serde_json::from_str(&body).unwrap();
    assert_eq!(
        read,
        MediaAdd {
            name: "say \"hi\".png".to_owned(),
            data_base64: "aGk=".to_owned(),
        }
    );
}
