//! What each live change to the scene means: the one place that turns a `SceneChange` into a new
//! overlay, or refuses it with the reason.
//!
//! A change is all or nothing: it is made on a copy, and a refusal leaves the overlay as it was.
//! The range checks are in `checks`, shared with the scenario files. Each kind of change has its
//! own small method here.

use crate::checks;
use crate::clues::{ClueBoard, ClueNote};
use crate::fixture::{Camera, RollView, UnavailableChoice};
use crate::fixture::{Caption, Choice, ChoiceGroup, Fixture, ImageRef, PartyMember};
use crate::limits::{
    MAXIMUM_CAPTION_CHARACTERS, MAXIMUM_CUES_KEPT, MAXIMUM_PARTY_MEMBERS, MAXIMUM_STORYBOARD_INSETS,
};
use crate::overlay::{ActiveBattle, Edit};
use crate::roll::ShownRoll;
use crate::scene::{
    Cue, ImageSlot, SceneChange, SceneError, SceneOverlay, StoryboardBoard, Target, Track,
};

mod ui;

impl SceneOverlay {
    /// The party as drawn: the overlay's, or the fixture's.
    pub(crate) fn party_now(&self, base: &Fixture) -> Vec<PartyMember> {
        let mut party = base.tv.party.clone();
        self.party.apply_to_value(&mut party);
        party
    }

    /// Makes one change. `base` is the fixture the overlay sits on, so a change to one member or
    /// one group starts from what is drawn now. A refused change leaves the overlay as it was.
    /// Moves made this way begin at the host's clock reading of 0; the host uses `apply_at`.
    pub fn apply(&mut self, change: SceneChange, base: &Fixture) -> Result<(), SceneError> {
        self.apply_at(change, base, 0)
    }

    /// `apply` for a host whose clock reads `now_ms` (milliseconds since it started): a slide or a
    /// camera move made now is stamped with it, so a later reader can say how long ago it began.
    pub fn apply_at(
        &mut self,
        change: SceneChange,
        base: &Fixture,
        now_ms: u64,
    ) -> Result<(), SceneError> {
        let mut next = self.clone();
        next.apply_unchecked(change, base, now_ms)?;
        *self = next;
        Ok(())
    }

