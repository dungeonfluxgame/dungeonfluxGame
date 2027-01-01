//! Live session lifecycle transitions on [`NarrativeDirector`]: intro kickoff, opening scene
//! realization, checkpoint resume, spine bootstrap tracking, DM session teardown, and shared live
//! stage activation.

use std::collections::BTreeMap;
use std::sync::Arc;

use df_playground::fixture::PlateKind;
use df_playground::overlay::{Edit, Glyph, Progress, StoryMark};
use df_playground::scene::{ImageSlot, SceneChange};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use super::music_table::{
    NarrativeSignal, emit_tempo_signal, load_adventure_music_table,
    load_adventure_music_table_with_restore,
};
use super::opening::{
    STORY_STINGER_MEDIA, STORY_STINGER_VOLUME, atlas_from_story, bind_seated_personas,
    clean_phrase, forged_world_opening, free_roam_opening, queue_opening_voice_after_stinger,
    story_mode_opening,
};
use super::plotting::NARRATIVE_PLOT_MODEL;
use super::scene_plate::{
    BackgroundPlateOptions, BackgroundPlatePromptInput, CameraShot, PAINTING_SCENE_TITLE,
    PlateRenderSpec, RoomPlatePromptInput, background_plate_cache_key,
    build_composition_background_prompt_with_direction, build_opening_plate_prompt_with_clock,
    build_room_plate_prompt_with_context, collect_seated_hero_visuals, lighting_band_from_clock,
    resolve_cast_sheet_tags, resolve_lua_scene_plate_direction, scene_visual_strategy_from_env,
    spawn_scene_plate_render, spawn_scene_plate_render_for_strategy,
};
use super::story_spine::{
    SPINE_TURN_WAIT_CAP, StorySpineState, bootstrap_campaign_spine, bootstrap_retroactive_spine,
    clear_story_spine, load_story_spine, save_story_spine, set_world_updating_badge,
};
use super::turn_loop::{DmSessionSeed, spawn_dm_loop};
use super::{NarrativeDirector, engine_v2, scene_plate, story_spine, storybook_stage, turn_loop};
use crate::seat::adventure::AdventureMode;
use crate::seat::live_state::WitnessedBeat;
use crate::state::AppState;
use crate::world::atlas::WorldAtlas;

impl NarrativeDirector {
    /// Tracks a bounded background Campaign Spine bootstrap task so `stop_dm_session` aborts it
    /// cleanly and Turn 1 can wait up to [`SPINE_TURN_WAIT_CAP`] without blocking opening play.
    pub(crate) fn track_spine_bootstrap(
        &self,
        handle: JoinHandle<()>,
        ready_rx: watch::Receiver<bool>,
    ) {
        let mut guard = self.lock();
        if let Some(earlier) = guard.spine_bootstrap_task.replace(handle) {
            earlier.abort();
        }
        guard.spine_ready_rx = Some(ready_rx);
    }

    /// Waits at most once per session (up to [`SPINE_TURN_WAIT_CAP`]) for an in-flight opening
    /// Campaign Spine bootstrap to finish, proceeding fail-open on timeout so subsequent turns
    /// never pay a repeated 6-second stall (R5 P1-1).
    pub(crate) async fn wait_for_initial_spine(&self) {
        let maybe_rx = {
            let mut guard = self.lock();
            if guard.story_spine.spine.is_seeded() {
                guard.spine_ready_rx = None;
                None
            } else {
                guard.spine_ready_rx.take()
            }
        };
        let Some(mut rx) = maybe_rx else {
            return;
        };
        if *rx.borrow() {
            return;
        }
        let _ = tokio::time::timeout(SPINE_TURN_WAIT_CAP, rx.changed()).await;
    }

