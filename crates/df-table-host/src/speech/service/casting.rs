//! Persona voice casting, supplier voice catalog caching, and verified NPC voice persistence.

use std::sync::PoisonError;
use std::time::{Duration, Instant};

use df_content::persona::{BriefScope, PublicPersona};
use df_providers::SupplierVoice;
use df_types::saturating_millis;

use super::profile::{VoiceAge, VoiceGender};
use super::voice_picker::{
    ChildVoiceOverrides, VoicePickContext, known_voice_gender, matches_profile_without_catalog,
    pick_distinct_npc_voice, redact_voice_id, target_age_fit, voice_age_fit,
};
use super::{CachedVoiceListing, Speech, VerifiedNpcVoice};
use crate::blocking::run_blocking;
use crate::persona::PersonaError;
use crate::persona::generate::load_persona;
use crate::persona::judge_route::judge_route;
use crate::speech::cast::{ask_cast, cast_facts};
use crate::speech::provider::VoiceListing;
use crate::speech::request::{
    CastAnswerCause, CastRequest, SpeechError, VoiceCast, VoiceCastError,
};
use crate::speech::voices::{
    VoiceBook, change_voice, check_character, claim_voice, replace_voice_if, voices_path,
};
use crate::text::TextRuntime;

/// How long a non-empty supplier voice catalog is cached before re-querying `GET /v1/voices`.
const VOICE_CATALOG_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
/// Brief cache window when a supplier reports it keeps no voice list (`VoiceListing::Unlisted`).
const UNLISTED_VOICE_CATALOG_CACHE_TTL: Duration = Duration::from_secs(60);
/// Upper bound on verified NPC voice entries retained per [`Speech`] instance.
const MAXIMUM_VERIFIED_NPC_VOICES: usize = 4_096;

/// Whether a cast may replace the voice a character has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Replace {
    /// `speech cast`: the character's voice is the judge's choice, whatever it was.
    Yes,
    /// A first line's cast: a voice the character was given meanwhile is kept.
    No,
}

impl Speech {
    /// The voice cast for `character` before their first line, when they have a persona and the
    /// service a text surface: `None` speaks the line in the default voice. A failed cast is
    /// logged (`SPEECH voice_cast_failed`) and never stops the line; it is tried again on the
    /// character's next line.
    pub(super) async fn cast_first_voice(&self, character: &str) -> Option<String> {
        let text = self.text.as_ref()?;
        let _casting = self.casting.lock().await;
        let started = Instant::now();
        let failed = |error: VoiceCastError| {
            self.app.record_line(format!(
                "SPEECH voice_cast_failed character={character} error={} duration_ms={}",
                error.key(),
                saturating_millis(started.elapsed())
            ));
            None
        };
        let book = match self.voice_book().await {
            Ok(book) => book,
            Err(error) => return failed(error.into()),
        };
        // Another line of the character cast their voice while this one waited.
        if let Some(own) = book.voice_of(character) {
            return Some(own.to_owned());
        }
        let persona = match load_persona(&self.app, character).await {
            Ok(persona) => persona,
            Err(PersonaError::UnknownPersona { .. }) => return None,
            Err(cause) => return failed(VoiceCastError::PersonaUnreadable { cause }),
        };
        let public = persona.brief(BriefScope::Listener).public;
        match self
            .cast_locked(text, character, &public, &book, None, Replace::No)
            .await
        {
            Ok(cast) => Some(cast.voice),
            Err(error) => failed(error),
        }
    }

    /// Casts the voice of the character `request` names from their persona, replacing the voice
    /// they have (`speech cast`).
    pub(in crate::speech) async fn cast(
        &self,
        request: CastRequest,
    ) -> Result<VoiceCast, VoiceCastError> {
        check_character(&request.character)?;
        let text = self.text.as_ref().ok_or(VoiceCastError::NoJudge)?;
        let _casting = self.casting.lock().await;
        let persona =
            load_persona(&self.app, &request.character)
                .await
                .map_err(|error| match error {
                    PersonaError::UnknownPersona { .. } => VoiceCastError::NoPersona {
                        character: request.character.clone(),
                    },
                    cause => VoiceCastError::PersonaUnreadable { cause },
                })?;
        let book = self.voice_book().await?;
        let public = persona.brief(BriefScope::Listener).public;
        self.cast_locked(
            text,
            &request.character,
            &public,
            &book,
            request.model.as_deref(),
            Replace::Yes,
        )
        .await
    }