    fn apply_unchecked(
        &mut self,
        change: SceneChange,
        base: &Fixture,
        now_ms: u64,
    ) -> Result<(), SceneError> {
        match change {
            SceneChange::Caption { speaker, text } => self.set_caption(speaker, text),
            SceneChange::ClearCaption {} => {
                self.caption = Edit::Clear;
                Ok(())
            }
            SceneChange::PartyAdd { member } => self.add_member(member, base),
            SceneChange::PartySet {
                name,
                hit_points,
                maximum_hit_points,
                conditions,
            } => self.set_member(name, hit_points, maximum_hit_points, conditions, base),
            SceneChange::PartyRemove { name } => self.remove_member(name, base),
            SceneChange::PartyClear {} => {
                self.party = Edit::Clear;
                Ok(())
            }
            SceneChange::Suggested { choices } => self.set_suggested(choices),
            SceneChange::Group { name, choices } => self.set_group(name, choices, base),
            SceneChange::Unavailable { choices } => self.set_unavailable(choices),
            SceneChange::ClearChoices {} => {
                self.suggested = Edit::Clear;
                self.groups = Edit::Clear;
                self.unavailable = Edit::Clear;
                Ok(())
            }
            SceneChange::Image {
                slot,
                media,
                caption,
                rotation_degrees,
                slide,
                layout,
                plate,
            } => {
                self.set_image(
                    slot,
                    ImageRef {
                        media,
                        caption,
                        rotation_degrees,
                        slide,
                        layout,
                        plate,
                    },
                    now_ms,
                )?;
                // A new plate is the scene moving on: the clue shown to the table goes with it.
                if slot == ImageSlot::TvBackdrop {
                    self.shown_clue = Edit::Clear;
                }
                Ok(())
            }
            SceneChange::ClearImage { slot } => {
                *self.image_slot_mut(slot) = Edit::Clear;
                Ok(())
            }
            SceneChange::Music {
                media,
                target,
                volume_percent,
                looping,
            } => self.start_music(media, target, volume_percent, looping),
            SceneChange::StopMusic {} => {
                self.music = Edit::Clear;
                Ok(())
            }
            SceneChange::Clues { notes } => self.set_clues(notes),
            SceneChange::ClearClues {} => {
                self.clues = Edit::Clear;
                Ok(())
            }
            SceneChange::Story { mark } => {
                mark.check()?;
                self.story = Edit::Set(mark);
                Ok(())
            }
            SceneChange::ClearStory {} => {
                self.story = Edit::Clear;
                Ok(())
            }
            SceneChange::Inventory { panel } => {
                panel.check()?;
                self.inventory = Edit::Set(panel);
                Ok(())
            }
            SceneChange::ClearInventory {} => {
                self.inventory = Edit::Clear;
                Ok(())
            }
            SceneChange::Roll { view, min_hold_ms } => self.show_roll(view, min_hold_ms, now_ms),
            SceneChange::ClearRoll {} => {
                self.roll = Edit::Clear;
                Ok(())
            }
            SceneChange::RollWait { mut wait } => {
                wait.check()?;
                wait.began_ms = now_ms;
                wait.elapsed_ms = 0;
                self.roll_wait = Edit::Set(wait);
                Ok(())
            }
            SceneChange::ClearRollWait {} => {
                self.roll_wait = Edit::Clear;
                Ok(())
            }
            SceneChange::ShowClue { clue } => {
                let on_board = self
                    .clues
                    .drawn(base.tv.clues.as_ref())
                    .is_some_and(|board| board.notes.iter().any(|note| note.id == clue));
                if !on_board {
                    return Err(SceneError::UnknownClue(clue));
                }
                self.shown_clue = Edit::Set(clue);
                Ok(())
            }
            SceneChange::ClearShownClue {} => {
                self.shown_clue = Edit::Clear;
                Ok(())
            }
            SceneChange::TitleCard { card } => {
                self.title_card = Edit::Set(card);
                Ok(())
            }
            SceneChange::ClearTitleCard {} => {
                self.title_card = Edit::Clear;
                Ok(())
            }
            SceneChange::ActiveBattle { battle } => {
                validate_active_battle(&battle)?;
                self.active_battle = Edit::Set(battle);
                Ok(())
            }
            SceneChange::ClearActiveBattle {} => {
                self.active_battle = Edit::Clear;
                Ok(())
            }
            SceneChange::Storyboard { board } => {
                validate_storyboard(&board)?;
                self.storyboard = Edit::Set(board);
                Ok(())
            }
            SceneChange::ClearStoryboard {} => {
                self.storyboard = Edit::Clear;
                Ok(())
            }
            SceneChange::Sound {
                media,
                target,
                volume_percent,
            } => self.add_cue(media, target, volume_percent),
            SceneChange::Camera {
                target,
                zoom_percent,
                duration_ms,
            } => self.move_camera(target, zoom_percent, duration_ms, now_ms),
            change @ (SceneChange::Narration { .. }
            | SceneChange::ClearNarration {}
            | SceneChange::SeatSet { .. }
            | SceneChange::SeatRemove { .. }
            | SceneChange::SeatsOpen { .. }
            | SceneChange::SeatsClear {}
            | SceneChange::Brand { .. }
            | SceneChange::PartyHidden { .. }) => self.apply_ui(change, base),
            SceneChange::Screen { edit } => self.apply_screen(edit, base),
            SceneChange::Home { edit } => self.apply_home(edit, base),
            SceneChange::Reset {} => {
                *self = self.cleared();
                Ok(())
            }
        }
    }

    fn set_caption(&mut self, speaker: Option<String>, text: String) -> Result<(), SceneError> {
        checks::text("the caption", &text, MAXIMUM_CAPTION_CHARACTERS)?;
        if let Some(speaker) = &speaker {
            checks::labelled("the speaker", speaker)?;
        }
        self.caption = Edit::Set(Caption { speaker, text });
        Ok(())
    }

