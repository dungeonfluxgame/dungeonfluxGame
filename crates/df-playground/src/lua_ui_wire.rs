//! Wire contracts and pure-Rust stylesheet renderer for Lua-driven runtime UI CRUD patches.
//!
//! Mirrors `df_roleplay_script::ui_types` without depending on the server crate so this module
//! compiles on both native targets (for unit tests) and `wasm32-unknown-unknown`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Target client surface for a UI patch, block, override, or style rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiSurface {
    Tv,
    Phone,
    #[default]
    Both,
}

impl UiSurface {
    /// Query parameter value for `GET /play/ui/lua?surface=...`.
    pub const fn as_query_str(self) -> &'static str {
        match self {
            Self::Tv => "tv",
            Self::Phone => "phone",
            Self::Both => "both",
        }
    }
}

/// Named mount slot where a Lua-created [`UiCustomBlock`] is inserted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiMountSlot {
    Header,
    #[default]
    MainTop,
    MainBottom,
    Footer,
    TvHeading,
    TvStage,
    Overlay,
}

impl UiMountSlot {
    /// Stable wire name used in `data-lua-ui-slot` attributes.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Header => "header",
            Self::MainTop => "main_top",
            Self::MainBottom => "main_bottom",
            Self::Footer => "footer",
            Self::TvHeading => "tv_heading",
            Self::TvStage => "tv_stage",
            Self::Overlay => "overlay",
        }
    }
}

/// Visual primitive rendered for a Lua-created [`UiCustomBlock`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiBlockKind {
    Banner,
    #[default]
    Card,
    Paragraph,
    Button,
    Badge,
    Divider,
}

impl UiBlockKind {
    /// Stable wire name used in `data-lua-ui-kind` and CSS class names.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Banner => "banner",
            Self::Card => "card",
            Self::Paragraph => "paragraph",
            Self::Button => "button",
            Self::Badge => "badge",
            Self::Divider => "divider",
        }
    }
}

fn default_visible() -> bool {
    true
}

/// A custom UI block created, updated, or deleted at runtime by Lua (`rp_ui.*_block`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiCustomBlock {
    pub id: String,
    pub surface: UiSurface,
    pub slot: UiMountSlot,
    pub kind: UiBlockKind,
    pub title: Option<String>,
    pub text: Option<String>,
    pub label: Option<String>,
    pub action: Option<String>,
    pub tone: Option<String>,
    pub order: i32,
    #[serde(default = "default_visible")]
    pub visible: bool,
    pub styles: BTreeMap<String, String>,
}

impl Default for UiCustomBlock {
    fn default() -> Self {
        Self {
            id: String::new(),
            surface: UiSurface::Both,
            slot: UiMountSlot::MainTop,
            kind: UiBlockKind::Card,
            title: None,
            text: None,
            label: None,
            action: None,
            tone: None,
            order: 0,
            visible: true,
            styles: BTreeMap::new(),
        }
    }
}

/// A runtime override targeting an existing DOM node by CSS selector.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiNodeOverride {
    pub id: String,
    pub selector: String,
    pub surface: UiSurface,
    pub text: Option<String>,
    pub visible: Option<bool>,
    pub add_classes: Vec<String>,
    pub remove_classes: Vec<String>,
    pub attrs: BTreeMap<String, String>,
    pub styles: BTreeMap<String, String>,
    pub order: Option<i32>,
}

/// A runtime CSS style rule emitted by Lua (`rp_ui.create_style`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiStyleRule {
    pub id: String,
    pub surface: UiSurface,
    pub selector: String,
    pub declarations: BTreeMap<String, String>,
}

/// Complete UI patch document produced by the host's Lua UI engine.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPatchDocument {
    pub revision: u64,
    pub css_vars: BTreeMap<String, String>,
    pub style_rules: Vec<UiStyleRule>,
    pub overrides: Vec<UiNodeOverride>,
    pub custom_blocks: Vec<UiCustomBlock>,
    pub deleted_selectors: Vec<String>,
}

