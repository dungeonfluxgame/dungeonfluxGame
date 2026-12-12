//! Deterministic hard prompt budget composer for scene-plate generation (`ALPHA-134`).
//!
//! Replaces tail-only prompt truncation with a 6-section guaranteed-floor budget whose floors sum
//! to [`MAXIMUM_SCENE_PROMPT_CHARS`] (`3,400`) and whose unused slack flows deterministically by
//! priority (Active Cast Manifest, then Room Geometry, then Action/Staging, then State Changes).
//! Every truncation respects UTF-8 and word boundaries so no section or character line is ever
//! silently dropped or sliced mid-word.

/// Hard ceiling on composed scene-plate prompts in Unicode scalar values (`chars`), leaving room
/// for backend reference and purpose directions under the 4,000-char provider limit.
pub const MAXIMUM_SCENE_PROMPT_CHARS: usize = 3_400;

/// Guaranteed floor for Camera & Style Core (never truncated when within floor).
pub const CAMERA_STYLE_FLOOR_CHARS: usize = 340;

/// Guaranteed floor and dynamic slack ceiling for Action, Staging & Focal Eye-Line.
pub const ACTION_STAGING_FLOOR_CHARS: usize = 560;
pub const ACTION_STAGING_CEILING_CHARS: usize = 640;

/// Guaranteed floor and dynamic slack ceiling for the unified Active Cast Manifest.
pub const CAST_MANIFEST_FLOOR_CHARS: usize = 1_200;
pub const CAST_MANIFEST_CEILING_CHARS: usize = 1_500;

/// Guaranteed floor and dynamic slack ceiling for Room Geometry (`RoomBlueprint`).
pub const ROOM_GEOMETRY_FLOOR_CHARS: usize = 660;
pub const ROOM_GEOMETRY_CEILING_CHARS: usize = 900;

/// Guaranteed floor and dynamic slack ceiling for Persistent State Changes.
pub const STATE_CHANGES_FLOOR_CHARS: usize = 260;
pub const STATE_CHANGES_CEILING_CHARS: usize = 300;

/// Guaranteed floor for House Closing & Guardrails (never truncated when within floor).
pub const HOUSE_CLOSING_FLOOR_CHARS: usize = 380;

/// Separator inserted between non-empty sections in the composed prompt.
const SECTION_SEPARATOR: &str = "\n";

/// Section-level floors and dynamic slack ceilings governing [`compose_scene_prompt`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptBudgetConfig {
    pub maximum_chars: usize,
    pub camera_style_floor_chars: usize,
    pub action_staging_floor_chars: usize,
    pub action_staging_ceiling_chars: usize,
    pub cast_manifest_floor_chars: usize,
    pub cast_manifest_ceiling_chars: usize,
    pub room_geometry_floor_chars: usize,
    pub room_geometry_ceiling_chars: usize,
    pub state_changes_floor_chars: usize,
    pub state_changes_ceiling_chars: usize,
    pub house_closing_floor_chars: usize,
}

impl Default for PromptBudgetConfig {
    fn default() -> Self {
        Self {
            maximum_chars: MAXIMUM_SCENE_PROMPT_CHARS,
            camera_style_floor_chars: CAMERA_STYLE_FLOOR_CHARS,
            action_staging_floor_chars: ACTION_STAGING_FLOOR_CHARS,
            action_staging_ceiling_chars: ACTION_STAGING_CEILING_CHARS,
            cast_manifest_floor_chars: CAST_MANIFEST_FLOOR_CHARS,
            cast_manifest_ceiling_chars: CAST_MANIFEST_CEILING_CHARS,
            room_geometry_floor_chars: ROOM_GEOMETRY_FLOOR_CHARS,
            room_geometry_ceiling_chars: ROOM_GEOMETRY_CEILING_CHARS,
            state_changes_floor_chars: STATE_CHANGES_FLOOR_CHARS,
            state_changes_ceiling_chars: STATE_CHANGES_CEILING_CHARS,
            house_closing_floor_chars: HOUSE_CLOSING_FLOOR_CHARS,
        }
    }
}

/// The six logical sections of a scene-plate prompt prior to budget allocation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScenePromptSections {
    pub camera_style: String,
    pub action_staging: String,
    pub cast_manifest: String,
    pub room_geometry: String,
    pub state_changes: String,
    pub house_closing: String,
}

/// Allocated character budgets per section after deterministic slack redistribution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SectionAllocations {
    pub camera_style_chars: usize,
    pub action_staging_chars: usize,
    pub cast_manifest_chars: usize,
    pub room_geometry_chars: usize,
    pub state_changes_chars: usize,
    pub house_closing_chars: usize,
}

/// Budgeted scene prompt text and its per-section allocation summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetedScenePrompt {
    pub text: String,
    pub total_chars: usize,
    pub allocations: SectionAllocations,
}

/// Computes the guaranteed per-character line budget inside the Active Cast Manifest so zero
/// cast members are ever dropped even at maximum party size (`6 heroes + 4 NPCs = 10`).
#[must_use]
pub fn per_character_budget_chars(
    cast_budget_chars: usize,
    header_chars: usize,
    cast_count: usize,
) -> usize {
    if cast_count == 0 {
        return 0;
    }
    let available = cast_budget_chars.saturating_sub(header_chars);
    available / cast_count
}

