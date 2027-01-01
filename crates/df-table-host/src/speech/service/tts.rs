//! Text-to-speech synthesis, budget reservation, clip storage, and scene audio cues.

use std::time::Instant;

use df_playground::limits::MAXIMUM_QUESTION_CHARACTERS;
use df_playground::scene::{SceneChange, Target};
use df_providers::{ELEVEN_V3_TTS_MODEL, VoiceDelivery, VoiceExpression, has_v3_audio_tags};
use df_types::saturating_millis;

use super::profile::{TtsSpeaker, TtsUtterance, VoiceAge, VoiceGender, VoiceProfile};
use super::voice_picker::{npc_voice_slug, redact_voice_id};
use super::{Speech, SpeechVerb};
use crate::audio_cost::tts_rate_for_model;
use crate::command::DEFAULT_VOLUME;
use crate::playground::apply_scene_changes;
use crate::speech::clips::{Clip, store_clip};
use crate::speech::provider::SynthesisCall;
use crate::speech::request::{
    ClipPlayed, SpeakRequest, SpeechError, SpeechFeature, SpeechProviderCause, Voiced,
};
use crate::speech::voices::{ResolvedVoice, VoiceSource, check_character};

/// A line that was voiced and kept as a clip.
pub(in crate::speech) struct Synthesized {
    pub(in crate::speech) clip: Clip,
    pub(in crate::speech) voice_profile: String,
    pub(in crate::speech) synthesis_ms: u64,
}

/// Intensity threshold at which `eleven_v3` uses Creative stability (`0.0`), matching
/// `df_providers::VoiceExpression::eleven_v3_stability`.
const HIGH_INTENSITY_PROFILE_THRESHOLD: u8 = 60;

impl Speech {
    /// Voices `text` in the voice of `character` (or `voice` when named) with `delivery`, keeps
    /// the clip in the media library and answers its name. It plays nothing.
    pub(in crate::speech) async fn synthesize_with_delivery(
        &self,
        text: &str,
        character: Option<&str>,
        voice: Option<&str>,
        delivery: VoiceDelivery,
    ) -> Result<Synthesized, SpeechError> {
        self.synthesize_with_expression(
            text,
            character,
            voice,
            VoiceExpression::from_delivery(delivery),
        )
        .await
    }