/// Returns whether a rule targeting `rule` applies to the `current` client surface.
pub fn surface_matches(rule: UiSurface, current: UiSurface) -> bool {
    matches!(rule, UiSurface::Both) || rule == current
}

/// Returns whether `name` is a valid CSS custom property name (`--[a-zA-Z0-9_-]+`).
pub fn is_safe_css_var_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("--") else {
        return false;
    };
    !rest.is_empty()
        && rest
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Returns whether `name` is a valid CSS property or custom property name.
pub fn is_safe_css_prop_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Returns whether `value` is safe to embed in a CSS declaration (rejects `{`, `}`, `;`, `<`, `>`).
pub fn is_safe_css_value(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty()
        && !trimmed
            .chars()
            .any(|ch| matches!(ch, '{' | '}' | ';' | '<' | '>' | '\r' | '\n'))
}

/// Returns whether `selector` is safe to emit in a CSS rule (rejects `{`, `}`, `<`, `>`).
pub fn is_safe_css_selector(selector: &str) -> bool {
    let trimmed = selector.trim();
    !trimmed.is_empty()
        && !trimmed
            .chars()
            .any(|ch| matches!(ch, '{' | '}' | '<' | '>' | '\r' | '\n'))
}

/// Returns whether `name` is a safe DOM attribute name (blocks `on*` event handlers).
pub fn is_safe_attr_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let valid_chars = name
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if !valid_chars {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    !lower.starts_with("on") && lower != "srcdoc"
}

