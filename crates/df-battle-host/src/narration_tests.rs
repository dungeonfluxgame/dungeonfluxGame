//! The DM's narration: the moments it picks from the feed, the check of the model's answer, and
//! the line written and voiced through fake text and speech ports, kept, held and shown.
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use df_battle_script::BattleSnapshot;
use df_table_host::speech::SpeechPort;
use df_table_host::speech::provider::{
    ClipFormat, PortFuture, PortStatus, STT_MODEL, Synthesis, SynthesisCall, TTS_MODEL,
    Transcription, TranscriptionCall, VoiceListing,
};
use df_table_host::speech::request::{MissingSetting, SpeechError};

use crate::dice::DicePoll;
use crate::narration::{
    Ask, CAPTION_BEAT_MS, FeedWatch, LineRefused, Moment, NarratedLine, NarratedText, Narration,
    NarrationFuture, NarrationManifest, NarrationState, NarrationText, Skip, most_lines,
    output_schema, read_line,
};

fn snapshot(feed: Value, hp: [i64; 2], winner: Option<&str>) -> BattleSnapshot {
    let creature = |id: &str, name: &str, side: &str, hp: i64| {
        json!({
            "entity": format!("{id}v1"),
            "components": {
                "Combatant": { "id": id, "name": name, "side": side, "kind": "x", "level": 1,
                    "size": "medium" },
                "Position": { "col": 1, "row": 1 },
                "Health": { "hp": hp, "max": 20, "temp": 0 },
            }
        })
    };
    serde_json::from_value(json!({
        "grid": { "cols": 4, "rows": 4, "blocked": [] },
        "combatants": [
            creature("hero-1", "Maren", "heroes", hp[0]),
            creature("goblin-1", "Goblin", "enemies", hp[1]),
        ],
        "turn": { "round": 2 },
        "state": winner.map(|winner| json!({ "phase": "ended", "winner": winner })),
        "feed": feed,
        "reload": { "count": 0, "error": null },
        "script_error": null,
    }))
    .expect("a snapshot")
}

fn event(seq: u64, name: &str, payload: Value) -> Value {
    json!({ "seq": seq, "name": name, "payload": payload })
}

fn damage(seq: u64, target: &str, total: i64, after: i64, critical: bool) -> Value {
    event(
        seq,
        "damage",
        json!({ "source": "hero-1", "target": target, "total": total, "hp_before": after + total,
            "hp_after": after, "critical": critical, "parts": [] }),
    )
}

#[test]
fn the_narrator_picks_each_tick_s_most_telling_moment_from_the_feed() {
    let mut watch = FeedWatch::default();
    let moved = event(1, "move", json!({ "mover": "hero-1", "path": [] }));
    let first = watch
        .note(&snapshot(json!([moved.clone()]), [20, 20], None))
        .expect("the battle's start");
    assert_eq!(first.moment, Moment::BattleStart);
    assert_eq!(first.known, ["hero-1", "goblin-1"]);
    assert!(
        watch
            .note(&snapshot(json!([moved.clone()]), [20, 20], None))
            .is_none(),
        "nothing new, nothing said"
    );
    let grazed = damage(2, "goblin-1", 2, 18, false);
    assert!(
        watch
            .note(&snapshot(
                json!([moved.clone(), grazed.clone()]),
                [20, 18],
                None
            ))
            .is_none(),
        "a small hit is not a moment"
    );
    let big = damage(3, "goblin-1", 7, 11, false);
    let ask = watch
        .note(&snapshot(
            json!([grazed.clone(), big.clone()]),
            [20, 11],
            None,
        ))
        .expect("a big hit");
    assert_eq!(ask.moment, Moment::BigHit);
    assert_eq!(ask.known, ["hero-1", "goblin-1"], "the two in the events");
    let critical = damage(4, "goblin-1", 4, 7, true);
    let ask = watch
        .note(&snapshot(json!([critical.clone()]), [20, 7], None))
        .expect("a critical");
    assert_eq!(ask.moment, Moment::Critical);
    let downed = damage(5, "hero-1", 9, 0, false);
    let ask = watch
        .note(&snapshot(json!([downed]), [0, 7], None))
        .expect("a fall");
    assert_eq!(ask.moment, Moment::Down);
    let killed = damage(6, "goblin-1", 9, 0, true);
    let died = event(7, "died", json!({ "who": "goblin-1", "reason": "damage" }));
    let ask = watch
        .note(&snapshot(
            json!([killed.clone(), died.clone()]),
            [0, 0],
            None,
        ))
        .expect("a kill");
    assert_eq!(
        ask.moment,
        Moment::Kill,
        "a kill outranks its critical and its fall"
    );
    let says = ask.facts["events"][1]["says"].as_str().expect("worded");
    assert_eq!(says, "Goblin dies", "the rules' own words, with names");
    let end = event(8, "turn_start", json!({ "who": "hero-1" }));
    let ask = watch
        .note(&snapshot(
            json!([died.clone(), end.clone()]),
            [0, 0],
            Some("heroes"),
        ))
        .expect("the end");
    assert_eq!(ask.moment, Moment::BattleEnd);
    assert_eq!(ask.facts["winner"], "heroes");
    let after = event(9, "turn_start", json!({ "who": "hero-1" }));
    assert!(
        watch
            .note(&snapshot(json!([end, after]), [0, 0], Some("heroes")))
            .is_none(),
        "the end is narrated once"
    );
}