    /// Voices `text` in the voice of `character` (or `voice` when named) with `expression`, keeps
    /// the clip in the media library and answers its name. It plays nothing.
    pub(in crate::speech) async fn synthesize_with_expression(
        &self,
        text: &str,
        character: Option<&str>,
        voice: Option<&str>,
        expression: VoiceExpression,
    ) -> Result<Synthesized, SpeechError> {
        // The one place the voice supplier is called, so the switch is checked here: nothing that
        // costs money is sent while text to speech is off, whoever asks.
        self.require_on(SpeechFeature::Tts)?;
        let mut stop_rx = self.tts_stop.subscribe();
        let start_generation = *stop_rx.borrow_and_update();
        check_text(text)?;
        if let Some(character) = character {
            check_character(character)?;
        }
        self.check_configured()?;
        let book = self.voice_book().await?;
        let resolved = match (character, voice) {
            (Some(character), None) if book.voice_of(character).is_none() => {
                match self.cast_first_voice(character).await {
                    Some(id) => ResolvedVoice {
                        id,
                        source: VoiceSource::Character,
                    },
                    None => book.resolve(Some(character), None)?,
                }
            }
            _ => book.resolve(character, voice)?,
        };
        if !self.tts_running() || *self.tts_stop.borrow() != start_generation {
            self.app
                .record_line("SPEECH cancelled verb=speak reason=tts_stopped".to_owned());
            return Err(SpeechError::Disabled {
                feature: SpeechFeature::Tts,
            });
        }
        let characters = u64::try_from(text.chars().count()).unwrap_or(u64::MAX);
        let requested_model = self.port.expression_tts_model(expression, text);
        let base_tts_rate = self
            .app
            .audio_cost()
            .today_report()
            .tts_micro_dollars_per_char;
        let tts_rate = tts_rate_for_model(requested_model, base_tts_rate);
        let tts_supplier = df_commerce::margin::tts_supplier_micro_usd(characters, tts_rate);
        let pool_reservation = match self.app.spend().reserve_pool(tts_supplier) {
            Ok(reservation) => reservation,
            Err(refusal) => {
                let (balance_micro_usd, required_micro_usd) = match refusal {
                    crate::spend::SpendRefusal::InsufficientPool {
                        balance_micro_usd,
                        required_micro_usd,
                    } => {
                        crate::narrative::story_spine::set_pool_empty_badge(&self.app, true);
                        (balance_micro_usd, required_micro_usd)
                    }
                    crate::spend::SpendRefusal::InvalidMargin(_) => (0, tts_supplier),
                };
                self.app.record_line_and_echo(format!(
                    "SPEND refused kind=tts chars={characters} reason={refusal:?}"
                ));
                return Err(SpeechError::BudgetExceeded {
                    spent_micro_dollars: 0,
                    budget_micro_dollars: balance_micro_usd,
                    requested_micro_dollars: required_micro_usd,
                });
            }
        };
        let reservation = match self
            .app
            .audio_cost()
            .reserve_tts_for_model(requested_model, characters)
        {
            Ok(reservation) => reservation,
            Err(exceeded) => {
                self.app.record_line_and_echo(format!(
                    "SPEECH budget_capped chars={characters} requested_micro_dollars={} \
                     today_tts_micro_dollars={} budget_micro_dollars={}",
                    exceeded.requested_micro_dollars,
                    exceeded.spent_micro_dollars,
                    exceeded.budget_micro_dollars
                ));
                return Err(SpeechError::BudgetExceeded {
                    spent_micro_dollars: exceeded.spent_micro_dollars,
                    budget_micro_dollars: exceeded.budget_micro_dollars,
                    requested_micro_dollars: exceeded.requested_micro_dollars,
                });
            }
        };
        if !self.tts_running() || *self.tts_stop.borrow() != start_generation {
            pool_reservation.release();
            self.app
                .record_line("SPEECH cancelled verb=speak reason=tts_stopped".to_owned());
            return Err(SpeechError::Disabled {
                feature: SpeechFeature::Tts,
            });
        }
        let voice_tag = redact_voice_id(&resolved.id);
        let speaker_label = character.unwrap_or(resolved.source.key());
        let started = Instant::now();
        let made = tokio::select! {
            biased;
            _ = stop_rx.changed() => {
                // Synthesis was already dispatched to the provider; commit supplier spend so a
                // mid-flight stop never un-bills characters already sent to TTS.
                let recorded = reservation.commit();
                let (spend_entry, pool_balance) =
                    pool_reservation.commit(crate::spend::SpendCharge {
                        kind: df_commerce::margin::ModelKind::Tts,
                        provider: "speech".to_owned(),
                        model: requested_model.to_owned(),
                        supplier_micro_usd: recorded.cost_micro_dollars,
                        seat: None,
                    });
                self.app
                    .record_line_and_echo(crate::spend::format_spend_audit_line(
                        &spend_entry,
                        pool_balance,
                    ));
                self.app.record_line("SPEECH cancelled verb=speak reason=tts_stopped".to_owned());
                return Err(SpeechError::Disabled {
                    feature: SpeechFeature::Tts,
                });
            }
            result = self.port.synthesize_with_expression(
                SynthesisCall {
                    text: text.to_owned(),
                    voice: resolved.id.clone(),
                },
                expression,
            ) => result,
        };
        let synthesis_ms = saturating_millis(started.elapsed());
        let delivered = match made {
            Ok(delivered) => delivered,
            Err(error) => {
                if matches!(
                    error,
                    SpeechError::Provider {
                        cause: SpeechProviderCause::Deadline | SpeechProviderCause::Unusable,
                    }
                ) {
                    let recorded = reservation.commit();
                    let (spend_entry, pool_balance) =
                        pool_reservation.commit(crate::spend::SpendCharge {
                            kind: df_commerce::margin::ModelKind::Tts,
                            provider: "speech".to_owned(),
                            model: requested_model.to_owned(),
                            supplier_micro_usd: recorded.cost_micro_dollars,
                            seat: None,
                        });
                    self.app
                        .record_line_and_echo(crate::spend::format_spend_audit_line(
                            &spend_entry,
                            pool_balance,
                        ));
                } else {
                    pool_reservation.release();
                }
                self.record_failure(SpeechVerb::Speak, &error, synthesis_ms);
                return Err(error);
            }
        };
        let actual_model = delivered.model;
        let profile = format_voice_profile(&resolved, actual_model, expression, text);
        let recorded = reservation.commit_for_model(actual_model);
        let (spend_entry, pool_balance) = pool_reservation.commit(crate::spend::SpendCharge {
            kind: df_commerce::margin::ModelKind::Tts,
            provider: "speech".to_owned(),
            model: actual_model.to_owned(),
            supplier_micro_usd: recorded.cost_micro_dollars,
            seat: None,
        });
        self.app
            .record_line_and_echo(crate::spend::format_spend_audit_line(
                &spend_entry,
                pool_balance,
            ));
        if !self.tts_running() || *self.tts_stop.borrow() != start_generation {
            self.app
                .record_line("SPEECH cancelled verb=speak reason=tts_stopped".to_owned());
            return Err(SpeechError::Disabled {
                feature: SpeechFeature::Tts,
            });
        }
        let clip = store_clip(
            &self.app,
            &delivered.synthesis.audio,
            delivered.synthesis.format,
        )
        .await?;
        self.app.record_line(format!(
            "SPEECH synthesized clip={} bytes={} duration_ms={synthesis_ms} profile={profile} \
             character={speaker_label} voice_id={voice_tag} chars={} cost_micro_dollars={} \
             today_tts_micro_dollars={} budget_micro_dollars={}",
            clip.name,
            clip.bytes,
            recorded.characters,
            recorded.cost_micro_dollars,
            recorded.today_tts_micro_dollars,
            recorded.budget_micro_dollars
        ));
        Ok(Synthesized {
            clip,
            voice_profile: profile,
            synthesis_ms,
        })
    }

