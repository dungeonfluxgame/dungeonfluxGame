use serde_json::json;

use df_content::persona::backfill::NarrativeGuidance;
use df_narrative::{PlotSteeringState, StoryGenre};

use super::eval::{advance_world_experience, evaluate_world_experience, prompt_cue_json};
use super::types::{
    PACING_LOWER_INTENSITY_AT, PACING_REST_AFTER_SECS, StoryEnvDelta, StoryWorldEvent,
    WorldExperienceState,
};
use crate::persona::story::{Story, StoryBeat, StoryCharacter, StoryScene};
use crate::persona::story_clues::Findings;
use crate::persona::story_present::Company;

fn sample_story() -> Story {
    let guidance = NarrativeGuidance::default();
    Story {
        genre: StoryGenre::Mystery,
        title: "Lanterns of the Grey Quay".to_owned(),
        hook: "A harbour bell rings twice at dusk with no hand on the rope.".to_owned(),
        truth: "The customs clerk hid the smuggled ledger under the lighthouse pier.".to_owned(),
        culprit: "customs_clerk".to_owned(),
        motive: "To cover his debt before the magistrate arrives.".to_owned(),
        closing_questions: vec!["Who rang the harbour bell?".to_owned()],
        scenes: vec![
            StoryScene {
                id: "harbour_quay".to_owned(),
                place: "The fog-bound harbour quay.".to_owned(),
                dressing: vec!["wet cobblestones".to_owned()],
                danger: "A rising squall threatens the moorings.".to_owned(),
                music: "Low strings and distant harbour bells.".to_owned(),
            },
            StoryScene {
                id: "lighthouse_pier".to_owned(),
                place: "The stone pier beneath the old lighthouse.".to_owned(),
                dressing: vec!["salt-crusted pilings".to_owned()],
                danger: "The tide surges over the lower steps.".to_owned(),
                music: "Steady drums and wind.".to_owned(),
            },
        ],
        characters: vec![
            StoryCharacter {
                id: "hero_aria".to_owned(),
                name: "Aria".to_owned(),
                new: false,
                part: "player".to_owned(),
                role: "wandering bard".to_owned(),
                look: "A keen-eyed traveller in a green cloak.".to_owned(),
                guidance: guidance.clone(),
                backstory: Default::default(),
                secrets: Vec::new(),
            },
            StoryCharacter {
                id: "hero_bram".to_owned(),
                name: "Bram".to_owned(),
                new: false,
                part: "player".to_owned(),
                role: "veteran ranger".to_owned(),
                look: "A broad-shouldered archer in oiled leather.".to_owned(),
                guidance: guidance.clone(),
                backstory: Default::default(),
                secrets: Vec::new(),
            },
            StoryCharacter {
                id: "customs_clerk".to_owned(),
                name: "Edric".to_owned(),
                new: false,
                part: "schemer".to_owned(),
                role: "harbour customs clerk".to_owned(),
                look: "A stooped clerk with ink-stained cuffs.".to_owned(),
                guidance,
                backstory: Default::default(),
                secrets: Vec::new(),
            },
        ],
        bonds: Vec::new(),
        evidence: Vec::new(),
        beats: vec![StoryBeat {
            id: "quay_arrival".to_owned(),
            scene: "harbour_quay".to_owned(),
            happens: "The party hears the harbour bell.".to_owned(),
            turns_on: "Spotting who slipped away toward the pier.".to_owned(),
            leads: String::new(),
            moves: Vec::new(),
            exhibits: Vec::new(),
        }],
        encounters: Vec::new(),
        surprises: Vec::new(),
        ways: Vec::new(),
        items: Vec::new(),
        narration: Vec::new(),
        struck: Vec::new(),
        served: Vec::new(),
        revealable: None,
        findings: Findings::default(),
        phase: None,
        company: Company::default(),
        steering: PlotSteeringState::default(),
        world_experience: WorldExperienceState::default(),
    }
}