#[test]
fn the_model_s_answer_is_a_line_naming_only_creatures_it_was_given() {
    let known = vec!["hero-1".to_owned(), "goblin-1".to_owned()];
    assert_eq!(
        read_line(
            &json!({ "line": " Maren's blade bites deep. ", "speaks_of": ["hero-1"] }),
            &known
        ),
        Ok(NarratedText {
            line: "Maren's blade bites deep.".to_owned(),
            speaks_of: vec!["hero-1".to_owned()],
        })
    );
    assert_eq!(
        read_line(
            &json!({ "line": "Zarg falls.", "speaks_of": ["zarg"] }),
            &known
        ),
        Err(LineRefused::UnknownCreature("zarg".to_owned()))
    );
    assert_eq!(
        read_line(&json!({ "line": "  ", "speaks_of": [] }), &known),
        Err(LineRefused::Blank)
    );
    assert_eq!(
        read_line(&json!({ "line": 3, "speaks_of": [] }), &known),
        Err(LineRefused::Shape)
    );
    let schema = output_schema(&known);
    assert_eq!(schema["additionalProperties"], false);
    assert_eq!(
        schema["properties"]["speaks_of"]["items"]["enum"],
        json!(known)
    );
    assert_eq!(most_lines(None), 40);
    assert_eq!(most_lines(Some("3")), 3);
    assert_eq!(most_lines(Some("many")), 40);
}

/// Answers every ask with `answer` after `delay`, read as the text surface reads it.
struct FakeText {
    answer: Value,
    delay: Duration,
    asked: AtomicUsize,
}

impl NarrationText for FakeText {
    fn write<'a>(&'a self, ask: &'a Ask) -> NarrationFuture<'a, Result<NarratedText, String>> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move {
            tokio::time::sleep(self.delay).await;
            read_line(&self.answer, &ask.known).map_err(|refused| refused.to_string())
        })
    }
}

/// Voices any text after `delay` as `bytes` bytes of MP3, and keeps what it was asked.
struct FakeSpeech {
    delay: Duration,
    bytes: usize,
    calls: Mutex<Vec<SynthesisCall>>,
}

impl SpeechPort for FakeSpeech {
    fn status(&self) -> PortStatus {
        PortStatus {
            configured: true,
            missing: None,
            tts_model: TTS_MODEL,
            stt_model: STT_MODEL,
        }
    }

    fn synthesize(&self, call: SynthesisCall) -> PortFuture<'_, Result<Synthesis, SpeechError>> {
        self.calls
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(call);
        Box::pin(async move {
            tokio::time::sleep(self.delay).await;
            Ok(Synthesis {
                audio: vec![0xff; self.bytes],
                format: ClipFormat::Mp3,
            })
        })
    }

    fn transcribe(
        &self,
        _: TranscriptionCall,
    ) -> PortFuture<'_, Result<Transcription, SpeechError>> {
        Box::pin(async {
            Err(SpeechError::NotConfigured {
                missing: MissingSetting::SpeechKey,
            })
        })
    }

    fn voices(&self) -> PortFuture<'_, Result<VoiceListing, SpeechError>> {
        Box::pin(async { Ok(VoiceListing::Unlisted) })
    }
}