    /// Lists the supplier's voices, asks the judge which fits `public` (preferring one nobody in
    /// `book` speaks in) and writes it as `character`'s voice. The caller holds `casting`.
    async fn cast_locked(
        &self,
        text: &TextRuntime,
        character: &str,
        public: &PublicPersona,
        book: &VoiceBook,
        model: Option<&str>,
        replace: Replace,
    ) -> Result<VoiceCast, VoiceCastError> {
        let started = Instant::now();
        let route = judge_route::<CastAnswerCause>(text, model)?;
        let voices = match self.fetch_voice_listing().await? {
            VoiceListing::Listed(voices) => voices,
            VoiceListing::Unlisted => return Err(VoiceCastError::Unlisted),
        };
        if voices.is_empty() {
            return Err(VoiceCastError::NoVoices);
        }
        let in_use = book.voices_in_use(character);
        let facts = cast_facts(public, &voices, &in_use);
        let choice = ask_cast(&self.app, character, &route, facts, &voices).await?;
        let path = voices_path(&self.app);
        let (owned_character, chosen) = (character.to_owned(), choice.voice.clone());
        let (voice, changed) = match replace {
            Replace::Yes => {
                let changed = run_blocking(
                    move || change_voice(&path, &owned_character, Some(&chosen)),
                    SpeechError::Stopped,
                )
                .await?
                .changed;
                (choice.voice, changed)
            }
            Replace::No => {
                let claimed = run_blocking(
                    move || claim_voice(&path, &owned_character, &chosen),
                    SpeechError::Stopped,
                )
                .await?;
                (claimed.voice, claimed.given)
            }
        };
        let voice_name = voices
            .iter()
            .find(|listed| listed.voice_id() == voice)
            .map_or_else(|| "-".to_owned(), |listed| listed.name().to_owned());
        let reused = in_use.contains(&voice.as_str());
        self.app.record_line(format!(
            "SPEECH voice_cast character={character} voice_name={voice_name:?} reused={reused} \
             changed={changed} duration_ms={}",
            saturating_millis(started.elapsed())
        ));
        Ok(VoiceCast {
            character: character.to_owned(),
            voice,
            voice_name,
            reused,
            why: choice.why,
            changed,
        })
    }

    /// Returns the supplier's voice catalog, reusing an in-memory TTL cache so repeated voice
    /// checks do not fire redundant `GET /v1/voices` requests.
    async fn fetch_voice_listing(&self) -> Result<VoiceListing, SpeechError> {
        {
            let cache = self
                .voice_catalog
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(entry) = cache.as_ref()
                && entry.fetched_at.elapsed() < entry.ttl
            {
                return Ok(entry.listing.clone());
            }
        }
        let listing = self.port.voices().await?;
        let ttl = match &listing {
            VoiceListing::Listed(voices) if !voices.is_empty() => Some(VOICE_CATALOG_CACHE_TTL),
            VoiceListing::Unlisted => Some(UNLISTED_VOICE_CATALOG_CACHE_TTL),
            VoiceListing::Listed(_) => None,
        };
        if let Some(ttl) = ttl {
            let mut cache = self
                .voice_catalog
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *cache = Some(CachedVoiceListing {
                fetched_at: Instant::now(),
                ttl,
                listing: listing.clone(),
            });
        }
        Ok(listing)
    }

    async fn listed_voices(&self) -> (Vec<SupplierVoice>, bool) {
        match self.fetch_voice_listing().await {
            Ok(VoiceListing::Listed(voices)) => {
                let checked = !voices.is_empty();
                (voices, checked)
            }
            Ok(VoiceListing::Unlisted) => (Vec::new(), true),
            Err(_) => (Vec::new(), false),
        }
    }

    fn is_verified_npc_voice(
        &self,
        npc_id: &str,
        voice_id: &str,
        gender: VoiceGender,
        age: VoiceAge,
    ) -> bool {
        let verified = self
            .verified_npc_voices
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        verified.get(npc_id).is_some_and(|entry| {
            entry.voice_id == voice_id && entry.gender == gender && entry.age == age
        })
    }

    fn mark_verified_npc_voice(
        &self,
        npc_id: &str,
        voice_id: &str,
        gender: VoiceGender,
        age: VoiceAge,
    ) {
        let mut verified = self
            .verified_npc_voices
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if verified.len() >= MAXIMUM_VERIFIED_NPC_VOICES && !verified.contains_key(npc_id) {
            verified.clear();
        }
        verified.insert(
            npc_id.to_owned(),
            VerifiedNpcVoice {
                voice_id: voice_id.to_owned(),
                gender,
                age,
            },
        );
    }