/// Truncates `text` to at most `max_chars` Unicode scalar values without slicing mid-word.
///
/// Trims trailing whitespace and dangling punctuation (`,`, `;`, `:`, `-`) when cutting a longer
/// string so truncated clauses stay clean for image prompts.
#[must_use]
pub fn truncate_at_word_boundary(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if max_chars == 0 || trimmed.is_empty() {
        return String::new();
    }
    let total_chars = trimmed.chars().count();
    if total_chars <= max_chars {
        return trimmed.to_owned();
    }

    let cutoff_byte = trimmed
        .char_indices()
        .nth(max_chars)
        .map_or(trimmed.len(), |(byte_index, _)| byte_index);
    let prefix = &trimmed[..cutoff_byte];

    let boundary = prefix
        .rfind(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';' | ':'))
        .filter(|&index| index > 0);
    let slice = match boundary {
        Some(index) => &prefix[..index],
        None => prefix,
    };
    slice
        .trim_end_matches(|ch: char| ch.is_whitespace() || matches!(ch, ',' | ';' | ':' | '-'))
        .to_owned()
}

/// Allocates guaranteed floors and water-fills unused slack across the six scene-plate sections
/// deterministically, guaranteeing `result.total_chars <= config.maximum_chars`.
#[must_use]
pub fn compose_scene_prompt(
    sections: &ScenePromptSections,
    config: &PromptBudgetConfig,
) -> BudgetedScenePrompt {
    let raw = [
        sections.camera_style.trim(),
        sections.action_staging.trim(),
        sections.cast_manifest.trim(),
        sections.room_geometry.trim(),
        sections.state_changes.trim(),
        sections.house_closing.trim(),
    ];
    let lengths = raw.map(|part| part.chars().count());
    let non_empty_count = lengths.iter().filter(|&&len| len > 0).count();
    let separator_chars = non_empty_count.saturating_sub(1) * SECTION_SEPARATOR.chars().count();
    let content_budget = config.maximum_chars.saturating_sub(separator_chars);

    let mut floors = [
        config.camera_style_floor_chars,
        config.action_staging_floor_chars,
        config.cast_manifest_floor_chars,
        config.room_geometry_floor_chars,
        config.state_changes_floor_chars,
        config.house_closing_floor_chars,
    ];
    let ceilings = [
        config.camera_style_floor_chars,
        config
            .action_staging_ceiling_chars
            .max(config.action_staging_floor_chars),
        config
            .cast_manifest_ceiling_chars
            .max(config.cast_manifest_floor_chars),
        config
            .room_geometry_ceiling_chars
            .max(config.room_geometry_floor_chars),
        config
            .state_changes_ceiling_chars
            .max(config.state_changes_floor_chars),
        config.house_closing_floor_chars,
    ];

    // Reserve exact separator characters from the largest flexible floors before baseline
    // allocation so the sum of floors can never push joined output past `maximum_chars`.
    let floor_sum: usize = floors.iter().sum();
    if floor_sum > content_budget {
        let mut excess = floor_sum - content_budget;
        for index in [2usize, 3, 1, 4, 0, 5] {
            if excess == 0 {
                break;
            }
            let trim = floors[index].min(excess);
            floors[index] -= trim;
            excess -= trim;
        }
    }

    let mut granted = [0usize; 6];
    let mut used = 0usize;
    for index in 0..6 {
        granted[index] = lengths[index].min(floors[index]);
        used += granted[index];
    }

    // Water-fill remaining slack in fixed priority order:
    // 1. Active Cast Manifest, 2. Room Geometry, 3. Action/Staging, 4. Persistent State Changes.
    let mut slack = content_budget.saturating_sub(used);
    for index in [2usize, 3, 1, 4] {
        if slack == 0 {
            break;
        }
        let target = lengths[index].min(ceilings[index]);
        let need = target.saturating_sub(granted[index]);
        let extra = need.min(slack);
        granted[index] += extra;
        slack -= extra;
    }

    let mut rendered_parts = Vec::with_capacity(non_empty_count);
    let mut actual_chars = [0usize; 6];
    for index in 0..6 {
        if lengths[index] == 0 || granted[index] == 0 {
            continue;
        }
        let fitted = truncate_at_word_boundary(raw[index], granted[index]);
        if !fitted.is_empty() {
            actual_chars[index] = fitted.chars().count();
            rendered_parts.push(fitted);
        }
    }

    let text = rendered_parts.join(SECTION_SEPARATOR);
    let total_chars = text.chars().count();

    BudgetedScenePrompt {
        text,
        total_chars,
        allocations: SectionAllocations {
            camera_style_chars: actual_chars[0],
            action_staging_chars: actual_chars[1],
            cast_manifest_chars: actual_chars[2],
            room_geometry_chars: actual_chars[3],
            state_changes_chars: actual_chars[4],
            house_closing_chars: actual_chars[5],
        },
    }
}