    fn add_member(&mut self, member: PartyMember, base: &Fixture) -> Result<(), SceneError> {
        checks::member(&member)?;
        let mut party = self.party_now(base);
        if party.iter().any(|existing| existing.name == member.name) {
            return Err(SceneError::DuplicateMember(member.name));
        }
        if party.len() >= MAXIMUM_PARTY_MEMBERS {
            return Err(SceneError::TooManyMembers);
        }
        party.push(member);
        self.party = Edit::Set(party);
        Ok(())
    }

    fn set_member(
        &mut self,
        name: String,
        hit_points: Option<u32>,
        maximum_hit_points: Option<u32>,
        conditions: Option<Vec<String>>,
        base: &Fixture,
    ) -> Result<(), SceneError> {
        let mut party = self.party_now(base);
        let member = party
            .iter_mut()
            .find(|member| member.name == name)
            .ok_or(SceneError::UnknownMember(name))?;
        if hit_points.is_some() {
            member.hit_points = hit_points;
        }
        if maximum_hit_points.is_some() {
            member.maximum_hit_points = maximum_hit_points;
        }
        if let Some(conditions) = conditions {
            member.conditions = conditions;
        }
        checks::member(member)?;
        self.party = Edit::Set(party);
        Ok(())
    }

    fn remove_member(&mut self, name: String, base: &Fixture) -> Result<(), SceneError> {
        let mut party = self.party_now(base);
        let before = party.len();
        party.retain(|member| member.name != name);
        if party.len() == before {
            return Err(SceneError::UnknownMember(name));
        }
        self.party = Edit::Set(party);
        Ok(())
    }

    fn set_suggested(&mut self, choices: Vec<Choice>) -> Result<(), SceneError> {
        checks::count(choices.len())?;
        choices.iter().try_for_each(checks::choice)?;
        self.suggested = Edit::Set(choices);
        Ok(())
    }

    fn set_group(
        &mut self,
        name: String,
        choices: Vec<Choice>,
        base: &Fixture,
    ) -> Result<(), SceneError> {
        checks::labelled("a group name", &name)?;
        checks::count(choices.len())?;
        choices.iter().try_for_each(checks::choice)?;
        let mut groups = base.phone.groups.clone();
        self.groups.apply_to_value(&mut groups);
        groups.retain(|group| group.name != name);
        if !choices.is_empty() {
            groups.push(ChoiceGroup { name, choices });
        }
        self.groups = Edit::Set(groups);
        Ok(())
    }

    fn set_unavailable(&mut self, choices: Vec<UnavailableChoice>) -> Result<(), SceneError> {
        checks::count(choices.len())?;
        for choice in &choices {
            checks::labelled("a choice label", &choice.label)?;
            checks::labelled("a reason", &choice.reason)?;
        }
        self.unavailable = Edit::Set(choices);
        Ok(())
    }

    /// Checks `image` for `slot` and shows it there; a slide starts now (`now_ms`).
    fn set_image(
        &mut self,
        slot: ImageSlot,
        image: ImageRef,
        now_ms: u64,
    ) -> Result<(), SceneError> {
        checks::labelled("a media name", &image.media)?;
        checks::rotation(image.rotation_degrees)?;
        if let Some(caption) = &image.caption {
            checks::labelled("a picture caption", caption)?;
        }
        let slide = match image.slide {
            None => None,
            Some(mut slide) => {
                if slot != ImageSlot::TvCard {
                    return Err(SceneError::SlideNeedsTheCard);
                }
                checks::slide(&slide)?;
                self.slide_count += 1;
                slide.serial = self.slide_count;
                slide.began_ms = now_ms;
                slide.elapsed_ms = 0;
                Some(slide)
            }
        };
        *self.image_slot_mut(slot) = Edit::Set(ImageRef { slide, ..image });
        Ok(())
    }

    fn start_music(
        &mut self,
        media: String,
        target: Target,
        volume_percent: u8,
        looping: bool,
    ) -> Result<(), SceneError> {
        checks::labelled("a media name", &media)?;
        checks::volume(volume_percent)?;
        self.music = Edit::Set(Track {
            media,
            target,
            volume_percent,
            looping,
        });
        Ok(())
    }