    /// Voices a line `character` says and answers what came of it. A failure is the answer, not
    /// an error: a line is never blocked by its voice.
    pub(crate) async fn voice_line(&self, character: &str, line: &str) -> Voiced {
        self.voice_line_with_delivery(character, line, VoiceDelivery::Neutral)
            .await
    }

    /// Voices a line `character` says with an explicit [`VoiceDelivery`] mode.
    pub(crate) async fn voice_line_with_delivery(
        &self,
        character: &str,
        line: &str,
        delivery: VoiceDelivery,
    ) -> Voiced {
        self.voice_line_with_expression(character, line, VoiceExpression::from_delivery(delivery))
            .await
    }

    /// Voices a line `character` says with an explicit [`VoiceExpression`].
    pub(crate) async fn voice_line_with_expression(
        &self,
        character: &str,
        line: &str,
        expression: VoiceExpression,
    ) -> Voiced {
        match self
            .synthesize_with_expression(line, Some(character), None, expression)
            .await
        {
            Ok(made) => Voiced::Played {
                clip: made.clip.name,
                bytes: made.clip.bytes,
                voice_profile: made.voice_profile,
                synthesis_ms: made.synthesis_ms,
            },
            Err(error) => {
                self.app.record_line(format!(
                    "SPEECH line_unvoiced character={character} error={}",
                    error.key()
                ));
                Voiced::Failed { error }
            }
        }
    }

    /// Voices a narrator line when TTS is running; returns `None` immediately when TTS is stopped.
    /// A synthesis failure is returned as `Some(Voiced::Failed { .. })` and never blocks gameplay.
    pub async fn narrate(&self, text: &str) -> Option<Voiced> {
        self.narrate_with_delivery(text, VoiceDelivery::Neutral)
            .await
    }

    /// Voices a narrator line with an explicit [`VoiceDelivery`] mode when TTS is running.
    pub async fn narrate_with_delivery(
        &self,
        text: &str,
        delivery: VoiceDelivery,
    ) -> Option<Voiced> {
        self.narrate_with_expression(text, VoiceExpression::from_delivery(delivery))
            .await
    }

    /// Voices a narrator line with an explicit [`VoiceExpression`] when TTS is running.
    pub async fn narrate_with_expression(
        &self,
        text: &str,
        expression: VoiceExpression,
    ) -> Option<Voiced> {
        if !self.tts_running() {
            return None;
        }
        Some(
            self.voice_line_with_expression("narrator", text, expression)
                .await,
        )
    }

    /// Normalizes an NPC display name into a valid `PersonaId` slug for voice and layout matching.
    pub(crate) fn npc_voice_slug(name: &str) -> Option<String> {
        npc_voice_slug(name)
    }

    /// Voices a character's 1st-person spoken dialogue in a distinct, session-consistent
    /// non-narrator voice matching `gender` when specified (assuming [`VoiceAge::Adult`]).
    /// Returns `None` when TTS is stopped.
    pub async fn speak_as_with_gender(
        &self,
        character_name: &str,
        gender: VoiceGender,
        text: &str,
    ) -> Option<Voiced> {
        self.speak_as(
            character_name,
            VoiceProfile::new(gender, VoiceAge::Adult),
            text,
        )
        .await
    }

    /// Voices a character's 1st-person spoken dialogue in a distinct, session-consistent
    /// non-narrator voice matching `gender` and `age`. Returns `None` when TTS is stopped.
    pub async fn speak_as_with_profile(
        &self,
        character_name: &str,
        gender: VoiceGender,
        age: VoiceAge,
        text: &str,
    ) -> Option<Voiced> {
        self.speak_as(character_name, VoiceProfile::new(gender, age), text)
            .await
    }

