//! Speech-to-text transcription and scene key-term biasing.

use std::sync::Arc;
use std::time::Instant;

use df_playground::limits::{MAXIMUM_CAPTURE_MS, MINIMUM_CAPTURE_MS};
use df_types::saturating_millis;

use super::{Speech, SpeechVerb};
use crate::persona::summaries_of;
use crate::shown_scene::shown_cast;
use crate::speech::limits::{
    AUDIO_BYTES_PER_MS, MAXIMUM_KEY_TERM_CHARACTERS, MAXIMUM_KEY_TERM_WORDS, MAXIMUM_KEY_TERMS,
};
use crate::speech::provider::TranscriptionCall;
use crate::speech::request::{
    QueryCause, SpeechError, SpeechFeature, SpeechProviderCause, Transcript,
};

struct FallbackSceneTerms {
    terms: Vec<String>,
    has_atlas_place: bool,
}

impl Speech {
    /// The names the shown scene gives to bias recognition: persona display names from the shown
    /// layout merged with in-memory seated hero names, active room NPCs, and current place name.
    /// When the SAM3 layout is not ready yet (`no_layout`), falls back to those in-memory names
    /// directly. Recognition is biased toward them; nothing is matched against them.
    async fn scene_terms(&self) -> Vec<String> {
        let fallback = self.collect_fallback_scene_terms().await;
        let cast = match shown_cast(&self.app).await {
            Ok(cast) => cast,
            Err(error) => {
                let terms = dedup_valid_key_terms(fallback.terms);
                if !terms.is_empty() {
                    self.app.record_line(format!(
                        "SPEECH key_terms_fallback cause={} terms={}",
                        error.key(),
                        terms.len()
                    ));
                    return terms;
                }
                self.app.record_line(format!(
                    "SPEECH key_terms_unavailable error={}",
                    error.key()
                ));
                return Vec::new();
            }
        };
        let names = cast.layout.names().into_iter().map(str::to_owned).collect();
        let mut terms: Vec<String> = summaries_of(&self.app, names)
            .await
            .into_iter()
            .map(|summary| summary.display_name)
            .collect();
        terms.extend(fallback.terms);
        if !(fallback.has_atlas_place && is_internal_fixture_name(&cast.fixture.name)) {
            terms.push(cast.fixture.name);
        }
        dedup_valid_key_terms(terms)
    }

    /// Collects seated hero names, active room NPCs, and the current place name from in-memory
    /// session state (`Book`, `WorldAtlas`, `live-state`, and scene story progress).
    async fn collect_fallback_scene_terms(&self) -> FallbackSceneTerms {
        let mut terms = Vec::new();
        let mut has_atlas_place = false;
        if let Ok(mut open) = self.app.seats().open().await {
            let books = open.books();
            let mut records = books.records().to_vec();
            records.sort_by_key(|record| record.seat);
            for record in &records {
                let hero_name = record
                    .hero
                    .and_then(|hero_id| books.hero(hero_id))
                    .map(|hero| hero.name.as_str())
                    .unwrap_or(record.name.as_str());
                let trimmed = hero_name.trim();
                if !trimmed.is_empty() {
                    terms.push(trimmed.to_owned());
                }
            }
        }
        if let Some(atlas) = self.app.narrative().atlas_snapshot()
            && let Some(node) = atlas.current_node()
        {
            for npc in &node.npcs {
                let trimmed = npc.name.trim();
                if !trimmed.is_empty() {
                    terms.push(trimmed.to_owned());
                }
            }
            if let Some(room) = &node.room_state {
                for occupant in &room.occupants {
                    let trimmed = occupant.name.trim();
                    if !trimmed.is_empty() {
                        terms.push(trimmed.to_owned());
                    }
                }
            }
            let place = node.name.trim();
            if !place.is_empty() {
                has_atlas_place = true;
                terms.push(place.to_owned());
            }
        }
        let app_for_checkpoint = Arc::clone(&self.app);
        if let Ok(Some(checkpoint)) = tokio::task::spawn_blocking(move || {
            crate::seat::live_state::load_checkpoint(&app_for_checkpoint)
        })
        .await
        {
            for npc in &checkpoint.scene_npcs {
                let trimmed = npc.name.trim();
                if !trimmed.is_empty() {
                    terms.push(trimmed.to_owned());
                }
            }
            let place = checkpoint.current_location.trim();
            if !place.is_empty() {
                if !is_internal_fixture_name(place) {
                    has_atlas_place = true;
                }
                terms.push(place.to_owned());
            }
        }
        if let df_playground::overlay::Edit::Set(mark) =
            self.app.playground().snapshot().scene.story
            && let Some(place) = mark.progress.and_then(|progress| progress.title)
        {
            let trimmed = place.trim();
            if !trimmed.is_empty() {
                terms.push(trimmed.to_owned());
            }
        }
        FallbackSceneTerms {
            terms,
            has_atlas_place,
        }
    }