    /// Ensures `npc_id` has a dedicated non-narrator voice persisted in `voices.json` matching
    /// `gender` and `age` when specified. Reuses a persisted voice unless known catalog labels
    /// or stock metadata show a gender mismatch or a strictly better age match is available.
    pub(super) async fn ensure_npc_voice(&self, npc_id: &str, gender: VoiceGender, age: VoiceAge) {
        let Ok(book) = self.voice_book().await else {
            return;
        };
        let child_overrides = ChildVoiceOverrides::from_environment();
        if let Some(existing) = book.voice_of(npc_id) {
            if self.is_verified_npc_voice(npc_id, existing, gender, age)
                || matches_profile_without_catalog(existing, gender, age, &child_overrides)
            {
                return;
            }
            self.recast_mismatched_npc_voice(npc_id, existing, gender, age, &child_overrides)
                .await;
            return;
        }
        if self.cast_first_voice(npc_id).await.is_some() {
            return;
        }
        let _casting = self.casting.lock().await;
        let Ok(book) = self.voice_book().await else {
            return;
        };
        if book.voice_of(npc_id).is_some() {
            return;
        }
        let narrator_voice = book.voice_of("narrator").map(str::to_owned);
        let in_use: Vec<String> = book
            .voices_in_use(npc_id)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let (listed, catalog_checked) = self.listed_voices().await;
        let ctx = VoicePickContext {
            narrator_voice: narrator_voice.as_deref(),
            in_use: &in_use,
            listed: &listed,
            book: &book,
            child_overrides: &child_overrides,
        };
        let Some(chosen) = pick_distinct_npc_voice(npc_id, gender, age, &ctx) else {
            return;
        };
        let path = voices_path(&self.app);
        let owned_id = npc_id.to_owned();
        let owned_voice = chosen.clone();
        if let Ok(claimed) = run_blocking(
            move || claim_voice(&path, &owned_id, &owned_voice),
            SpeechError::Stopped,
        )
        .await
        {
            if claimed.given && catalog_checked {
                self.mark_verified_npc_voice(npc_id, &claimed.voice, gender, age);
            }
            self.app.record_line(format!(
                "SPEECH npc_voice_assigned character={npc_id} gender={} voice_id={} age={} \
                 given={}",
                gender.key(),
                redact_voice_id(&claimed.voice),
                age.key(),
                claimed.given
            ));
        }
    }

    async fn recast_mismatched_npc_voice(
        &self,
        npc_id: &str,
        existing: &str,
        gender: VoiceGender,
        age: VoiceAge,
        child_overrides: &ChildVoiceOverrides,
    ) {
        let (listed, catalog_checked) = self.listed_voices().await;
        let gender_mismatches = |voice: &str| {
            gender != VoiceGender::Neutral
                && known_voice_gender(voice, &listed).is_some_and(|actual| actual != gender)
        };
        let target_fit = target_age_fit(gender, age, child_overrides);
        let existing_fit = voice_age_fit(existing, gender, age, &listed, child_overrides);
        if !gender_mismatches(existing) && existing_fit >= target_fit {
            if catalog_checked {
                self.mark_verified_npc_voice(npc_id, existing, gender, age);
            }
            return;
        }
        let _casting = self.casting.lock().await;
        let Ok(book) = self.voice_book().await else {
            return;
        };
        let Some(current) = book.voice_of(npc_id).map(str::to_owned) else {
            return;
        };
        let current_gender_mismatch = gender_mismatches(&current);
        let current_fit = voice_age_fit(&current, gender, age, &listed, child_overrides);
        if !current_gender_mismatch && current_fit >= target_fit {
            if catalog_checked {
                self.mark_verified_npc_voice(npc_id, &current, gender, age);
            }
            return;
        }
        let narrator_voice = book.voice_of("narrator").map(str::to_owned);
        let in_use: Vec<String> = book
            .voices_in_use(npc_id)
            .into_iter()
            .map(str::to_owned)
            .collect();
        let ctx = VoicePickContext {
            narrator_voice: narrator_voice.as_deref(),
            in_use: &in_use,
            listed: &listed,
            book: &book,
            child_overrides,
        };
        let Some(chosen) = pick_distinct_npc_voice(npc_id, gender, age, &ctx) else {
            if catalog_checked && !current_gender_mismatch {
                self.mark_verified_npc_voice(npc_id, &current, gender, age);
            }
            return;
        };
        let chosen_fit = voice_age_fit(&chosen, gender, age, &listed, child_overrides);
        if chosen == current || (!current_gender_mismatch && chosen_fit <= current_fit) {
            if catalog_checked {
                self.mark_verified_npc_voice(npc_id, &current, gender, age);
            }
            return;
        }
        let path = voices_path(&self.app);
        let owned_id = npc_id.to_owned();
        let owned_voice = chosen.clone();
        if let Ok(claimed) = run_blocking(
            move || replace_voice_if(&path, &owned_id, &current, &owned_voice),
            SpeechError::Stopped,
        )
        .await
        {
            if claimed.given && catalog_checked {
                self.mark_verified_npc_voice(npc_id, &claimed.voice, gender, age);
            }
            self.app.record_line(format!(
                "SPEECH npc_voice_assigned character={npc_id} gender={} voice_id={} age={} \
                 given={}",
                gender.key(),
                redact_voice_id(&claimed.voice),
                age.key(),
                claimed.given
            ));
        }
    }
}