    /// Voices a character's 1st-person spoken dialogue using `profile` (gender, age, optional
    /// expressive [`VoiceDelivery`], and optional intensity). Returns `None` when TTS is stopped.
    pub async fn speak_as(
        &self,
        character_name: &str,
        profile: VoiceProfile,
        text: &str,
    ) -> Option<Voiced> {
        if !self.tts_running() {
            return None;
        }
        let expression = profile.expression();
        let Some(npc_id) = npc_voice_slug(character_name) else {
            return Some(
                self.voice_line_with_expression("narrator", text, expression)
                    .await,
            );
        };
        if npc_id == "narrator" || npc_id == "storyteller" {
            return Some(
                self.voice_line_with_expression("narrator", text, expression)
                    .await,
            );
        }
        self.ensure_npc_voice(&npc_id, profile.gender, profile.age)
            .await;
        Some(
            self.voice_line_with_expression(&npc_id, text, expression)
                .await,
        )
    }

    /// Voices a strongly-typed [`TtsUtterance`] through the single TTS engine and cues the clip on
    /// the scene. Refused with `SpeechError::Disabled` when TTS is stopped or stopped mid-flight.
    pub async fn speak_utterance(
        &self,
        utterance: TtsUtterance,
    ) -> Result<ClipPlayed, SpeechError> {
        let (character, voice) = match &utterance.speaker {
            TtsSpeaker::Narrator => (Some("narrator"), None),
            TtsSpeaker::Character(character) => (Some(character.as_str()), None),
            TtsSpeaker::Voice(voice) => (None, Some(voice.as_str())),
            TtsSpeaker::Default => (None, None),
        };
        let made = self
            .synthesize_with_delivery(&utterance.text, character, voice, utterance.delivery)
            .await?;
        self.require_on(SpeechFeature::Tts)?;
        let applied = apply_scene_changes(
            &self.app,
            vec![sound_change_for(&made.clip.name, utterance.target)],
        )
        .await
        .map_err(|error| SpeechError::Cue {
            cause: error.into(),
        })?;
        Ok(ClipPlayed {
            clip: made.clip.name,
            bytes: made.clip.bytes,
            voice_profile: made.voice_profile,
            synthesis_ms: made.synthesis_ms,
            revision: applied.revision,
        })
    }

    /// Voices the operator's text and cues the clip on the scene, as `scene sound` does.
    pub async fn speak(&self, request: SpeakRequest) -> Result<ClipPlayed, SpeechError> {
        let speaker = match (request.voice, request.character) {
            (Some(voice), _) => TtsSpeaker::Voice(voice),
            (None, Some(character)) => TtsSpeaker::Character(character),
            (None, None) => TtsSpeaker::Default,
        };
        self.speak_utterance(TtsUtterance {
            text: request.text,
            speaker,
            target: Target::Tv,
            delivery: VoiceDelivery::Neutral,
        })
        .await
    }
}

/// Formats the clip profile key: includes the delivery suffix (and `/high` when high-intensity
/// Creative stability applies) when expressive `eleven_v3` spoke, and preserves `<model>/<source>`
/// for `VoiceDelivery::Neutral` untagged and fallback/non-v3 clips.
fn format_voice_profile(
    resolved: &ResolvedVoice,
    model: &str,
    expression: VoiceExpression,
    text: &str,
) -> String {
    if model == ELEVEN_V3_TTS_MODEL
        && (expression.delivery.is_expressive() || has_v3_audio_tags(text))
    {
        let base = format!(
            "{model}/{}/{}",
            resolved.source.key(),
            expression.delivery.as_str()
        );
        if expression
            .intensity
            .is_some_and(|level| level >= HIGH_INTENSITY_PROFILE_THRESHOLD)
        {
            format!("{base}/high")
        } else {
            base
        }
    } else {
        resolved.profile(model)
    }
}

/// The scene change that plays `clip` once on the shared TV screen (never doubled on phones).
pub(crate) fn sound_change(clip: &str) -> SceneChange {
    sound_change_for(clip, Target::Tv)
}

/// The scene change that plays `clip` once on `target`.
fn sound_change_for(clip: &str, target: Target) -> SceneChange {
    SceneChange::Sound {
        media: clip.to_owned(),
        target,
        volume_percent: DEFAULT_VOLUME,
    }
}

/// That `text` is a line a voice takes (rejects blank or tag-only strings before calling TTS).
fn check_text(text: &str) -> Result<(), SpeechError> {
    let mut stripped = String::with_capacity(text.len());
    let mut depth = 0usize;
    for ch in text.chars() {
        match ch {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            _ if depth == 0 => stripped.push(ch),
            _ => {}
        }
    }
    if stripped.trim().is_empty() {
        return Err(SpeechError::TextBlank);
    }
    let characters = text.chars().count();
    if characters > MAXIMUM_QUESTION_CHARACTERS {
        return Err(SpeechError::TextTooLong {
            characters: u64::try_from(characters).unwrap_or(u64::MAX),
            maximum: u64::try_from(MAXIMUM_QUESTION_CHARACTERS).unwrap_or(u64::MAX),
        });
    }
    Ok(())
}
