//! Wire contracts and pure-Rust stylesheet renderer for Lua-driven runtime UI CRUD patches.
//!
//! Re-exports the canonical [`df_campaign_wire::lua_ui`] DTOs, sanitizers, and stylesheet renderer
//! so both the native roleplay host (`df-roleplay-script` / `df-table-host`) and
//! `wasm32-unknown-unknown` browser clients (`df-playground`) share one single source of truth,
//! keeping only `parse_ui_patch_response` for `GET /play/ui/lua` JSON envelope decoding.

pub use df_campaign_wire::lua_ui::*;

/// Parses a `GET /play/ui/lua` JSON response body, accepting either a raw [`UiPatchDocument`]
/// or a `DevReply::Done { value: UiPatchDocument }` envelope.
pub fn parse_ui_patch_response(body: &str) -> Result<UiPatchDocument, serde_json::Error> {
    let value: serde_json::Value = serde_json::from_str(body)?;
    if let Some(outcome) = value.get("outcome").and_then(serde_json::Value::as_str) {
        if outcome == "done"
            && let Some(inner) = value.get("value")
        {
            return serde_json::from_value(inner.clone());
        }
        return Err(serde::de::Error::custom(format!(
            "ui patch host reply was rejected: {outcome}"
        )));
    }
    serde_json::from_value(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_direct_and_envelope_patch_documents() {
        let raw = r##"{
            "revision": 7,
            "css_vars": { "--accent": "#c89d54" },
            "style_rules": [{
                "id": "r1",
                "surface": "tv",
                "selector": ".tv-heading",
                "declarations": { "letter-spacing": "0.08em" }
            }],
            "overrides": [{
                "id": "ov1",
                "selector": ".tv-title",
                "surface": "both",
                "text": "Chapter II",
                "add_classes": ["is-epic"]
            }],
            "custom_blocks": [{
                "id": "banner-1",
                "surface": "phone",
                "slot": "main_top",
                "kind": "banner",
                "title": "Tavern Bell",
                "text": "The bells toll."
            }],
            "deleted_selectors": [".legacy-badge"]
        }"##;
        let doc = parse_ui_patch_response(raw).expect("direct patch parses");
        assert_eq!(doc.revision, 7);
        assert_eq!(
            doc.css_vars.get("--accent").map(String::as_str),
            Some("#c89d54")
        );
        assert_eq!(doc.custom_blocks.len(), 1);
        assert!(doc.custom_blocks[0].visible);
        assert_eq!(doc.custom_blocks[0].slot, UiMountSlot::MainTop);
        assert_eq!(doc.custom_blocks[0].kind, UiBlockKind::Banner);

        let wrapped = format!(r#"{{"outcome":"done","value":{raw}}}"#);
        let unwrapped = parse_ui_patch_response(&wrapped).expect("envelope patch parses");
        assert_eq!(unwrapped, doc);

        let rejected = r#"{"outcome":"rejected","error":null,"message":"denied"}"#;
        assert!(parse_ui_patch_response(rejected).is_err());
    }
}
