//! Typed UI CRUD contracts exchanged between the Rust roleplay host, sandboxed Lua 5.4 UI
//! scripts (`rp_ui`), and browser/TV clients.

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

/// Context passed into `director.compose_ui(context)` so Lua can tailor UI per surface and scene.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UiContextInput {
    pub surface: UiSurface,
    pub screen: String,
    pub location_id: Option<String>,
    pub pov_id: Option<String>,
    pub active_speaker: Option<String>,
    pub hero_name: Option<String>,
    pub turn_index: u64,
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

/// Complete UI patch document produced by `RoleplayLuaEngine::compose_ui`.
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