fn narration(text: &Arc<FakeText>, speech: &Arc<FakeSpeech>, cache: &std::path::Path) -> Narration {
    Narration::new(
        Arc::clone(text) as Arc<dyn NarrationText>,
        Arc::clone(speech) as Arc<dyn SpeechPort>,
        NarrationManifest {
            version: 1,
            voice_name: "narrator".to_owned(),
            voice: "voice-id".to_owned(),
        },
        cache.to_path_buf(),
        40,
    )
}

fn big_hit_ask() -> Ask {
    let mut watch = FeedWatch::default();
    watch
        .note(&snapshot(
            json!([damage(1, "goblin-1", 9, 11, false)]),
            [20, 11],
            None,
        ))
        .expect("an ask")
}

#[tokio::test]
async fn a_line_is_written_voiced_in_the_narrator_s_voice_kept_and_held_for_its_clip() {
    let cache = tempfile::tempdir().expect("a folder");
    let text = Arc::new(FakeText {
        answer: json!({ "line": "Maren's blade bites deep.", "speaks_of": ["hero-1"] }),
        delay: Duration::from_millis(120),
        asked: AtomicUsize::new(0),
    });
    let speech = Arc::new(FakeSpeech {
        delay: Duration::from_millis(80),
        bytes: 8_000,
        calls: Mutex::new(Vec::new()),
    });
    let narrator = narration(&text, &speech, cache.path());
    let ask = big_hit_ask();
    let voiced = narrator.voice_line(&ask).await.expect("a voiced line");
    assert_eq!(voiced.text, "Maren's blade bites deep.");
    assert!((120..1_000).contains(&voiced.text_ms), "{}", voiced.text_ms);
    assert!(
        (80..1_000).contains(&voiced.voice_ms),
        "{}",
        voiced.voice_ms
    );
    assert_eq!(voiced.duration_ms, 2_000, "8000 bytes of 32 kb/s MP3");
    assert_eq!(voiced.characters, 25);
    assert!(voiced.clip.ends_with(".mp3"));
    assert!(
        cache.path().join(&voiced.clip).is_file(),
        "the clip is kept"
    );
    assert_eq!(
        narrator.clip_path(&voiced.clip),
        Some(cache.path().join(&voiced.clip))
    );
    assert_eq!(narrator.clip_path("../secret.mp3"), None);
    assert_eq!(narrator.clip_path("abc.mp3"), None);
    {
        let calls = speech.calls.lock().expect("the calls");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].voice, "voice-id", "the manifest's voice");
    }

    // The same words in the same voice play the kept clip: nothing is voiced again.
    let again = narrator.voice_line(&ask).await.expect("the kept line");
    assert_eq!(again.clip, voiced.clip);
    assert_eq!(again.characters, 0);
    assert_eq!(again.duration_ms, 2_000);
    assert_eq!(speech.calls.lock().expect("the calls").len(), 1);

    // The ticks wait for the line's writing, then for its clip and a beat; the page sees it
    // while its caption lasts.
    let mut state = NarrationState::default();
    let start = std::time::Instant::now();
    let snapshot = snapshot(json!([damage(1, "goblin-1", 9, 11, false)]), [20, 11], None);
    let (number, _) = state
        .ask(&snapshot, 40, Duration::from_secs(8), start)
        .expect("a moment")
        .expect("under the limit");
    assert_eq!(state.poll(start + Duration::from_secs(7)), DicePoll::Held);
    let line = NarratedLine {
        number,
        moment: ask.moment,
        seq: ask.seq,
        text: voiced.text.clone(),
        voice: "narrator".to_owned(),
        clip: voiced.clip.clone(),
        duration_ms: voiced.duration_ms,
    };
    let ready = start + Duration::from_millis(200);
    assert!(state.voiced(line.clone(), ready));
    let playing = ready + Duration::from_millis(2_000 + u64::from(CAPTION_BEAT_MS) - 1);
    assert_eq!(state.poll(playing), DicePoll::Held);
    let view = state.view(playing).expect("shown");
    assert_eq!(view.caption_ms, 2_000 + CAPTION_BEAT_MS);
    assert_eq!(view.address, format!("/battle/narration/{}", voiced.clip));
    let over = playing + Duration::from_millis(1);
    assert_eq!(state.poll(over), DicePoll::Resumed);
    assert!(state.view(over).is_none());

    // A line voiced after the battle began again is stale.
    state.clear();
    assert!(!state.voiced(line, over));
}