    /// Transcribes `pcm` (16 kHz mono signed 16-bit little-endian), biased toward `terms`, or
    /// toward the shown scene's names when none are given. The recording and the transcript live
    /// only in this call. Refused `disabled` while the playground's STT switch is off: it is the
    /// one gate of every paid transcription (a seat's own voice switch is checked in front of it).
    pub async fn transcribe(
        &self,
        pcm: Vec<u8>,
        terms: Vec<String>,
    ) -> Result<Transcript, SpeechError> {
        self.require_on(SpeechFeature::Stt)?;
        let audio_ms = check_audio(&pcm)?;
        if let Some(cause) = terms.iter().find_map(|term| key_term_problem(term)) {
            return Err(SpeechError::InvalidTerms { cause });
        }
        if terms.len() > MAXIMUM_KEY_TERMS {
            return Err(SpeechError::InvalidTerms {
                cause: QueryCause::TooManyTerms,
            });
        }
        self.check_configured()?;
        let stt_supplier = df_commerce::margin::stt_supplier_micro_usd(
            audio_ms,
            df_commerce::margin::DEFAULT_STT_MICRO_USD_PER_SECOND,
        );
        let pool_reservation = match self.app.spend().reserve_pool(stt_supplier) {
            Ok(reservation) => reservation,
            Err(refusal) => {
                let (balance_micro_usd, required_micro_usd) = match refusal {
                    crate::spend::SpendRefusal::InsufficientPool {
                        balance_micro_usd,
                        required_micro_usd,
                    } => (balance_micro_usd, required_micro_usd),
                    crate::spend::SpendRefusal::InvalidMargin(_) => (0, stt_supplier),
                };
                self.app.record_line_and_echo(format!(
                    "SPEND refused kind=stt audio_ms={audio_ms} reason={refusal:?}"
                ));
                return Err(SpeechError::BudgetExceeded {
                    spent_micro_dollars: 0,
                    budget_micro_dollars: balance_micro_usd,
                    requested_micro_dollars: required_micro_usd,
                });
            }
        };
        let key_terms = if terms.is_empty() {
            self.scene_terms().await
        } else {
            terms
        };
        let terms_used = key_terms.len();
        let started = Instant::now();
        let heard = self
            .port
            .transcribe(TranscriptionCall { pcm, key_terms })
            .await;
        let duration_ms = saturating_millis(started.elapsed());
        match heard {
            Ok(heard) => {
                let port_status = self.port.status();
                let (entry, balance) = pool_reservation.commit(crate::spend::SpendCharge {
                    kind: df_commerce::margin::ModelKind::Stt,
                    provider: "speech".to_owned(),
                    model: port_status.stt_model.to_owned(),
                    supplier_micro_usd: stt_supplier,
                    seat: None,
                });
                self.app
                    .record_line_and_echo(crate::spend::format_spend_audit_line(&entry, balance));
                self.app.record_line(format!(
                    "SPEECH transcribed audio_ms={audio_ms} duration_ms={duration_ms} words={} \
                     terms={terms_used}",
                    heard.words
                ));
                Ok(Transcript {
                    text: heard.text,
                    language: heard.language,
                    audio_ms,
                    duration_ms,
                })
            }
            Err(error) => {
                if matches!(
                    error,
                    SpeechError::Provider {
                        cause: SpeechProviderCause::Deadline | SpeechProviderCause::Unusable,
                    }
                ) {
                    let port_status = self.port.status();
                    let (entry, balance) = pool_reservation.commit(crate::spend::SpendCharge {
                        kind: df_commerce::margin::ModelKind::Stt,
                        provider: "speech".to_owned(),
                        model: port_status.stt_model.to_owned(),
                        supplier_micro_usd: stt_supplier,
                        seat: None,
                    });
                    self.app
                        .record_line_and_echo(crate::spend::format_spend_audit_line(
                            &entry, balance,
                        ));
                } else {
                    pool_reservation.release();
                }
                self.record_failure(SpeechVerb::Transcribe, &error, duration_ms);
                Err(error)
            }
        }
    }
}