    fn set_clues(&mut self, notes: Vec<ClueNote>) -> Result<(), SceneError> {
        let board = ClueBoard { notes };
        board.check()?;
        self.clues = Edit::Set(board);
        Ok(())
    }

    /// Checks `view` and shows it as a card that begins now (`now_ms`).
    fn show_roll(
        &mut self,
        view: RollView,
        min_hold_ms: u64,
        now_ms: u64,
    ) -> Result<(), SceneError> {
        view.check()?;
        self.roll_count += 1;
        self.roll = Edit::Set(ShownRoll {
            view,
            min_hold_ms,
            serial: self.roll_count,
            began_ms: now_ms,
            elapsed_ms: 0,
        });
        Ok(())
    }

    fn add_cue(
        &mut self,
        media: String,
        target: Target,
        volume_percent: u8,
    ) -> Result<(), SceneError> {
        checks::labelled("a media name", &media)?;
        checks::volume(volume_percent)?;
        self.cue_count += 1;
        self.cues.push(Cue {
            id: self.cue_count,
            target,
            media,
            volume_percent,
        });
        if self.cues.len() > MAXIMUM_CUES_KEPT {
            self.cues.remove(0);
        }
        Ok(())
    }

    fn move_camera(
        &mut self,
        target: Option<String>,
        zoom_percent: u16,
        duration_ms: u64,
        now_ms: u64,
    ) -> Result<(), SceneError> {
        checks::camera(target.as_deref(), zoom_percent, duration_ms)?;
        self.camera_count += 1;
        self.camera = Edit::Set(Camera {
            target,
            zoom_percent,
            duration_ms,
            serial: self.camera_count,
            began_ms: now_ms,
            elapsed_ms: 0,
        });
        Ok(())
    }

    fn image_slot_mut(&mut self, slot: ImageSlot) -> &mut Edit<ImageRef> {
        match slot {
            ImageSlot::TvBackdrop => &mut self.backdrop,
            ImageSlot::TvCard => &mut self.card,
            ImageSlot::PhoneImage => &mut self.phone_image,
        }
    }
}

const MAX_BATTLE_IDENTIFIER_LEN: usize = 64;

fn is_safe_battle_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_BATTLE_IDENTIFIER_LEN
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn parse_valid_port(port_text: &str) -> bool {
    !port_text.is_empty()
        && port_text.bytes().all(|b| b.is_ascii_digit())
        && port_text.parse::<u16>().is_ok_and(|port| port > 0)
}

/// Returns true only when `raw` is empty (same-origin proxied battle routes) or a strict
/// loopback `http://`/`https://` origin (`127.0.0.1`, `localhost`, or `[::1]` with optional port
/// and at most one trailing `/`, and zero userinfo, path, query, fragment, backslash, whitespace,
/// or control characters).
fn is_safe_battle_origin(raw: &str) -> bool {
    if raw.is_empty() {
        return true;
    }
    if raw
        .chars()
        .any(|ch| ch.is_whitespace() || ch.is_control() || matches!(ch, '@' | '?' | '#' | '\\'))
    {
        return false;
    }
    let trimmed = raw.strip_suffix('/').unwrap_or(raw);
    let Some((scheme, authority)) = trimmed.split_once("://") else {
        return false;
    };
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return false;
    }
    if authority.is_empty() || authority.contains('/') {
        return false;
    }
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((addr, after)) = rest.split_once(']') else {
            return false;
        };
        if addr != "::1" {
            return false;
        }
        return match after {
            "" => true,
            _ => after.strip_prefix(':').is_some_and(parse_valid_port),
        };
    }
    let (host, port_opt) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if !(host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1") {
        return false;
    }
    port_opt.is_none_or(parse_valid_port)
}