/// Returns whether `token` is a safe single CSS class or tone identifier.
pub fn is_safe_class_token(token: &str) -> bool {
    !token.is_empty()
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Merges `add` and `remove` class lists onto an existing space-separated `class` attribute.
pub fn merge_class_list(existing: &str, add: &[String], remove: &[String]) -> String {
    let mut classes: Vec<&str> = existing
        .split_whitespace()
        .filter(|cls| !remove.iter().any(|drop| drop == cls))
        .collect();
    for candidate in add {
        let token = candidate.trim();
        if is_safe_class_token(token) && !classes.contains(&token) {
            classes.push(token);
        }
    }
    classes.join(" ")
}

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

/// Renders the sanitized CSS stylesheet for `doc` scoped to `current` surface.
pub fn render_lua_stylesheet(doc: &UiPatchDocument, current: UiSurface) -> String {
    let mut out = String::new();

    let safe_vars: Vec<(&str, &str)> = doc
        .css_vars
        .iter()
        .filter_map(|(name, value)| {
            let trimmed_val = value.trim();
            (is_safe_css_var_name(name) && is_safe_css_value(trimmed_val))
                .then_some((name.as_str(), trimmed_val))
        })
        .collect();
    if !safe_vars.is_empty() {
        out.push_str(":root {\n");
        for (name, value) in safe_vars {
            out.push_str("  ");
            out.push_str(name);
            out.push_str(": ");
            out.push_str(value);
            out.push_str(";\n");
        }
        out.push_str("}\n");
    }

    for rule in &doc.style_rules {
        if !surface_matches(rule.surface, current) {
            continue;
        }
        let selector = rule.selector.trim();
        if !is_safe_css_selector(selector) {
            continue;
        }
        let decls: Vec<(&str, &str)> = rule
            .declarations
            .iter()
            .filter_map(|(prop, val)| {
                let prop = prop.trim();
                let val = val.trim();
                (is_safe_css_prop_name(prop) && is_safe_css_value(val)).then_some((prop, val))
            })
            .collect();
        if decls.is_empty() {
            continue;
        }
        out.push_str(selector);
        out.push_str(" {\n");
        for (prop, val) in decls {
            out.push_str("  ");
            out.push_str(prop);
            out.push_str(": ");
            out.push_str(val);
            out.push_str(";\n");
        }
        out.push_str("}\n");
    }

    for selector in &doc.deleted_selectors {
        let selector = selector.trim();
        if !is_safe_css_selector(selector) {
            continue;
        }
        out.push_str(selector);
        out.push_str(" { display: none !important; }\n");
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_matching_respects_both_tv_and_phone() {
        assert!(surface_matches(UiSurface::Both, UiSurface::Tv));
        assert!(surface_matches(UiSurface::Both, UiSurface::Phone));
        assert!(surface_matches(UiSurface::Tv, UiSurface::Tv));
        assert!(!surface_matches(UiSurface::Tv, UiSurface::Phone));
        assert!(surface_matches(UiSurface::Phone, UiSurface::Phone));
        assert!(!surface_matches(UiSurface::Phone, UiSurface::Tv));
    }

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

    #[test]
    fn renders_stylesheet_with_surface_filtering_and_sanitization() {
        let mut doc = UiPatchDocument {
            revision: 3,
            ..UiPatchDocument::default()
        };
        doc.css_vars
            .insert("--accent".to_owned(), "#ffaa00".to_owned());
        doc.css_vars
            .insert("not-a-var".to_owned(), "#111".to_owned());
        doc.css_vars.insert(
            "--evil".to_owned(),
            "red; } body { display: none".to_owned(),
        );
        doc.css_vars.insert(
            "--tag".to_owned(),
            "</style><script>alert(1)</script>".to_owned(),
        );

        let mut tv_decls = BTreeMap::new();
        tv_decls.insert("color".to_owned(), "gold".to_owned());
        tv_decls.insert("bad;prop".to_owned(), "red".to_owned());
        doc.style_rules.push(UiStyleRule {
            id: "tv-only".to_owned(),
            surface: UiSurface::Tv,
            selector: ".tv-stage".to_owned(),
            declarations: tv_decls,
        });

        let mut phone_decls = BTreeMap::new();
        phone_decls.insert("padding".to_owned(), "12px".to_owned());
        doc.style_rules.push(UiStyleRule {
            id: "phone-only".to_owned(),
            surface: UiSurface::Phone,
            selector: "main".to_owned(),
            declarations: phone_decls,
        });

        let mut bad_sel_decls = BTreeMap::new();
        bad_sel_decls.insert("color".to_owned(), "red".to_owned());
        doc.style_rules.push(UiStyleRule {
            id: "bad-sel".to_owned(),
            surface: UiSurface::Both,
            selector: ".x { color: blue; }".to_owned(),
            declarations: bad_sel_decls,
        });

        doc.deleted_selectors.push(".old-chip".to_owned());
        doc.deleted_selectors
            .push(".bad</style><script>".to_owned());

        let tv_css = render_lua_stylesheet(&doc, UiSurface::Tv);
        assert!(tv_css.contains(":root {\n  --accent: #ffaa00;\n}\n"));
        assert!(!tv_css.contains("not-a-var"));
        assert!(!tv_css.contains("--evil"));
        assert!(!tv_css.contains("--tag"));
        assert!(tv_css.contains(".tv-stage {\n  color: gold;\n}\n"));
        assert!(!tv_css.contains("bad;prop"));
        assert!(!tv_css.contains("main {\n  padding: 12px;\n}\n"));
        assert!(!tv_css.contains(".x {"));
        assert!(tv_css.contains(".old-chip { display: none !important; }\n"));
        assert!(!tv_css.contains("<script>"));

        let phone_css = render_lua_stylesheet(&doc, UiSurface::Phone);
        assert!(phone_css.contains("main {\n  padding: 12px;\n}\n"));
        assert!(!phone_css.contains(".tv-stage"));
    }

    #[test]
    fn merges_classes_safely() {
        let merged = merge_class_list(
            "card is-old keep",
            &[
                "is-new".to_owned(),
                "keep".to_owned(),
                "bad class".to_owned(),
            ],
            &["is-old".to_owned()],
        );
        assert_eq!(merged, "card keep is-new");
    }
}