#[tokio::test]
async fn a_line_not_ready_in_time_or_refused_is_skipped_and_the_limit_holds() {
    let cache = tempfile::tempdir().expect("a folder");
    let slow = Arc::new(FakeText {
        answer: json!({ "line": "Too late.", "speaks_of": [] }),
        delay: Duration::from_millis(400),
        asked: AtomicUsize::new(0),
    });
    let speech = Arc::new(FakeSpeech {
        delay: Duration::from_millis(1),
        bytes: 400,
        calls: Mutex::new(Vec::new()),
    });
    let narrator =
        narration(&slow, &speech, cache.path()).with_deadline(Duration::from_millis(100));
    assert_eq!(
        narrator.voice_line(&big_hit_ask()).await,
        Err(Skip::Deadline)
    );
    let wrong = Arc::new(FakeText {
        answer: json!({ "line": "Zarg falls.", "speaks_of": ["zarg"] }),
        delay: Duration::from_millis(1),
        asked: AtomicUsize::new(0),
    });
    let narrator = narration(&wrong, &speech, cache.path());
    let skipped = narrator.voice_line(&big_hit_ask()).await;
    assert!(matches!(skipped, Err(Skip::Text(_))), "{skipped:?}");
    assert!(
        speech.calls.lock().expect("the calls").is_empty(),
        "nothing voiced"
    );

    let mut state = NarrationState::default();
    let now = std::time::Instant::now();
    let first = snapshot(json!([damage(1, "goblin-1", 9, 11, false)]), [20, 11], None);
    let (number, _) = state
        .ask(&first, 1, Duration::from_secs(8), now)
        .expect("a moment")
        .expect("the one line");
    state.skipped(number);
    assert_eq!(
        state.poll(now),
        DicePoll::Free,
        "a skipped line holds nothing"
    );
    let second = snapshot(json!([damage(2, "goblin-1", 9, 2, false)]), [20, 2], None);
    assert_eq!(
        state.ask(&second, 1, Duration::from_secs(8), now),
        Some(Err(Moment::BigHit)),
        "over the battle's limit"
    );
}

#[test]
fn clip_ms_caps_extreme_headers_and_narration_state_saturates_instead_of_panicking() {
    // WAV header with tiny byte_rate=1 would overflow/produce huge ms without MAX_CLIP_MS cap.
    let mut wav = vec![0u8; 2_044];
    wav[28..32].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(
        crate::narration::clip_ms(&wav, ClipFormat::Wav),
        crate::narration::MAX_CLIP_MS
    );

    // Extreme NarratedLine duration_ms (u32::MAX) must saturate cleanly in voiced() and view().
    let mut state = NarrationState::default();
    let now = std::time::Instant::now();
    let snap = snapshot(json!([damage(1, "goblin-1", 9, 11, false)]), [20, 11], None);
    let (number, _) = state
        .ask(&snap, 4, Duration::from_secs(8), now)
        .expect("moment")
        .expect("under limit");
    let extreme = NarratedLine {
        number,
        moment: Moment::BigHit,
        seq: 1,
        text: "A thunderous blow.".to_owned(),
        voice: "narrator".to_owned(),
        clip: "clip.wav".to_owned(),
        duration_ms: u32::MAX,
    };
    assert!(state.voiced(extreme, now));
    let view = state.view(now).expect("view active");
    assert_eq!(view.caption_ms, u32::MAX);
}