/// Validates an [`ActiveBattle`] payload before storing it in [`SceneOverlay`] or mounting a
/// battle iframe on TV or phones.
pub(crate) fn validate_active_battle(battle: &ActiveBattle) -> Result<(), SceneError> {
    if battle.level.is_empty() {
        return Err(SceneError::Empty("the battle level"));
    }
    if battle.level.len() > MAX_BATTLE_IDENTIFIER_LEN {
        return Err(SceneError::TooLong {
            what: "the battle level",
            limit: MAX_BATTLE_IDENTIFIER_LEN,
        });
    }
    if !is_safe_battle_identifier(&battle.level) {
        return Err(SceneError::InvalidRollId(battle.level.clone()));
    }
    if let Some(actor) = battle.actor_id.as_deref()
        && !actor.is_empty()
    {
        if actor.len() > MAX_BATTLE_IDENTIFIER_LEN {
            return Err(SceneError::TooLong {
                what: "the battle actor",
                limit: MAX_BATTLE_IDENTIFIER_LEN,
            });
        }
        if !is_safe_battle_identifier(actor) {
            return Err(SceneError::InvalidRollId(actor.to_owned()));
        }
    }
    if let Some(replay) = battle.replay_id.as_deref()
        && !replay.is_empty()
    {
        const MAX_REPLAY_IDENTIFIER_LEN: usize = 96;
        if replay.len() > MAX_REPLAY_IDENTIFIER_LEN {
            return Err(SceneError::TooLong {
                what: "the battle replay",
                limit: MAX_REPLAY_IDENTIFIER_LEN,
            });
        }
        if !replay
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(SceneError::InvalidRollId(replay.to_owned()));
        }
    }
    if let Some(preset) = battle.preset.as_deref()
        && !preset.is_empty()
    {
        if preset.len() > MAX_BATTLE_IDENTIFIER_LEN {
            return Err(SceneError::TooLong {
                what: "the battle preset",
                limit: MAX_BATTLE_IDENTIFIER_LEN,
            });
        }
        if !is_safe_battle_identifier(preset) {
            return Err(SceneError::InvalidRollId(preset.to_owned()));
        }
    }
    if !is_safe_battle_origin(&battle.battle_url) {
        return Err(SceneError::InvalidRollId(battle.battle_url.clone()));
    }
    Ok(())
}

/// Builds a validated iframe `src` for the shared TV battle overlay, returning `None` if any
/// [`ActiveBattle`] field fails validation.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn safe_battle_tv_iframe_src(battle: &ActiveBattle) -> Option<String> {
    validate_active_battle(battle).ok()?;
    let base = battle.battle_url.trim_end_matches('/');
    let mut query = format!("level={}", battle.level);
    if let Some(replay) = battle.replay_id.as_deref()
        && !replay.is_empty()
    {
        query.push_str("&replay=");
        query.push_str(replay);
    }
    if battle.dev_tools {
        query.push_str("&dev=1");
    }
    query.push_str("&embedded=1");
    if base.is_empty() {
        Some(crate::path::scoped_path(&format!("/battle?{query}")))
    } else {
        Some(format!("{base}/?{query}"))
    }
}

/// Builds a validated iframe `src` for a player phone battle handset overlay, returning `None` if
/// any [`ActiveBattle`] field fails validation.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn safe_battle_phone_iframe_src(battle: &ActiveBattle) -> Option<String> {
    validate_active_battle(battle).ok()?;
    let base = battle.battle_url.trim_end_matches('/');
    let path = match battle.actor_id.as_deref() {
        Some(actor) if !actor.is_empty() => {
            format!("/hand?level={}&hero={actor}&embedded=1", battle.level)
        }
        _ => format!("/hand?level={}&embedded=1", battle.level),
    };
    if base.is_empty() {
        Some(crate::path::scoped_path(&path))
    } else {
        Some(format!("{base}{path}"))
    }
}

/// Validates a [`StoryboardBoard`] payload before storing it in [`SceneOverlay`].
fn validate_storyboard(board: &StoryboardBoard) -> Result<(), SceneError> {
    if board.insets.len() > MAXIMUM_STORYBOARD_INSETS {
        return Err(SceneError::TooMany {
            what: "storyboard insets",
            limit: MAXIMUM_STORYBOARD_INSETS,
        });
    }
    for inset in &board.insets {
        checks::labelled("a storyboard inset media name", &inset.media)?;
        if let Some(caption) = &inset.caption {
            checks::text("a storyboard caption", caption, MAXIMUM_CAPTION_CHARACTERS)?;
        }
        if let Some(speaker) = &inset.speaker {
            checks::labelled("a storyboard speaker", speaker)?;
        }
        if let Some(shot) = &inset.shot {
            checks::labelled("a storyboard shot", shot)?;
        }
    }
    Ok(())
}