/// The length of `pcm` in whole milliseconds, or why it is not a recording the supplier takes.
fn check_audio(pcm: &[u8]) -> Result<u64, SpeechError> {
    if pcm.is_empty() {
        return Err(SpeechError::AudioEmpty);
    }
    if !pcm.len().is_multiple_of(2) {
        return Err(SpeechError::AudioMisaligned);
    }
    let audio_ms = u64::try_from(pcm.len() / AUDIO_BYTES_PER_MS).unwrap_or(u64::MAX);
    if audio_ms < MINIMUM_CAPTURE_MS {
        return Err(SpeechError::AudioTooShort {
            audio_ms,
            minimum_ms: MINIMUM_CAPTURE_MS,
        });
    }
    // Compared in bytes, so audio even a sample over the limit is refused here and not by the
    // supplier's exact-length check.
    let maximum_bytes =
        usize::try_from(MAXIMUM_CAPTURE_MS).unwrap_or(usize::MAX) * AUDIO_BYTES_PER_MS;
    if pcm.len() > maximum_bytes {
        return Err(SpeechError::AudioTooLong {
            audio_ms,
            maximum_ms: MAXIMUM_CAPTURE_MS,
        });
    }
    Ok(audio_ms)
}

fn is_internal_fixture_name(name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.contains('_')
        || trimmed.ends_with(".json")
        || trimmed.eq_ignore_ascii_case(crate::seat::lobby::LOBBY_FIXTURE)
        || trimmed.eq_ignore_ascii_case("The painter's day")
}

/// Keeps valid supplier key terms in first-seen order, deduplicated case-insensitively and capped
/// at [`MAXIMUM_KEY_TERMS`].
fn dedup_valid_key_terms(terms: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    let mut seen_lower: Vec<String> = Vec::new();
    for term in terms {
        let trimmed = term.trim();
        if key_term_problem(trimmed).is_some() {
            continue;
        }
        let lowered = trimmed.to_lowercase();
        if !seen_lower.iter().any(|existing| existing == &lowered) {
            seen_lower.push(lowered);
            kept.push(trimmed.to_owned());
        }
    }
    kept.truncate(MAXIMUM_KEY_TERMS);
    kept
}

/// What is wrong with `term` as a key term, or `None` when it is one the supplier takes.
fn key_term_problem(term: &str) -> Option<QueryCause> {
    let bad_character =
        |c: char| c.is_control() || matches!(c, '<' | '>' | '{' | '}' | '[' | ']' | '\\');
    if term.trim().is_empty() {
        Some(QueryCause::BlankTerm)
    } else if term.chars().count() > MAXIMUM_KEY_TERM_CHARACTERS {
        Some(QueryCause::LongTerm)
    } else if term.split_whitespace().count() > MAXIMUM_KEY_TERM_WORDS {
        Some(QueryCause::WordyTerm)
    } else if term.chars().any(bad_character) {
        Some(QueryCause::InvalidTermCharacters)
    } else {
        None
    }
}