    /// Kicks off the story transition from the lobby: clears Home/Lobby/Loading overlays on `/tv`,
    /// paints the clean intro backdrop, plays the opening story stinger (`sting-reveal.mp3`) on
    /// `/tv`, shows and voices the Dungeon Master's opening intro immediately (via ElevenLabs TTS
    /// on `Target::Tv` when started) and signals [`crate::tempo::TempoDirector`]. The intro is the
    /// stored story's hook for a story adventure and the built-in market-road intro for free roam;
    /// the story was written in the lobby (`seat::adventure`), so nothing is plotted here.
    pub async fn kickoff_story_and_intro(&self, app: &Arc<AppState>, story_adventure: bool) {
        let stored_hook = if story_adventure {
            self.load_story(app)
                .map(|story| story.hook)
                .filter(|hook| !hook.trim().is_empty())
        } else {
            None
        };
        let opening_intro = stored_hook.unwrap_or_else(|| {
            "Morning mist clings to the cobblestones beyond the walled town gate. \
                 Somewhere behind those stone towers, a quiet reckoning is already underway \
                 as you step onto the market road and the first bells ring."
                .to_owned()
        });

        let voiced = match app.speech_if_audible() {
            Some(speech) => speech.narrate(&opening_intro).await,
            None => None,
        };

        // Switch to the clean scene fixture BEFORE placing the DM intro narration so the scenario
        // runner does not need to switch fixtures and wipe the DM box while the intro is speaking.
        let _ = crate::playground::go_fixture(app, "painters_day.json").await;

        let mut changes = vec![
            SceneChange::Home {
                edit: df_playground::home::change::HomeEdit::Clear {},
            },
            SceneChange::Screen {
                edit: df_playground::lobby::change::ScreenEdit::LobbyClear {},
            },
            SceneChange::Screen {
                edit: df_playground::lobby::change::ScreenEdit::LoadingClear {},
            },
            SceneChange::Narration {
                text: Some(opening_intro.clone()),
                speaker: Edit::Set("Storyteller".to_owned()),
                badge: Edit::Set(Glyph::Star),
                continue_label: Edit::Keep,
                voice: None,
                placement: None,
                progress: Edit::Keep,
            },
        ];
        let stinger_path = crate::media_library::media_directory(app.playground().files())
            .join(STORY_STINGER_MEDIA);
        let has_stinger = stinger_path.is_file();
        if has_stinger {
            changes.push(SceneChange::Sound {
                media: STORY_STINGER_MEDIA.to_owned(),
                target: df_playground::scene::Target::Tv,
                volume_percent: STORY_STINGER_VOLUME,
            });
        }
        let (intro_clip, intro_clip_bytes) = match &voiced {
            Some(crate::speech::Voiced::Played { clip, bytes, .. }) => {
                (Some(clip.clone()), Some(*bytes))
            }
            _ => (None, None),
        };
        if !has_stinger && let Some(clip) = &intro_clip {
            changes.push(crate::speech::sound_change(clip));
        }
        let stinger_played = crate::playground::apply_scene_changes(app, changes)
            .await
            .is_ok()
            && has_stinger;
        queue_opening_voice_after_stinger(
            app,
            intro_clip,
            intro_clip_bytes,
            &opening_intro,
            stinger_played,
        );

        app.seats().talk().hear(None, &opening_intro);

        emit_tempo_signal(app, NarrativeSignal::OpeningScene).await;

        app.record_line(format!(
            "NARRATIVE kickoff model={NARRATIVE_PLOT_MODEL} stinger={} played={stinger_played} \
             intro_voiced={}",
            STORY_STINGER_MEDIA,
            matches!(voiced, Some(crate::speech::Voiced::Played { .. }))
        ));
    }

    /// Stops any active autonomous Storyteller loop, background spine bootstrap, and scene-plate
    /// render owned by this session.
    pub fn stop_dm_session(&self) {
        let (existing, spine_task, harvester_task, prewarm_scheduler) = {
            let mut guard = self.lock();
            guard.spine_ready_rx = None;
            (
                guard.dm_session.take(),
                guard.spine_bootstrap_task.take(),
                guard.harvester_task.take(),
                guard.prewarm_scheduler.as_ref().map(Arc::clone),
            )
        };
        if let Some(scheduler) = prewarm_scheduler {
            scheduler.cancel_all();
        }
        if let Some(handle) = spine_task {
            handle.abort();
        }
        if let Some(handle) = harvester_task {
            handle.abort();
        }
        if let Some(handle) = existing {
            handle.stop();
        }
    }