/// Validates a phone scene backdrop file name before storing it in `data-scene` or formatting a
/// CSS `url(...)` inline style.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn safe_phone_scene_media(name: &str) -> Option<&str> {
    if crate::media::media_kind(name) != Some(crate::media::MediaKind::Image) {
        return None;
    }
    if name
        .chars()
        .any(|ch| matches!(ch, '"' | '\'' | '(' | ')' | '\\' | ';') || ch.is_control())
    {
        return None;
    }
    Some(name)
}

/// Formats `--ph-scene-was:url("...")` only for validated image media names.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn safe_phone_scene_was_style(name: &str) -> Option<String> {
    let safe = safe_phone_scene_media(name)?;
    let url = crate::path::media_file(safe);
    if url
        .chars()
        .any(|ch| matches!(ch, '"' | '\'' | '(' | ')' | '\\' | ';') || ch.is_control())
    {
        return None;
    }
    Some(format!("--ph-scene-was:url(\"{url}\")"))
}

#[cfg(test)]
mod active_battle_and_scene_security_tests {
    use super::*;

    fn battle(level: &str, battle_url: &str, actor_id: Option<&str>) -> ActiveBattle {
        ActiveBattle {
            level: level.to_owned(),
            title: "Test Battle".to_owned(),
            battle_url: battle_url.to_owned(),
            actor_id: actor_id.map(ToOwned::to_owned),
            encounter_id: None,
            ..ActiveBattle::default()
        }
    }

    #[test]
    fn active_battle_accepts_same_origin_and_loopback_and_rejects_xss_foreign_or_query_injection() {
        let base = Fixture::parse(
            r#"{"name":"B","tv":{"place":"P","status":{"kind":"ok"},"elements":[]},
                "phone":{"hero":"H","status":{"kind":"ok"}}}"#,
        )
        .expect("parses test fixture");

        // Valid same-origin and loopback origins pass apply and iframe URL builders.
        for valid in [
            battle("bell_before_dusk_gate", "", Some("hero-1")),
            battle("church", "http://127.0.0.1:7892", None),
            battle("church", "http://localhost:7892/", Some("hero_2")),
            battle("church", "https://[::1]:8443", Some("")),
        ] {
            let mut overlay = SceneOverlay::default();
            overlay
                .apply(
                    SceneChange::ActiveBattle {
                        battle: valid.clone(),
                    },
                    &base,
                )
                .expect("valid active battle accepted");
            assert!(safe_battle_tv_iframe_src(&valid).is_some());
            assert!(safe_battle_phone_iframe_src(&valid).is_some());
        }

        // Hostile URLs (javascript:, data:, foreign origin, userinfo, path, query, fragment,
        // backslash, whitespace) are rejected in SceneOverlay::apply and both iframe builders.
        for bad_url in [
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:msgbox(1)",
            "https://evil.example",
            "http://evil.example:7892",
            "http://127.0.0.1:7892@evil.example",
            "http://127.0.0.1:7892/extra",
            "http://127.0.0.1:7892?x=1",
            "http://127.0.0.1:7892#frag",
            "http://127.0.0.1:7892\\evil",
            "http://127.0.0.1:0",
            "//evil.example",
        ] {
            let hostile = battle("church", bad_url, Some("hero-1"));
            let mut overlay = SceneOverlay::default();
            assert!(
                overlay
                    .apply(
                        SceneChange::ActiveBattle {
                            battle: hostile.clone(),
                        },
                        &base,
                    )
                    .is_err(),
                "bad battle_url must fail SceneOverlay::apply: {bad_url:?}"
            );
            assert_eq!(safe_battle_tv_iframe_src(&hostile), None);
            assert_eq!(safe_battle_phone_iframe_src(&hostile), None);
        }