#[test]
fn due_events_npc_schedule_advancement_and_environmental_delta_stage_as_time_advances() {
    let mut story = sample_story();
    story
        .world_experience
        .npc_locations
        .insert("customs_clerk".to_owned(), "harbour_quay".to_owned());
    story
        .world_experience
        .environments
        .insert("harbour_quay".to_owned(), "misty".to_owned());
    story.world_experience.schedule_event(StoryWorldEvent {
        id: "clerk_slips_to_pier".to_owned(),
        label: "The customs clerk slips away toward the lighthouse pier.".to_owned(),
        due_tick: 60,
        npc_id: Some("customs_clerk".to_owned()),
        from_place: Some("harbour_quay".to_owned()),
        to_place: Some("lighthouse_pier".to_owned()),
        fired: false,
    });
    story.world_experience.schedule_event(StoryWorldEvent {
        id: "midnight_bell".to_owned(),
        label: "The midnight watch bell tolls.".to_owned(),
        due_tick: 300,
        npc_id: None,
        from_place: None,
        to_place: None,
        fired: false,
    });
    story.world_experience.schedule_env_delta(StoryEnvDelta {
        place: "harbour_quay".to_owned(),
        condition: "squall_rising".to_owned(),
        due_tick: 60,
        applied: false,
    });

    // At tick 30 nothing is due yet.
    let early = advance_world_experience(&mut story, 30).expect("early advance succeeds");
    assert_eq!(early.logical_tick, 30);
    assert!(early.due_events.is_empty());
    assert!(early.npc_movements.is_empty());
    assert!(early.environmental_changes.is_empty());
    assert_eq!(
        story
            .world_experience
            .npc_locations
            .get("customs_clerk")
            .map(String::as_str),
        Some("harbour_quay")
    );

    // Advancing another 30 ticks reaches tick 60: event, NPC move, and env delta all fire.
    let at_60 = advance_world_experience(&mut story, 30).expect("tick 60 advance succeeds");
    assert_eq!(at_60.logical_tick, 60);
    assert_eq!(at_60.due_events.len(), 1);
    assert_eq!(at_60.due_events[0].id, "clerk_slips_to_pier");
    assert_eq!(at_60.npc_movements.len(), 1);
    assert_eq!(at_60.npc_movements[0].npc_id, "customs_clerk");
    assert_eq!(
        at_60.npc_movements[0].from_place.as_deref(),
        Some("harbour_quay")
    );
    assert_eq!(at_60.npc_movements[0].to_place, "lighthouse_pier");
    assert_eq!(at_60.environmental_changes.len(), 1);
    assert_eq!(at_60.environmental_changes[0].place, "harbour_quay");
    assert_eq!(at_60.environmental_changes[0].previous_condition, "misty");
    assert_eq!(at_60.environmental_changes[0].condition, "squall_rising");

    // Committed state reflects the NPC move and environmental transition, and future event
    // stays pending.
    assert_eq!(
        story
            .world_experience
            .npc_locations
            .get("customs_clerk")
            .map(String::as_str),
        Some("lighthouse_pier")
    );
    assert_eq!(
        story
            .world_experience
            .environments
            .get("harbour_quay")
            .map(String::as_str),
        Some("squall_rising")
    );
    assert!(story.world_experience.world_events[0].fired);
    assert!(!story.world_experience.world_events[1].fired);
    assert!(story.world_experience.pending_env_deltas[0].applied);
}

#[test]
fn spotlight_recommends_quieter_player_and_respects_decline_cooldown_and_pacing() {
    let mut story = sample_story();
    // Aria has spoken twice; Bram has not spoken yet.
    story.world_experience.record_seat_turn("hero_aria");
    story.world_experience.logical_ticks = 20;
    story.world_experience.record_seat_turn("hero_aria");

    let cue = evaluate_world_experience(&story, 10).expect("evaluate spotlight");
    assert_eq!(cue.spotlight.recommended_seat.as_deref(), Some("hero_bram"));
    assert_eq!(cue.spotlight.accepted_activity, Some(0));
    assert!(cue.spotlight.cooling_down.is_empty());
    assert_eq!(cue.pacing.suggestion, "continue");

    // Bram explicitly declines spotlight at tick 20 -> enters cooldown; Aria gets recommended.
    story
        .world_experience
        .record_spotlight_decline("hero_bram", 1);
    let during_cooldown = evaluate_world_experience(&story, 60).expect("evaluate cooldown");
    assert_eq!(
        during_cooldown.spotlight.recommended_seat.as_deref(),
        Some("hero_aria")
    );
    assert_eq!(during_cooldown.spotlight.accepted_activity, Some(2));
    assert_eq!(during_cooldown.spotlight.cooling_down, vec!["hero_bram"]);

    // After the 300s cooldown expires, Bram is eligible again.
    let after_cooldown = evaluate_world_experience(&story, 300).expect("after cooldown");
    assert_eq!(
        after_cooldown.spotlight.recommended_seat.as_deref(),
        Some("hero_bram")
    );
    assert!(after_cooldown.spotlight.cooling_down.is_empty());

    // High tension triggers macro pacing LowerIntensity.
    story.steering.bump_tension(PACING_LOWER_INTENSITY_AT as u8);
    let high_tension = evaluate_world_experience(&story, 0).expect("high tension pacing");
    assert_eq!(high_tension.pacing.suggestion, "lower_intensity");

    // Long active session triggers macro pacing Rest.
    story.world_experience.logical_ticks = PACING_REST_AFTER_SECS;
    let long_session = evaluate_world_experience(&story, 0).expect("rest pacing");
    assert_eq!(long_session.pacing.suggestion, "rest");
}

#[test]
fn prompt_cue_json_includes_live_world_and_experience_fields() {
    let mut story = sample_story();
    story.world_experience.record_seat_turn("hero_aria");
    story.world_experience.schedule_event(StoryWorldEvent {
        id: "harbour_fog_bell".to_owned(),
        label: "The harbour fog bell rings.".to_owned(),
        due_tick: 0,
        npc_id: None,
        from_place: None,
        to_place: None,
        fired: false,
    });

    let rendered = prompt_cue_json(&story);
    assert_eq!(rendered["logical_tick"], json!(0));
    assert_eq!(rendered["due_events"][0]["id"], json!("harbour_fog_bell"));
    assert_eq!(
        rendered["spotlight"]["recommended_seat"],
        json!("hero_bram")
    );
    assert_eq!(rendered["pacing"]["suggestion"], json!("continue"));
}