    /// Unified production opening transition from the lobby into live play (`ALPHA-017`,
    /// `ALPHA-019`, `ALPHA-020`):
    /// - Emits ONE unified opening narration + optional TTS clip + stinger + Tempo signal (never
    ///   double-voicing or leaking `story.json` into Free Roam).
    /// - Binds every seated hero to its persona, records the opening beat on Story, and posts the
    ///   first party Ask to `/play`.
    /// - Starts the bounded autonomous Storyteller turn loop and kicks off live 16:9 opening
    ///   scene-plate generation.
    pub(crate) async fn open_opening_scene(&self, app: &Arc<AppState>, mode: AdventureMode) {
        self.stop_dm_session();

        let (seat_ids, hero_names) = bind_seated_personas(app).await;
        clear_story_spine(app);
        crate::seat::live_state::clear_clues_state(app);
        let _ = crate::playground::apply_scene_change(
            app,
            df_playground::scene::SceneChange::ClearClues {},
        )
        .await;
        self.reset_v2(app);
        let party_snapshots = turn_loop::collect_party_snapshot(app).await;
        let v2_heroes: Vec<engine_v2::HeroSnapshot> = party_snapshots
            .iter()
            .map(turn_loop::PartyHeroSnapshot::to_v2_hero_snapshot)
            .collect();
        let v2_config = self.v2_config();
        // On Codex CLI, open immediately from the grounded Free Roam starter instead of blocking
        // 25-90s on a synchronous world-forge; `campaign_spine_bootstrap` enriches the world in the background.
        let live_text_available = app.text().is_some_and(|text| {
            let p = text.status().profile;
            !p.starts_with("scripted") && !p.starts_with("codex")
        });
        let (opening, atlas, initial_spine) = match &mode {
            AdventureMode::FreeRoam => {
                if live_text_available {
                    let constraints = self.constraints();
                    let (forged, forged_atlas) = engine_v2::forge_world_for_free_roam(
                        app,
                        None,
                        &constraints,
                        &v2_heroes,
                        &v2_config,
                        None,
                    )
                    .await;
                    let opening_place_id = forged_atlas.party_location.clone();
                    let opening_place_name = forged_atlas
                        .current_node()
                        .map(|n| n.name.clone())
                        .unwrap_or_else(|| forged.blueprint.charter.region_name.clone());
                    let opening_beat = forged_world_opening(&forged, &opening_place_name);
                    let mut graph = df_knowledge::memory::InMemoryFactGraph::new();
                    let runtime = df_narrative::engine::StoryRuntimeState::from_forged_world(
                        forged.blueprint,
                        opening_place_id,
                        &mut graph,
                        0,
                    );
                    self.with_v2_mut(app, |v2| {
                        let _ = v2.replace_state(runtime, graph);
                    });
                    (opening_beat, forged_atlas, StorySpineState::default())
                } else {
                    let fallback_atlas = WorldAtlas::seed_free_roam();
                    let opening_place_id = fallback_atlas.party_location.clone();
                    let mut graph = df_knowledge::memory::InMemoryFactGraph::new();
                    for hero in &v2_heroes {
                        graph.upsert_entity(engine_v2::entity_card_from_hero_snapshot(
                            hero,
                            &opening_place_id,
                        ));
                    }
                    let runtime = df_narrative::engine::StoryRuntimeState {
                        current_place_id: opening_place_id,
                        ..Default::default()
                    };
                    self.with_v2_mut(app, |v2| {
                        let _ = v2.replace_state(runtime, graph);
                    });
                    (
                        free_roam_opening(&hero_names),
                        fallback_atlas,
                        StorySpineState::default(),
                    )
                }
            }
            AdventureMode::Story | AdventureMode::Resume(_) => {
                let story = self.load_story(app);
                let atlas = story
                    .as_ref()
                    .map(atlas_from_story)
                    .unwrap_or_else(WorldAtlas::seed_free_roam);
                let spine = story
                    .as_ref()
                    .map(StorySpineState::from_plotted_story)
                    .unwrap_or_default();
                if let Some(plotted) = story.as_ref() {
                    let (runtime, graph) = engine_v2::seed_v2_from_plotted_story(
                        plotted, &atlas, &v2_heroes, &v2_config,
                    );
                    self.with_v2_mut(app, |v2| {
                        let _ = v2.replace_state(runtime, graph);
                    });
                }
                (story_mode_opening(story), atlas, spine)
            }
        };

        self.set_atlas(atlas.clone());
        let opening_clock = initial_spine.world_clock.clone();
        self.set_story_spine(initial_spine.clone());
        self.start_world_clock();
        self.ensure_world_clock_ticker(Arc::clone(app));
        story_spine::set_world_clock_badge(app, Some(&opening_clock));
        save_story_spine(app, &initial_spine);
        let initial_board = self.clear_storyboard_insets();
        self.lock().active_scene_index = 0;

        if matches!(mode, AdventureMode::FreeRoam)
            && app
                .text()
                .is_some_and(|text| !text.status().profile.starts_with("scripted"))
        {
            let (ready_tx, ready_rx) = watch::channel(false);
            let boot_app = Arc::clone(app);
            let boot_heroes = hero_names.clone();
            let boot_constraints = self.constraints();
            let boot_atlas = atlas.clone();
            let boot_opening_clock = opening_clock.clone();
            let handle = tokio::spawn(async move {
                set_world_updating_badge(&boot_app, true, None);
                match bootstrap_campaign_spine(
                    &boot_app,
                    &boot_heroes,
                    &boot_constraints,
                    &boot_atlas,
                    Some(boot_opening_clock.clone()),
                    1,
                    None,
                )
                .await
                {
                    Ok(bootstrapped) => {
                        let established_v2_npcs: Vec<(
                            String,
                            String,
                            Option<String>,
                            story_spine::NpcDisposition,
                        )> = boot_app.narrative().with_v2_ref(&boot_app, |v2| {
                            v2.memory
                                .graph()
                                .entities()
                                .filter(|card| {
                                    card.kind == df_knowledge::memory::EntityKind::Npc
                                        && (card.created_turn > 0
                                            || card.updated_turn > 0
                                            || card.emotional_state.last_shift_turn > 0
                                            || card.rapport != 0
                                            || card.attitude
                                                != df_knowledge::memory::Attitude::Neutral)
                                })
                                .map(|card| {
                                    (
                                        card.display_name.clone(),
                                        card.summary.clone(),
                                        card.location_id.clone(),
                                        story_spine::NpcDisposition::from_v2_attitude(
                                            card.attitude,
                                            card.rapport,
                                        ),
                                    )
                                })
                                .collect()
                        });
                        let mut added_npcs: Vec<(String, String, String)> = Vec::new();
                        let merged = boot_app.narrative().with_spine_mut(|current| {
                            let has_committed_play = !current.action_chronicle.is_empty()
                                || current.world_clock != boot_opening_clock;
                            if !current.spine.is_seeded() {
                                let preserved_phase = current.spine.act_phase;
                                current.spine = bootstrapped.spine;
                                current.spine.act_phase =
                                    preserved_phase.max_phase(current.spine.act_phase);
                                // Never jump the live world clock mid-scene once turns or realtime ticks have progressed.
                                if !has_committed_play {
                                    current.world_clock = bootstrapped.world_clock;
                                }
                                for mut npc in bootstrapped.characters.npcs {
                                    if let Some((
                                        _,
                                        established_summary,
                                        established_loc,
                                        established_attitude,
                                    )) = established_v2_npcs
                                        .iter()
                                        .find(|(name, _, _, _)| npc.matches_name(name))
                                    {
                                        if !established_summary.trim().is_empty() {
                                            npc.role = established_summary.clone();
                                        }
                                        if let Some(loc) = established_loc
                                            .as_deref()
                                            .map(str::trim)
                                            .filter(|id| !id.is_empty())
                                        {
                                            npc.last_seen_place_id = loc.to_owned();
                                        }
                                        npc.attitude_toward_party = *established_attitude;
                                    }
                                    if !current
                                        .characters
                                        .npcs
                                        .iter()
                                        .any(|existing| existing.matches_name(&npc.name))
                                    {
                                        added_npcs.push((
                                            npc.name.clone(),
                                            npc.role.clone(),
                                            npc.last_seen_place_id.clone(),
                                        ));
                                        current.characters.npcs.push(npc);
                                    }
                                }
                                // Never inject synthetic T00 opening chronicle entries after real turns have been played
                                // (e.g., a late bootstrap completing after morning turns).
                                if current.action_chronicle.is_empty() {
                                    for action in bootstrapped.action_chronicle {
                                        story_spine::push_action_record(
                                            &mut current.action_chronicle,
                                            action,
                                        );
                                    }
                                }
                            }
                            // Keep already-met NPCs' spine attitude synchronized with live v2.memory.
                            for existing in &mut current.characters.npcs {
                                if let Some((_, _, _, established_attitude)) = established_v2_npcs
                                    .iter()
                                    .find(|(name, _, _, _)| existing.matches_name(name))
                                {
                                    existing.attitude_toward_party = *established_attitude;
                                }
                            }
                            let _ = current.merge_town_dossier(
                                bootstrapped.location_plans,
                                bootstrapped.cast_schedule,
                            );
                            current.clone()
                        });
                        if !added_npcs.is_empty() {
                            boot_app.narrative().with_v2_mut(&boot_app, |v2| {
                                for (name, role, place_id) in &added_npcs {
                                    let loc =
                                        (!place_id.trim().is_empty()).then_some(place_id.as_str());
                                    engine_v2::ensure_npc_entity(&mut v2.memory, name, role, loc);
                                }
                            });
                        }
                        save_story_spine(&boot_app, &merged);
                    }
                    Err(reason) => {
                        boot_app.record_line(format!(
                            "NARRATIVE spine_bootstrap_failed reason={reason}"
                        ));
                    }
                }
                set_world_updating_badge(&boot_app, false, None);
                let _ = ready_tx.send(true);
            });
            self.track_spine_bootstrap(handle, ready_rx);
        }

        // Synthesize ONE Storyteller TTS clip before swapping the fixture and TV scene.
        let voiced = match app.speech_if_audible() {
            Some(speech) => speech.narrate(&opening.narration).await,
            None => None,
        };
        let (clip_name, clip_bytes) = match &voiced {
            Some(crate::speech::Voiced::Played { clip, bytes, .. }) => {
                (Some(clip.clone()), Some(*bytes))
            }
            _ => (None, None),
        };

        // Switch to the clean scene fixture BEFORE placing the narration and backdrop so the
        // scene transition clears the lobby cleanly without wiping the narration box.
        let _ = crate::playground::go_fixture(app, "painters_day.json").await;

        let media_dir = crate::media_library::media_directory(app.playground().files());
        let cached_opening_backdrop = scene_plate::find_cached_opening_plate(
            &media_dir,
            &atlas,
            &atlas.party_location,
            &opening.place,
        );
        let backdrop_change = match cached_opening_backdrop {
            Some(cached_media) => SceneChange::Image {
                slot: ImageSlot::TvBackdrop,
                media: cached_media,
                caption: None,
                rotation_degrees: 0,
                slide: None,
                layout: None,
                plate: PlateKind::Room,
            },
            // Show a curated establishing vista while the location's custom plate paints so the
            // living-room TV never flashes an empty blue screen (`BL-01`), falling back to clear
            // only if the curated vista file is absent.
            None => {
                const CURATED_FALLBACK_BACKDROP: &str = "adventure-citadel-waterfall.webp";
                if media_dir.join(CURATED_FALLBACK_BACKDROP).is_file() {
                    SceneChange::Image {
                        slot: ImageSlot::TvBackdrop,
                        media: CURATED_FALLBACK_BACKDROP.to_owned(),
                        caption: None,
                        rotation_degrees: 0,
                        slide: None,
                        layout: None,
                        plate: PlateKind::Room,
                    }
                } else {
                    SceneChange::ClearImage {
                        slot: ImageSlot::TvBackdrop,
                    }
                }
            }
        };

        let mut changes = vec![
            SceneChange::Home {
                edit: df_playground::home::change::HomeEdit::Clear {},
            },
            SceneChange::Screen {
                edit: df_playground::lobby::change::ScreenEdit::LobbyClear {},
            },
            SceneChange::Screen {
                edit: df_playground::lobby::change::ScreenEdit::LoadingClear {},
            },
            backdrop_change,
            SceneChange::Story {
                mark: StoryMark {
                    title: opening.title.clone(),
                    progress: Some(Progress {
                        index: 1,
                        total: opening.total_scenes,
                        title: Some(clean_phrase(&opening.place)),
                    }),
                },
            },
            SceneChange::Narration {
                text: Some(opening.narration.clone()),
                speaker: Edit::Set("Storyteller".to_owned()),
                badge: Edit::Set(Glyph::Star),
                continue_label: Edit::Keep,
                voice: None,
                placement: None,
                progress: Edit::Keep,
            },
        ];
        if initial_board.mode.is_collage() {
            changes.push(SceneChange::Storyboard {
                board: initial_board,
            });
        }
        let stinger_path = crate::media_library::media_directory(app.playground().files())
            .join(STORY_STINGER_MEDIA);
        let has_stinger = stinger_path.is_file();
        if has_stinger {
            changes.push(SceneChange::Sound {
                media: STORY_STINGER_MEDIA.to_owned(),
                target: df_playground::scene::Target::Tv,
                volume_percent: STORY_STINGER_VOLUME,
            });
        }
        if !has_stinger && let Some(clip) = &clip_name {
            changes.push(crate::speech::sound_change(clip));
        }
        let stinger_played = crate::playground::apply_scene_changes(app, changes)
            .await
            .is_ok()
            && has_stinger;
        queue_opening_voice_after_stinger(
            app,
            clip_name,
            clip_bytes,
            &opening.narration,
            stinger_played,
        );

        let opening_cards = opening.asking.cards.clone();
        let ask_id = {
            let mut talk = app.seats().talk();
            talk.hear(None, &opening.narration);
            if seat_ids.is_empty() {
                0
            } else {
                talk.ask(&seat_ids, opening.asking)
            }
        };

        if let Some(tempo) = app.tempo() {
            load_adventure_music_table(app, tempo).await;
        }
        emit_tempo_signal(app, NarrativeSignal::OpeningScene).await;

        let opening_place_id = atlas.party_location.clone();
        let opening_scene_npcs: Vec<turn_loop::SceneNpc> = atlas
            .current_node()
            .map(|node| {
                node.npcs
                    .iter()
                    .map(|npc| turn_loop::SceneNpc {
                        name: npc.name.clone(),
                        look: npc.look.clone(),
                        voice_gender: npc
                            .voice_gender
                            .as_deref()
                            .and_then(crate::speech::VoiceGender::from_key)
                            .unwrap_or_default(),
                        voice_age: npc
                            .voice_age
                            .as_deref()
                            .and_then(crate::speech::VoiceAge::from_key)
                            .unwrap_or_default(),
                        stage_layer: turn_loop::StageLayer::Foreground,
                        damage_state: turn_loop::DamageState::None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let opening_npc_names: Vec<String> = opening_scene_npcs
            .iter()
            .map(|npc| npc.name.clone())
            .collect();
        let mut opening_witness_ids: Vec<String> =
            v2_heroes.iter().map(|hero| hero.id.clone()).collect();
        opening_witness_ids.extend(opening_npc_names.iter().cloned());
        self.with_v2_mut(app, |v2| {
            engine_v2::record_v2_witnessed_beat(
                v2,
                &engine_v2::WitnessedBeatInput {
                    place_id: &opening_place_id,
                    turn: 0,
                    turn_seq: 0,
                    speaker_id: "storyteller",
                    speaker_name: "Storyteller",
                    text: &opening.narration,
                    present_entity_ids: &opening_witness_ids,
                },
            );
        });
        let opening_witnessed = vec![WitnessedBeat {
            place_id: opening_place_id.clone(),
            turn: 0,
            speaker: None,
            text: opening.narration.clone(),
            present_npcs: opening_npc_names,
        }];
        let opening_shot = CameraShot::EstablishingWide;

        let seed = DmSessionSeed {
            adventure_title: opening.title.clone(),
            adventure_mode: mode.clone(),
            current_location: clean_phrase(&opening.place),
            total_scenes: opening.total_scenes,
            scene_index: 1,
            turn_number: 0,
            turns_since_last_plate: 0,
            recent_rolls: Vec::new(),
            scene_npcs: opening_scene_npcs.clone(),
            witnessed_beats: opening_witnessed.clone(),
            story_leads: Vec::new(),
            last_camera_shot: Some(opening_shot),
            hero_visual_conditions: BTreeMap::new(),
            npc_voice_aliases: BTreeMap::new(),
        };
        let handle = spawn_dm_loop(Arc::clone(app), seed);
        let plate_slot = handle.plate_slot();
        self.lock().dm_session = Some(handle);

        let mut initial_checkpoint = crate::seat::live_state::snapshot_from_state(app, mode.key());
        initial_checkpoint.adventure_title = opening.title.clone();
        initial_checkpoint.current_location = clean_phrase(&opening.place);
        initial_checkpoint.active_cards = opening_cards;
        initial_checkpoint.witnessed_beats = opening_witnessed;
        initial_checkpoint.last_camera_shot = Some(opening_shot.key().to_owned());
        crate::seat::live_state::save_checkpoint(app, &initial_checkpoint);

        let visual_strategy = scene_visual_strategy_from_env();
        let current_room = atlas
            .current_node()
            .and_then(|node| node.room_blueprint.as_ref().zip(node.room_state.as_ref()));
        if visual_strategy.is_composition() {
            let lighting_band = lighting_band_from_clock(Some(&opening_clock));
            let stage_location_id = if opening_place_id.is_empty() {
                clean_phrase(&opening.place)
            } else {
                opening_place_id.clone()
            };
            let location_key = if opening_place_id.is_empty() {
                opening.place.as_str()
            } else {
                opening_place_id.as_str()
            };
            let cache_key = background_plate_cache_key(location_key, None, Some(&lighting_band));
            let (blueprint, room_state) = match current_room {
                Some((bp, rs)) => (Some(bp), Some(rs)),
                None => (None, None),
            };
            let lua_plate_direction = resolve_lua_scene_plate_direction(
                app,
                location_key,
                &opening.place,
                Some(&opening_clock),
                false,
            );
            let plate_prompt = build_composition_background_prompt_with_direction(
                BackgroundPlatePromptInput {
                    location: &opening.place,
                    atmosphere: &opening.plate_atmosphere,
                    blueprint,
                    room_state,
                    camera_shot: opening_shot,
                    world_clock: Some(&opening_clock),
                    pov_id: None,
                    style_anchor: None,
                },
                lua_plate_direction.as_deref(),
            );
            spawn_scene_plate_render_for_strategy(
                Arc::clone(app),
                plate_slot,
                PlateRenderSpec {
                    kind: "opening",
                    title_indicator: PAINTING_SCENE_TITLE,
                    place_id: opening_place_id,
                    turn_number: 0,
                    location: clean_phrase(&opening.place),
                    prompt: plate_prompt,
                    heroes: Vec::new(),
                    scene_npcs: Vec::new(),
                    continuity_base: None,
                },
                None,
                visual_strategy,
                Some(BackgroundPlateOptions {
                    pov_id: None,
                    style_anchor: None,
                    cache_key,
                }),
            );
            self.activate_live_stage(
                app,
                &stage_location_id,
                opening_shot.key(),
                &opening_scene_npcs,
                0,
            )
            .await;
        } else {
            let heroes = collect_seated_hero_visuals(app).await;
            let cast_sheet_tags = resolve_cast_sheet_tags(app, &heroes, &[], false);
            let empty_conditions = BTreeMap::new();
            let plate_prompt = match current_room {
                Some((blueprint, room_state)) => build_room_plate_prompt_with_context(
                    RoomPlatePromptInput {
                        place_name: &opening.place,
                        blueprint,
                        room_state,
                        visual_beat: &opening.plate_atmosphere,
                        heroes: &heroes,
                        npc_conditions: &empty_conditions,
                        editing_base: false,
                        camera_shot: opening_shot,
                    },
                    Some(&opening_clock),
                    (!cast_sheet_tags.is_empty()).then_some(&cast_sheet_tags),
                ),
                None => build_opening_plate_prompt_with_clock(
                    &opening.place,
                    &opening.plate_atmosphere,
                    &heroes,
                    Some(&opening_clock),
                ),
            };
            spawn_scene_plate_render(
                Arc::clone(app),
                plate_slot,
                PlateRenderSpec {
                    kind: "opening",
                    title_indicator: PAINTING_SCENE_TITLE,
                    place_id: opening_place_id,
                    turn_number: 0,
                    location: clean_phrase(&opening.place),
                    prompt: plate_prompt,
                    heroes,
                    scene_npcs: opening_scene_npcs,
                    continuity_base: None,
                },
            );
        }

        app.record_line_and_echo(format!(
            "NARRATIVE opening_scene mode={} title={:?} place={:?} seats={} ask={ask_id} \
             stinger_played={stinger_played} voiced={}",
            mode.key(),
            opening.title,
            opening.place,
            seat_ids.len(),
            matches!(voiced, Some(crate::speech::Voiced::Played { .. }))
        ));
    }

    /// Resumes the autonomous Storyteller loop, adventure music, and cached scene plate / SAM3
    /// layout from a restored [`crate::seat::live_state::LiveSessionCheckpoint`] (`ALPHA-058`).
    pub(crate) async fn resume_from_checkpoint(
        &self,
        app: &Arc<AppState>,
        checkpoint: &crate::seat::live_state::LiveSessionCheckpoint,
    ) {
        self.stop_dm_session();
        let mode = match checkpoint.adventure_mode.as_str() {
            "story" => AdventureMode::Story,
            _ => AdventureMode::FreeRoam,
        };
        let restored_atlas = checkpoint.world_atlas.clone().unwrap_or_else(|| {
            if matches!(mode, AdventureMode::Story) {
                self.load_story(app)
                    .as_ref()
                    .map(atlas_from_story)
                    .unwrap_or_else(WorldAtlas::seed_free_roam)
            } else {
                WorldAtlas::seed_free_roam()
            }
        });
        self.set_atlas(restored_atlas.clone());
        self.reload_v2(app);
        if matches!(mode, AdventureMode::Story) {
            let needs_story_seed = self.with_v2_ref(app, |v2| {
                v2.runtime.charter.region_name.trim().is_empty()
                    && v2.graph().entities().next().is_none()
            });
            if needs_story_seed && let Some(plotted) = self.load_story(app) {
                let v2_config = self.v2_config();
                let party_snapshots = turn_loop::collect_party_snapshot(app).await;
                let v2_heroes: Vec<engine_v2::HeroSnapshot> = party_snapshots
                    .iter()
                    .map(turn_loop::PartyHeroSnapshot::to_v2_hero_snapshot)
                    .collect();
                let (runtime, graph) = engine_v2::seed_v2_from_plotted_story(
                    &plotted,
                    &restored_atlas,
                    &v2_heroes,
                    &v2_config,
                );
                self.with_v2_mut(app, |v2| {
                    let _ = v2.replace_state(runtime, graph);
                });
            }
        }
        self.start_world_clock();
        self.ensure_world_clock_ticker(Arc::clone(app));
        if let Some(loaded_spine) = load_story_spine(app) {
            story_spine::set_world_clock_badge(app, Some(&loaded_spine.world_clock));
            self.set_story_spine(loaded_spine);
        } else if matches!(mode, AdventureMode::Story) {
            let adapted = self
                .load_story(app)
                .as_ref()
                .map(StorySpineState::from_plotted_story)
                .unwrap_or_default();
            story_spine::set_world_clock_badge(app, Some(&adapted.world_clock));
            self.set_story_spine(adapted.clone());
            save_story_spine(app, &adapted);
        } else {
            let baseline = StorySpineState::default();
            story_spine::set_world_clock_badge(app, Some(&baseline.world_clock));
            self.set_story_spine(baseline.clone());
            save_story_spine(app, &baseline);
            if checkpoint.turn_number > 0
                && app
                    .text()
                    .is_some_and(|text| !text.status().profile.starts_with("scripted"))
            {
                let (ready_tx, ready_rx) = watch::channel(false);
                let boot_app = Arc::clone(app);
                let boot_constraints = self.constraints();
                let boot_atlas = restored_atlas;
                let boot_transcript: Vec<String> = checkpoint
                    .heard
                    .iter()
                    .map(|line| match &line.speaker {
                        Some(speaker) => format!("{speaker}: {}", line.text),
                        None => line.text.clone(),
                    })
                    .collect();
                let boot_leads = checkpoint.story_leads.clone();
                let boot_npcs: Vec<String> = checkpoint
                    .scene_npcs
                    .iter()
                    .map(|npc| npc.name.clone())
                    .collect();
                let handle =
                    tokio::spawn(async move {
                        let heroes: Vec<String> = turn_loop::collect_party_snapshot(&boot_app)
                            .await
                            .into_iter()
                            .map(|h| format!("{} ({} {})", h.name, h.species, h.class))
                            .collect();
                        match bootstrap_retroactive_spine(
                            &boot_app,
                            &heroes,
                            &boot_constraints,
                            &boot_atlas,
                            &boot_transcript,
                            &boot_leads,
                            &boot_npcs,
                        )
                        .await
                        {
                            Ok(bootstrapped) => {
                                let merged =
                                    boot_app.narrative().with_spine_mut(|current| {
                                        if !current.spine.is_seeded() {
                                            current.spine = bootstrapped.spine;
                                            if current.action_chronicle.is_empty() {
                                                current.world_clock = bootstrapped.world_clock;
                                                for action in bootstrapped.action_chronicle {
                                                    story_spine::push_action_record(
                                                        &mut current.action_chronicle,
                                                        action,
                                                    );
                                                }
                                            }
                                            for npc in bootstrapped.characters.npcs {
                                                if !current.characters.npcs.iter().any(|existing| {
                                                    existing.matches_name(&npc.name)
                                                }) {
                                                    current.characters.npcs.push(npc);
                                                }
                                            }
                                        }
                                        let _ = current.merge_town_dossier(
                                            bootstrapped.location_plans,
                                            bootstrapped.cast_schedule,
                                        );
                                        current.clone()
                                    });
                                save_story_spine(&boot_app, &merged);
                            }
                            Err(reason) => {
                                boot_app.record_line(format!(
                                    "NARRATIVE spine_bootstrap_failed reason={reason}"
                                ));
                            }
                        }
                        let _ = ready_tx.send(true);
                    });
                self.track_spine_bootstrap(handle, ready_rx);
            }
        }
        let title = if checkpoint.adventure_title.trim().is_empty() {
            "Free Roam".to_owned()
        } else {
            checkpoint.adventure_title.clone()
        };
        let location = if checkpoint.current_location.trim().is_empty() {
            "Lantern Crossroads".to_owned()
        } else {
            clean_phrase(&checkpoint.current_location)
        };
        let scene_npcs: Vec<turn_loop::SceneNpc> = checkpoint
            .scene_npcs
            .iter()
            .filter(|npc| !npc.name.trim().is_empty())
            .map(|npc| turn_loop::SceneNpc {
                name: npc.name.clone(),
                look: npc.look.clone(),
                voice_gender: crate::speech::VoiceGender::from_key(&npc.voice_gender)
                    .unwrap_or_default(),
                voice_age: crate::speech::VoiceAge::from_key(&npc.voice_age).unwrap_or_default(),
                stage_layer: turn_loop::StageLayer::Foreground,
                damage_state: turn_loop::DamageState::None,
            })
            .collect();

        let tempo_restored = if let Some(tempo) = app.tempo() {
            load_adventure_music_table_with_restore(app, tempo, true).await
        } else {
            false
        };
        if !tempo_restored {
            emit_tempo_signal(app, NarrativeSignal::OpeningScene).await;
        }

        let restored_npcs = scene_npcs.clone();
        let resume_shot_key = checkpoint
            .last_camera_shot
            .as_deref()
            .and_then(CameraShot::from_key)
            .unwrap_or(CameraShot::EstablishingWide)
            .key();
        let stage_location_id = self
            .atlas_snapshot()
            .map(|atlas| atlas.party_location.clone())
            .filter(|id| !id.trim().is_empty())
            .unwrap_or_else(|| {
                location
                    .to_ascii_lowercase()
                    .replace(|c: char| !c.is_ascii_alphanumeric(), "_")
            });
        let seed = DmSessionSeed {
            adventure_title: title.clone(),
            adventure_mode: mode.clone(),
            current_location: location.clone(),
            total_scenes: 1,
            scene_index: 1,
            turn_number: checkpoint.turn_number,
            turns_since_last_plate: checkpoint.turns_since_last_plate,
            recent_rolls: checkpoint.recent_rolls.clone(),
            scene_npcs,
            witnessed_beats: checkpoint.witnessed_beats.clone(),
            story_leads: checkpoint.story_leads.clone(),
            last_camera_shot: checkpoint
                .last_camera_shot
                .as_deref()
                .and_then(CameraShot::from_key),
            hero_visual_conditions: checkpoint.hero_visual_conditions.clone(),
            npc_voice_aliases: checkpoint.npc_voice_aliases.clone(),
        };
        let handle = spawn_dm_loop(Arc::clone(app), seed);
        let plate_slot = handle.plate_slot();
        if let Some(media) = checkpoint
            .active_plate_media
            .as_deref()
            .filter(|name| !name.trim().is_empty())
        {
            let files = app.playground().files();
            let media_dir = crate::media_library::media_directory(files);
            let layouts_dir = files.assets().join(crate::locate::LAYOUT_DIRECTORY);
            let media_owned = media.to_owned();
            let layout = tokio::task::spawn_blocking(move || {
                crate::seat::live_state::load_plate_layout(&media_dir, &layouts_dir, &media_owned)
            })
            .await
            .ok()
            .flatten();
            plate_slot.seed_restored(location.clone(), media.to_owned(), layout);
        }
        self.lock().dm_session = Some(handle);
        if !checkpoint.story_leads.is_empty() {
            turn_loop::sync_clue_board(app, &checkpoint.story_leads).await;
        }
        self.activate_live_stage(
            app,
            &stage_location_id,
            resume_shot_key,
            &restored_npcs,
            usize::try_from(checkpoint.turn_number).unwrap_or(0),
        )
        .await;
        app.record_line_and_echo(format!(
            "NARRATIVE resumed_from_checkpoint mode={} title={:?} place={:?} turn={} plate={}",
            mode.key(),
            title,
            location,
            checkpoint.turn_number,
            checkpoint.active_plate_media.as_deref().unwrap_or("-")
        ));
    }

    /// Single shared activation surface for entering live play (used by BOTH New Adventure and
    /// Continue/checkpoint resume): guarantees the real-time world clock, clock badge, live
    /// storybook figures, and SAM silhouette masks always initialize identically with zero drift.
    pub(in crate::narrative) async fn activate_live_stage(
        &self,
        app: &Arc<AppState>,
        location_id: &str,
        shot_key: &str,
        scene_npcs: &[turn_loop::SceneNpc],
        speech_beat: usize,
    ) {
        self.start_world_clock();
        self.ensure_world_clock_ticker(Arc::clone(app));
        let clock = self.spine_snapshot().world_clock;
        story_spine::set_world_clock_badge(app, Some(&clock));
        self.with_v2_mut(app, |v2| {
            let loc = (!location_id.trim().is_empty()).then_some(location_id);
            if let Some(pid) = loc {
                engine_v2::sync_hero_entities_location(&mut v2.memory, pid, 0);
            }
            for npc in scene_npcs {
                engine_v2::ensure_npc_entity_from_scene(
                    &mut v2.memory,
                    &npc.name,
                    &npc.look,
                    loc,
                    Some(npc.voice_gender.key()),
                    Some(npc.voice_age.key()),
                );
            }
        });
        storybook_stage::sync_live_storybook_stage(
            app,
            location_id,
            shot_key,
            scene_npcs,
            None,
            speech_beat,
            None,
        )
        .await;
    }
}