        // Query-injection / delimiter / oversized `level` and `actor_id` are rejected.
        let too_long = "a".repeat(MAX_BATTLE_IDENTIFIER_LEN + 1);
        for bad_level in ["", "church&hero=victim", "../etc", "a/b", "a b", &too_long] {
            let hostile = battle(bad_level, "", Some("hero-1"));
            let mut overlay = SceneOverlay::default();
            assert!(
                overlay
                    .apply(
                        SceneChange::ActiveBattle {
                            battle: hostile.clone(),
                        },
                        &base,
                    )
                    .is_err(),
                "bad level must fail: {bad_level:?}"
            );
            assert_eq!(safe_battle_tv_iframe_src(&hostile), None);
            assert_eq!(safe_battle_phone_iframe_src(&hostile), None);
        }

        for bad_actor in [
            "hero&embedded=0",
            "hero#frag",
            "hero/x",
            "bad actor",
            &too_long,
        ] {
            let hostile = battle("church", "", Some(bad_actor));
            let mut overlay = SceneOverlay::default();
            assert!(
                overlay
                    .apply(
                        SceneChange::ActiveBattle {
                            battle: hostile.clone(),
                        },
                        &base,
                    )
                    .is_err(),
                "bad actor_id must fail: {bad_actor:?}"
            );
            assert_eq!(safe_battle_tv_iframe_src(&hostile), None);
            assert_eq!(safe_battle_phone_iframe_src(&hostile), None);
        }
    }

    #[test]
    fn phone_scene_crossfade_rejects_hostile_media_names_and_allows_plain_images() {
        assert_eq!(safe_phone_scene_media("harbour.webp"), Some("harbour.webp"));
        assert_eq!(
            safe_phone_scene_was_style("harbour.webp"),
            Some("--ph-scene-was:url(\"/playground/media/harbour.webp\")".to_owned())
        );

        for hostile in [
            "a.webp\");background:url(https://evil.example/x.png",
            "a.webp;color:red",
            "a.webp)foo",
            "a.webp\nbackground:red",
            "a.webp\\b.png",
            "../secret.png",
            "track.mp3",
            "vector.svg",
            "",
        ] {
            assert_eq!(
                safe_phone_scene_media(hostile),
                None,
                "hostile media must not be stored in data-scene: {hostile:?}"
            );
            assert_eq!(
                safe_phone_scene_was_style(hostile),
                None,
                "hostile media must not be formatted into inline style: {hostile:?}"
            );
        }
    }

    #[test]
    fn battle_iframe_srcs_prefix_active_session_id_and_keep_loopback_unchanged() {
        let sid = "41e7f720afe55301cbeb78c9b979b019";
        crate::path::set_session_id(Some(sid));
        let same_origin_with_actor = battle("34eb266d", "", Some("hero-1"));
        let same_origin_without_actor = battle("34eb266d", "", None);
        let loopback = battle("34eb266d", "http://127.0.0.1:7892", Some("hero-1"));

        let tv_scoped = safe_battle_tv_iframe_src(&same_origin_with_actor);
        let phone_scoped = safe_battle_phone_iframe_src(&same_origin_with_actor);
        let phone_no_actor = safe_battle_phone_iframe_src(&same_origin_without_actor);
        let tv_loopback = safe_battle_tv_iframe_src(&loopback);
        let phone_loopback = safe_battle_phone_iframe_src(&loopback);

        crate::path::set_session_id(None);

        assert_eq!(
            tv_scoped.as_deref(),
            Some("/s/41e7f720afe55301cbeb78c9b979b019/battle?level=34eb266d&embedded=1")
        );
        assert_eq!(
            phone_scoped.as_deref(),
            Some("/s/41e7f720afe55301cbeb78c9b979b019/hand?level=34eb266d&hero=hero-1&embedded=1")
        );
        assert_eq!(
            phone_no_actor.as_deref(),
            Some("/s/41e7f720afe55301cbeb78c9b979b019/hand?level=34eb266d&embedded=1")
        );
        assert_eq!(
            tv_loopback.as_deref(),
            Some("http://127.0.0.1:7892/?level=34eb266d&embedded=1")
        );
        assert_eq!(
            phone_loopback.as_deref(),
            Some("http://127.0.0.1:7892/hand?level=34eb266d&hero=hero-1&embedded=1")
        );
    }
}