#[tokio::test]
async fn battle_narration_bills_llm_and_tts_into_spend_ledger_and_enforces_drained_pool() {
    use df_commerce::margin::ModelKind;
    use df_table_host::text::TextCallBilling;

    use crate::spend::{BattlePoolBudget, BattleSpendLedger};

    struct MeteredFakeText {
        calls: Mutex<usize>,
    }
    impl NarrationText for MeteredFakeText {
        fn write<'a>(&'a self, _ask: &'a Ask) -> NarrationFuture<'a, Result<NarratedText, String>> {
            Box::pin(async {
                *self.calls.lock().unwrap() += 1;
                Ok(NarratedText {
                    line: "Steel rings across the nave!".to_owned(),
                    speaks_of: vec!["fighter-1".to_owned()],
                })
            })
        }

        fn estimate_supplier_micro_usd(&self, _ask: &Ask) -> u64 {
            10_000
        }

        fn write_metered<'a>(
            &'a self,
            ask: &'a Ask,
        ) -> NarrationFuture<'a, (Result<NarratedText, String>, TextCallBilling)> {
            Box::pin(async move {
                let res = self.write(ask).await;
                (
                    res,
                    TextCallBilling {
                        provider: "responses".to_owned(),
                        model: "gpt-6-luna".to_owned(),
                        supplier_micro_usd: 15_000,
                        billable: true,
                    },
                )
            })
        }
    }

    let cache = tempfile::tempdir().expect("cache dir");
    let text = Arc::new(MeteredFakeText {
        calls: Mutex::new(0),
    });
    let speech = Arc::new(FakeSpeech {
        delay: Duration::ZERO,
        bytes: 4_000,
        calls: Mutex::new(Vec::new()),
    });
    let ledger = Arc::new(BattleSpendLedger::new());
    ledger.update_pool_budget(
        "church",
        BattlePoolBudget {
            enforced: true,
            available_micro_usd: 500_000,
            profit_margin_bps: Some(2_000),
            synced_through_id: None,
        },
    );
    let narrator = Narration::new(
        Arc::clone(&text) as Arc<dyn NarrationText>,
        Arc::clone(&speech) as Arc<dyn SpeechPort>,
        NarrationManifest {
            version: 1,
            voice_name: "narrator".to_owned(),
            voice: "voice-1".to_owned(),
        },
        cache.path().to_path_buf(),
        4,
    )
    .with_spend_ledger(Arc::clone(&ledger));

    let voiced = narrator
        .voice_line_for_level("church", &big_hit_ask())
        .await
        .expect("voiced");
    assert_eq!(voiced.text, "Steel rings across the nave!");

    let spend = ledger.records_for_level("church");
    assert_eq!(spend.records.len(), 2, "must record both text LLM and TTS");
    assert_eq!(spend.records[0].kind, ModelKind::Text);
    assert_eq!(spend.records[0].supplier_micro_usd, 15_000);
    assert_eq!(spend.records[0].billed_micro_usd, 18_000);
    assert_eq!(spend.records[1].kind, ModelKind::Tts);
    let expected_tts = u64::try_from(voiced.text.chars().count()).unwrap()
        * df_commerce::margin::DEFAULT_TTS_MICRO_USD_PER_CHAR;
    assert_eq!(spend.records[1].supplier_micro_usd, expected_tts);
    assert_eq!(spend.pending_count, 0);

    // Drained pool blocks BEFORE hitting LLM or TTS.
    ledger.update_pool_budget(
        "church",
        BattlePoolBudget {
            enforced: true,
            available_micro_usd: 0,
            profit_margin_bps: Some(2_000),
            synced_through_id: Some(spend.records[1].id),
        },
    );
    let calls_before = *text.calls.lock().unwrap();
    let speech_before = speech.calls.lock().unwrap().len();
    let refused = narrator
        .voice_line_for_level("church", &big_hit_ask())
        .await
        .expect_err("drained pool must block narration");
    assert!(matches!(refused, Skip::Text(_)));
    assert_eq!(*text.calls.lock().unwrap(), calls_before);
    assert_eq!(speech.calls.lock().unwrap().len(), speech_before);
}
