use std::sync::{Mutex, PoisonError};

use tempfile::TempDir;

use df_commerce::margin::{FINCEN_CLOSED_LOOP_MAX_MICRO_USD, ModelKind};

use super::persist::{PersistQueue, load_pool};
use super::types::resolve_enforced;
use super::*;

#[test]
fn defaults_to_twenty_percent_margin_and_persists_dynamic_updates() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(SESSION_POOL_FILE_NAME);
    let ledger = SessionSpendLedger::open(path.clone());
    assert_eq!(ledger.profit_margin_bps(), 2_000);
    assert_eq!(ledger.enforced(), default_enforced());

    // Dynamic update to 35% (3500 bps) immediately affects next call.
    assert_eq!(ledger.set_profit_margin_bps(3_500), Ok(2_000));
    let (entry, _) = ledger.record_call(SpendCharge {
        kind: ModelKind::Image,
        provider: "openai".into(),
        model: "gpt-image-2.5".into(),
        supplier_micro_usd: 40_000,
        seat: Some("seat-1".into()),
    });
    assert_eq!(entry.margin_bps, 3_500);
    assert_eq!(entry.margin_micro_usd, 14_000);
    assert_eq!(entry.billed_micro_usd, 54_000);

    // Reject out-of-range margin.
    assert!(ledger.set_profit_margin_bps(10_001).is_err());
    assert_eq!(ledger.profit_margin_bps(), 3_500);

    // Persists across reload.
    let reloaded = SessionSpendLedger::open(path);
    assert_eq!(reloaded.profit_margin_bps(), 3_500);
    assert_eq!(reloaded.snapshot().total_billed_micro_usd, 54_000);
    assert_eq!(reloaded.snapshot().entries.len(), 1);
}

#[test]
fn multi_player_contributions_deduct_from_accounts_and_recover_exhausted_pool() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(SESSION_POOL_FILE_NAME);
    let ledger = SessionSpendLedger::open(path);
    ledger.set_enforced(true);

    // Seed 3 players' account balances ($10 each = 10_000_000 micro-USD).
    ledger.set_account_balance("seat-1", 10_000_000);
    ledger.set_account_balance("seat-2", 10_000_000);
    ledger.set_account_balance("seat-3", 10_000_000);

    // Pool starts empty -> enforced check refuses paid call.
    assert!(matches!(
        ledger.check_pool(40_000),
        Err(SpendRefusal::InsufficientPool {
            balance_micro_usd: 0,
            required_micro_usd: 48_000,
        })
    ));

    // Seat 1 (Host) adds $0.05 (5 cents = 50_000 micro-USD) -> covers 48_000 billed!
    let snap1 = ledger.contribute("seat-1", 5).expect("seat 1 topup");
    assert_eq!(snap1.pool_balance_micro_usd, 50_000);
    assert_eq!(ledger.account_balance("seat-1"), Some(9_950_000));
    assert!(ledger.check_pool(40_000).is_ok());

    // Charge the image call -> pool drops to 2_000 micro-USD.
    let (entry, bal) = ledger.record_call(SpendCharge {
        kind: ModelKind::Image,
        provider: "openai".into(),
        model: "gpt-image-2.5".into(),
        supplier_micro_usd: 40_000,
        seat: Some("seat-1".into()),
    });
    assert_eq!(entry.billed_micro_usd, 48_000);
    assert_eq!(bal, 2_000);

    // Next call refused again because 2_000 < 48_000.
    assert!(ledger.check_pool(40_000).is_err());

    // Seat 2 (non-host player) and Seat 3 (non-host player) contribute $5 each!
    ledger.contribute("seat-2", 500).expect("seat 2 topup");
    let snap3 = ledger.contribute("seat-3", 500).expect("seat 3 topup");
    assert_eq!(snap3.pool_balance_micro_usd, 10_002_000);
    assert_eq!(snap3.total_contributed_micro_usd, 10_050_000);
    assert_eq!(ledger.account_balance("seat-2"), Some(5_000_000));
    assert_eq!(ledger.account_balance("seat-3"), Some(5_000_000));
    assert_eq!(snap3.contributions.get("seat-1"), Some(&50_000));
    assert_eq!(snap3.contributions.get("seat-2"), Some(&5_000_000));
    assert_eq!(snap3.contributions.get("seat-3"), Some(&5_000_000));

    // Pool is recovered -> paid call admitted again.
    assert!(ledger.check_pool(40_000).is_ok());

    // Over-contributing past remaining account balance ($5.00 = 500 cents) is refused.
    assert!(matches!(
        ledger.contribute("seat-2", 501),
        Err(PoolContributeError::InsufficientAccountBalance { .. })
    ));
    assert_eq!(
        ledger.contribute("seat-2", 0),
        Err(PoolContributeError::ZeroAmount)
    );
    assert!(matches!(
        ledger.contribute("seat-2", MAX_CONTRIBUTION_CENTS + 1),
        Err(PoolContributeError::AmountTooLarge { .. })
    ));
}

#[test]
fn enforces_closed_loop_fincen_pilot_balance_cap() {
    let dir = TempDir::new().unwrap();
    let ledger = SessionSpendLedger::open(dir.path().join(SESSION_POOL_FILE_NAME));

    // Account balances above the pilot cap are clamped to MAX_SESSION_POOL_MICRO_USD ($500).
    ledger.set_account_balance("seat-1", FINCEN_CLOSED_LOOP_MAX_MICRO_USD + 1);
    assert_eq!(
        ledger.account_balance("seat-1"),
        Some(MAX_SESSION_POOL_MICRO_USD)
    );

    // Contributing $499.00 succeeds; adding another $2.00 exceeds the $500.00 closed-loop cap
    // without touching seat-1's remaining $1.00 account balance.
    ledger.contribute("seat-1", 49_900).expect("under cap");
    assert_eq!(ledger.pool_balance_micro_usd(), 499_000_000);
    assert_eq!(
        ledger.contribute("seat-2", 200),
        Err(PoolContributeError::BalanceCapExceeded {
            resulting_micro_usd: 501_000_000,
            max_micro_usd: MAX_SESSION_POOL_MICRO_USD,
        })
    );
    assert_eq!(ledger.pool_balance_micro_usd(), 499_000_000);
}

#[test]
fn bills_all_model_kinds_and_formats_spend_audit_line() {
    let dir = TempDir::new().unwrap();
    let ledger = SessionSpendLedger::open(dir.path().join(SESSION_POOL_FILE_NAME));
    ledger.set_account_balance("seat-1", 10_000_000);
    ledger.contribute("seat-1", 1_000).unwrap(); // $10.00 = 10_000_000 micro-USD

    let cases = [
        (
            ModelKind::Text,
            "openai",
            "gpt-6-luna",
            10_000_u64,
            12_000_u64,
        ),
        (ModelKind::Image, "openai", "gpt-image-2.5", 40_000, 48_000),
        (
            ModelKind::Tts,
            "elevenlabs",
            "eleven_flash_v2_5",
            15_000,
            18_000,
        ),
        (ModelKind::Stt, "elevenlabs", "scribe_v2", 500, 600),
        (ModelKind::Music, "elevenlabs", "music_v2", 300_000, 360_000),
        (ModelKind::Video, "fal", "seedance-2", 500_000, 600_000),
    ];
    for (kind, provider, model, supplier, expected_billed) in cases {
        let (entry, bal) = ledger.record_call(SpendCharge {
            kind,
            provider: provider.into(),
            model: model.into(),
            supplier_micro_usd: supplier,
            seat: None,
        });
        assert_eq!(entry.billed_micro_usd, expected_billed);
        let line = format_spend_audit_line(&entry, bal);
        assert!(line.starts_with(&format!("SPEND kind={} ", kind.key())));
        assert!(line.contains(&format!("billed_micro_usd={expected_billed}")));
    }
    let snap = ledger.snapshot();
    assert_eq!(snap.total_supplier_micro_usd, 865_500);
    assert_eq!(snap.total_billed_micro_usd, 1_038_600);
    assert_eq!(snap.total_margin_micro_usd, 173_100);
    assert_eq!(snap.pool_balance_micro_usd, 10_000_000 - 1_038_600);
}

#[tokio::test]
async fn text_runtime_bills_tokens_with_live_margin_and_enforces_pool() {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    use df_ai::text::{TextOutcome, TextPurpose, TextReceipt, TextRequest, TextUsage};
    use df_ai::text_attempts::Submission;
    use df_ai::text_fixture::ScriptedBackend;
    use serde_json::json;

    use crate::text::{BackendChoice, TextRuntime};

    let dir = TempDir::new().unwrap();
    let ledger = Arc::new(SessionSpendLedger::open(
        dir.path().join(SESSION_POOL_FILE_NAME),
    ));
    ledger.set_account_balance("seat-1", 1_000_000);
    ledger.contribute("seat-1", 100).unwrap(); // $1.00 = 1_000_000 micro-USD

    let receipt = |input: u64, output: u64| TextReceipt {
        outcome: TextOutcome::Answered(json!({ "ok": true })),
        usage: Some(TextUsage {
            total_tokens: input + output,
            input_tokens: Some(input),
            output_tokens: Some(output),
            cached_input_tokens: Some(0),
            cache_write_tokens: None,
            reasoning_output_tokens: None,
        }),
    };

    let calls = Arc::new(AtomicUsize::new(0));
    let script = Arc::new(ScriptedBackend::new(
        vec![
            // gpt-6-luna: 10_000 + 5_000 = 15_000 supplier -> 18_000 @ 20%
            receipt(100_000, 10_000),
            receipt(100_000, 10_000), // same tokens @ 50% -> 22_500 billed
            receipt(100_000, 10_000), // after topup recovery
        ],
        calls,
    ));
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let lines_sink = Arc::clone(&lines);
    let runtime = TextRuntime::new(
        BackendChoice::Scripted(script, Some("gpt-6-luna".to_owned())),
        Arc::new(move |line| {
            lines_sink
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(line);
        }),
    )
    .with_spend(Arc::clone(&ledger));

    let make_req = || TextRequest {
        purpose: TextPurpose::CharacterIdentity,
        profile: runtime.identity_profile().clone(),
        instructions: "reply ok".to_owned(),
        facts: json!({ "k": 1 }),
        output_name: "ok_shape".to_owned(),
        output_schema: json!({ "type": "object" }),
        deadline: Duration::from_secs(30),
        images: Vec::new(),
    };

    // Call 1: billed at default 20% (15_000 supplier -> 18_000 billed).
    let k1 = TextRuntime::key("spend-test", "call-1").unwrap();
    let r1 = runtime.submit(&k1, &make_req()).await.unwrap();
    assert!(matches!(r1, Submission::Candidate { .. }));
    assert_eq!(ledger.snapshot().total_supplier_micro_usd, 15_000);
    assert_eq!(ledger.snapshot().total_billed_micro_usd, 18_000);
    assert_eq!(ledger.pool_balance_micro_usd(), 1_000_000 - 18_000);

    // Dynamic margin change to 50% (5_000 bps) immediately applies to Call 2.
    ledger.set_profit_margin_bps(5_000).unwrap();
    let k2 = TextRuntime::key("spend-test", "call-2").unwrap();
    let r2 = runtime.submit(&k2, &make_req()).await.unwrap();
    assert!(matches!(r2, Submission::Candidate { .. }));
    assert_eq!(ledger.snapshot().total_billed_micro_usd, 18_000 + 22_500);

    // Drain pool and enforce -> Call 3 is refused before hitting provider.
    let remaining = ledger.pool_balance_micro_usd();
    ledger.record_call(SpendCharge {
        kind: ModelKind::Video,
        provider: "fal".into(),
        model: "seedance-2".into(),
        supplier_micro_usd: remaining,
        seat: None,
    });
    assert_eq!(ledger.pool_balance_micro_usd(), 0);
    ledger.set_enforced(true);

    let k3 = TextRuntime::key("spend-test", "call-3-blocked").unwrap();
    let r3 = runtime.submit(&k3, &make_req()).await.unwrap();
    assert!(matches!(
        r3,
        Submission::Settled {
            outcome: TextOutcome::Unavailable(_),
            ..
        }
    ));

    // Unseeded payer cannot mint pool credits when enforcement is active.
    assert_eq!(
        ledger.contribute("seat-2", 500),
        Err(PoolContributeError::InsufficientAccountBalance {
            available_micro_usd: 0,
            requested_micro_usd: 5_000_000,
        })
    );

    // Non-host player (seat-2) has a funded balance and tops up $5 -> Call 4 succeeds!
    ledger.set_account_balance("seat-2", 10_000_000);
    ledger.contribute("seat-2", 500).unwrap();
    assert_eq!(ledger.account_balance("seat-2"), Some(5_000_000));
    let k4 = TextRuntime::key("spend-test", "call-4-recovered").unwrap();
    let r4 = runtime.submit(&k4, &make_req()).await.unwrap();
    assert!(matches!(r4, Submission::Candidate { .. }));

    let recorded = lines.lock().unwrap();
    assert!(recorded.iter().any(|l| l.starts_with("SPEND kind=text ")));
    assert!(
        recorded
            .iter()
            .any(|l| l.starts_with("SPEND refused kind=text "))
    );
}

#[test]
fn corrupt_ledger_backs_up_file_and_fails_closed() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(SESSION_POOL_FILE_NAME);
    std::fs::write(&path, b"{ not valid json !!!").unwrap();

    let ledger = SessionSpendLedger::open(path.clone());
    assert!(
        ledger.enforced(),
        "corrupt ledger must fail closed with enforced=true"
    );
    assert_eq!(ledger.pool_balance_micro_usd(), 0);
    assert!(
        ledger.check_pool(100).is_err(),
        "corrupt fail-closed ledger must block paid calls"
    );
    assert!(
        !path.exists(),
        "corrupt original file should be moved aside to backup"
    );
    let backups: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(&format!("{SESSION_POOL_FILE_NAME}.corrupt."))
        })
        .collect();
    assert_eq!(backups.len(), 1, "expected one .corrupt.<ts> backup file");
}

#[test]
fn pool_reservation_prevents_concurrent_overdraw_and_releases_on_drop() {
    use std::sync::{Arc, Barrier};

    let dir = TempDir::new().unwrap();
    let ledger = Arc::new(SessionSpendLedger::open(
        dir.path().join(SESSION_POOL_FILE_NAME),
    ));
    ledger.set_enforced(true);
    // Fund exactly $0.06 = 60_000 micro-USD.
    // One call of 40_000 supplier @ 20% = 48_000 billed -> only 1 call fits at a time.
    ledger.set_account_balance("seat-1", 100_000);
    ledger.contribute("seat-1", 6).unwrap();

    let guard1 = ledger.reserve_pool(40_000).expect("first reservation fits");
    assert_eq!(guard1.billed().billed_micro_usd, 48_000);
    assert_eq!(ledger.reserved_micro_usd(), 48_000);

    // Second concurrent reservation must fail because only 12_000 remains available.
    assert_eq!(
        ledger.reserve_pool(40_000).err(),
        Some(SpendRefusal::InsufficientPool {
            balance_micro_usd: 12_000,
            required_micro_usd: 48_000,
        })
    );

    // Dropping the first guard releases the hold so a new reservation succeeds.
    drop(guard1);
    assert_eq!(ledger.reserved_micro_usd(), 0);

    // Concurrent threads racing for the single 48_000 slot: exactly one wins while held.
    let start = Arc::new(Barrier::new(4));
    let attempted = Arc::new(Barrier::new(4));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let ledger = Arc::clone(&ledger);
        let start = Arc::clone(&start);
        let attempted = Arc::clone(&attempted);
        handles.push(std::thread::spawn(move || {
            start.wait();
            let reserved = ledger.reserve_pool(40_000);
            // Keep any acquired reservation alive until every sibling has attempted.
            attempted.wait();
            reserved.is_ok()
        }));
    }
    let winners: usize = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .filter(|&won| won)
        .count();
    assert_eq!(winners, 1);
    assert_eq!(ledger.reserved_micro_usd(), 0);
}

#[test]
fn production_enforcement_cannot_be_disabled_and_unbacked_guests_cannot_mint_credits() {
    // Production builds always resolve enforced=true regardless of persisted or env flags.
    assert!(resolve_enforced(false, None, true));
    assert!(resolve_enforced(false, Some("false"), true));
    assert!(resolve_enforced(false, Some("0"), true));
    assert!(resolve_enforced(true, Some("false"), true));

    // Dev-surfaces builds respect DF_SPEND_ENFORCED and persisted state.
    assert!(!resolve_enforced(false, None, false));
    assert!(resolve_enforced(false, Some("true"), false));
    assert!(resolve_enforced(false, Some("1"), false));
    assert!(!resolve_enforced(true, Some("false"), false));
    assert!(!resolve_enforced(true, Some("0"), false));
    assert!(resolve_enforced(true, None, false));

    // Enforced ledger refuses unbacked guest credit fabrication.
    let dir = TempDir::new().unwrap();
    let ledger = SessionSpendLedger::open(dir.path().join(SESSION_POOL_FILE_NAME));
    ledger.set_enforced(true);
    assert_eq!(
        ledger.contribute("seat-guest-99", 500),
        Err(PoolContributeError::InsufficientAccountBalance {
            available_micro_usd: 0,
            requested_micro_usd: 5_000_000,
        })
    );
    assert_eq!(ledger.pool_balance_micro_usd(), 0);
}

#[test]
fn reservation_commit_atomically_debits_pool_and_releases_hold_without_toctou_gap() {
    let dir = TempDir::new().unwrap();
    let ledger = SessionSpendLedger::open(dir.path().join(SESSION_POOL_FILE_NAME));
    ledger.set_enforced(true);
    // Fund exactly $0.06 (60_000 micro-USD). One 40_000 supplier call @ 20% = 48_000 billed.
    ledger.set_account_balance("seat-1", 60_000);
    ledger.contribute("seat-1", 6).unwrap();

    let reservation = ledger.reserve_pool(40_000).expect("reservation admitted");
    assert_eq!(ledger.reserved_micro_usd(), 48_000);
    assert_eq!(ledger.pool_balance_micro_usd(), 60_000);

    // Commit atomically releases the 48_000 hold and debits 48_000 billed from the pool.
    let (entry, balance) = reservation.commit(SpendCharge {
        kind: ModelKind::Text,
        provider: "responses".to_owned(),
        model: "gpt-6-luna".to_owned(),
        supplier_micro_usd: 40_000,
        seat: None,
    });
    assert_eq!(entry.billed_micro_usd, 48_000);
    assert_eq!(balance, 12_000);
    assert_eq!(ledger.reserved_micro_usd(), 0);
    assert_eq!(ledger.pool_balance_micro_usd(), 12_000);

    // Next call for 40_000 supplier (48_000 billed) is immediately refused (12_000 < 48_000).
    assert_eq!(
        ledger.reserve_pool(40_000).err(),
        Some(SpendRefusal::InsufficientPool {
            balance_micro_usd: 12_000,
            required_micro_usd: 48_000,
        })
    );
}

#[test]
fn contribution_idempotency_prevents_double_debit_and_persists_across_reload() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(SESSION_POOL_FILE_NAME);
    let ledger = SessionSpendLedger::open(path.clone());
    ledger.set_enforced(true);
    ledger.set_account_balance("seat-1", 10_000_000);

    let first = ledger
        .contribute_idempotent("seat-1", 200, Some("op-retry-1"))
        .expect("first contribution applies");
    assert_eq!(first.pool_balance_micro_usd, 2_000_000);
    assert_eq!(ledger.account_balance("seat-1"), Some(8_000_000));

    // Replaying the same operation_id returns current state without debiting again.
    let replay = ledger
        .contribute_idempotent("seat-1", 200, Some("op-retry-1"))
        .expect("replay is idempotent");
    assert_eq!(replay.pool_balance_micro_usd, 2_000_000);
    assert_eq!(ledger.account_balance("seat-1"), Some(8_000_000));

    // Idempotency key survives ledger reload from disk.
    let reloaded = SessionSpendLedger::open(path);
    let replay_after_reload = reloaded
        .contribute_idempotent("seat-1", 200, Some("op-retry-1"))
        .expect("reloaded replay is idempotent");
    assert_eq!(replay_after_reload.pool_balance_micro_usd, 2_000_000);
    assert_eq!(reloaded.account_balance("seat-1"), Some(8_000_000));

    // A distinct operation_id debits normally.
    let second = reloaded
        .contribute_idempotent("seat-1", 100, Some("op-retry-2"))
        .expect("new op applies");
    assert_eq!(second.pool_balance_micro_usd, 3_000_000);
    assert_eq!(reloaded.account_balance("seat-1"), Some(7_000_000));
}

#[test]
fn pool_deficit_blocks_new_reservations_until_repaid_by_contributions() {
    let dir = TempDir::new().unwrap();
    let ledger = SessionSpendLedger::open(dir.path().join(SESSION_POOL_FILE_NAME));
    ledger.set_enforced(true);
    ledger.set_account_balance("seat-1", 10_000_000);
    // Fund $0.05 (50_000 micro-USD).
    ledger.contribute("seat-1", 5).unwrap();

    // Actual call costs 100_000 supplier @ 20% = 120_000 billed -> 70_000 deficit!
    let (entry, bal) = ledger.record_call(SpendCharge {
        kind: ModelKind::Text,
        provider: "responses".into(),
        model: "gpt-6-luna".into(),
        supplier_micro_usd: 100_000,
        seat: Some("seat-1".into()),
    });
    assert_eq!(entry.billed_micro_usd, 120_000);
    assert_eq!(bal, 0);
    assert_eq!(ledger.pool_deficit_micro_usd(), 70_000);

    // Even a 0-cost or small reservation is blocked while deficit > 0.
    assert!(ledger.check_pool(100).is_err());
    assert!(ledger.reserve_pool(100).is_err());

    // Partial repayment ($0.05 = 50_000) reduces deficit to 20_000, pool stays 0.
    let snap_partial = ledger.contribute("seat-1", 5).unwrap();
    assert_eq!(snap_partial.pool_deficit_micro_usd, 20_000);
    assert_eq!(snap_partial.pool_balance_micro_usd, 0);
    assert!(ledger.reserve_pool(100).is_err());

    // Full repayment + surplus ($0.10 = 100_000) clears 20_000 deficit and credits 80_000.
    let snap_clear = ledger.contribute("seat-1", 10).unwrap();
    assert_eq!(snap_clear.pool_deficit_micro_usd, 0);
    assert_eq!(snap_clear.pool_balance_micro_usd, 80_000);
    assert!(ledger.reserve_pool(10_000).is_ok());
}

#[test]
fn margin_overflow_fails_closed_instead_of_falling_back_to_zero_margin() {
    let dir = TempDir::new().unwrap();
    let ledger = SessionSpendLedger::open(dir.path().join(SESSION_POOL_FILE_NAME));
    ledger.set_enforced(true);
    ledger.set_account_balance("seat-1", 10_000_000);
    ledger.contribute("seat-1", 100).unwrap(); // 1_000_000 micro-USD

    let (entry, bal) = ledger.record_call(SpendCharge {
        kind: ModelKind::Text,
        provider: "responses".into(),
        model: "gpt-6-luna".into(),
        supplier_micro_usd: u64::MAX - 10,
        seat: Some("seat-1".into()),
    });
    assert_eq!(entry.billed_micro_usd, u64::MAX);
    assert_eq!(bal, 0);
    assert!(ledger.pool_deficit_micro_usd() > 0);
    assert!(ledger.reserve_pool(1).is_err());
}

#[test]
fn tampered_over_cap_persisted_pool_backs_up_and_fails_closed() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(SESSION_POOL_FILE_NAME);
    let tampered_pool = serde_json::json!({
        "profit_margin_bps": 2000,
        "pool_balance_micro_usd": MAX_SESSION_POOL_MICRO_USD + 1,
        "enforced": false,
    });
    std::fs::write(&path, serde_json::to_vec(&tampered_pool).unwrap()).unwrap();

    let ledger = SessionSpendLedger::open(path.clone());
    assert!(ledger.enforced());
    assert_eq!(ledger.pool_balance_micro_usd(), 0);
    assert!(!path.exists(), "tampered pool file should be quarantined");

    // Also test tampered over-cap account_balances entry.
    let tampered_account = serde_json::json!({
        "profit_margin_bps": 2000,
        "pool_balance_micro_usd": 1000,
        "enforced": false,
        "account_balances": {
            "seat-1": MAX_SESSION_POOL_MICRO_USD + 500
        }
    });
    std::fs::write(&path, serde_json::to_vec(&tampered_account).unwrap()).unwrap();

    let ledger2 = SessionSpendLedger::open(path.clone());
    assert!(ledger2.enforced());
    assert_eq!(ledger2.pool_balance_micro_usd(), 0);
    assert_eq!(ledger2.account_balance("seat-1"), None);
    assert!(!path.exists(), "tampered account balance file quarantined");
}

#[test]
fn contribute_idempotent_rejects_mismatched_amount_replay_without_mutating_pool() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(SESSION_POOL_FILE_NAME);
    let ledger = SessionSpendLedger::open(path.clone());
    ledger.set_enforced(true);
    ledger.set_account_balance("seat-1", 10_000_000);

    let first = ledger
        .contribute_idempotent("seat-1", 200, Some("op-fixed-1"))
        .expect("first application succeeds");
    assert_eq!(first.pool_balance_micro_usd, 2_000_000);
    assert_eq!(ledger.account_balance("seat-1"), Some(8_000_000));

    // Identical replay succeeds idempotently without mutating balances.
    let replay = ledger
        .contribute_idempotent("seat-1", 200, Some("op-fixed-1"))
        .expect("identical replay succeeds");
    assert_eq!(replay.pool_balance_micro_usd, 2_000_000);
    assert_eq!(ledger.account_balance("seat-1"), Some(8_000_000));

    // Replay with a different amount fails with IdempotencyConflict and does not mutate pool.
    let conflict = ledger
        .contribute_idempotent("seat-1", 500, Some("op-fixed-1"))
        .expect_err("mismatched amount replay must conflict");
    assert_eq!(
        conflict,
        PoolContributeError::IdempotencyConflict {
            existing_amount_cents: 200,
            requested_amount_cents: 500,
        }
    );
    assert_eq!(ledger.pool_balance_micro_usd(), 2_000_000);
    assert_eq!(ledger.account_balance("seat-1"), Some(8_000_000));

    // Conflict protection survives reload from disk.
    let reloaded = SessionSpendLedger::open(path);
    assert_eq!(
        reloaded.contribute_idempotent("seat-1", 300, Some("op-fixed-1")),
        Err(PoolContributeError::IdempotencyConflict {
            existing_amount_cents: 200,
            requested_amount_cents: 300,
        })
    );
    assert_eq!(reloaded.pool_balance_micro_usd(), 2_000_000);
}

#[test]
fn out_of_order_persist_schedule_never_overwrites_newer_revision() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(SESSION_POOL_FILE_NAME);
    let queue = PersistQueue::new(path.clone());

    let snap_rev1 = SessionPoolSnapshot {
        pool_balance_micro_usd: 111_000,
        ..SessionPoolSnapshot::default()
    };
    let snap_rev2 = SessionPoolSnapshot {
        pool_balance_micro_usd: 222_000,
        ..SessionPoolSnapshot::default()
    };

    // Schedule rev 2 first, then stale rev 1 out-of-order.
    queue.schedule(2, snap_rev2.clone());
    queue.schedule(1, snap_rev1.clone());
    // Direct write_snapshot with stale rev 1 must also be ignored under io_lock.
    queue.write_snapshot(1, &snap_rev1);

    let on_disk = load_pool(&path);
    assert_eq!(
        on_disk.pool_balance_micro_usd, 222_000,
        "stale rev 1 must never overwrite rev 2 on disk"
    );
}

#[tokio::test]
async fn async_out_of_order_persist_schedule_never_overwrites_newer_revision() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(SESSION_POOL_FILE_NAME);
    let queue = PersistQueue::new(path.clone());

    let snap_rev1 = SessionPoolSnapshot {
        pool_balance_micro_usd: 111_000,
        ..SessionPoolSnapshot::default()
    };
    let snap_rev2 = SessionPoolSnapshot {
        pool_balance_micro_usd: 222_000,
        ..SessionPoolSnapshot::default()
    };

    // Hold io_lock while queueing rev 2 then stale rev 1 so slot.pending is tested directly.
    {
        let _io = queue.io_lock.lock().unwrap();
        queue.schedule(2, snap_rev2);
        queue.schedule(1, snap_rev1.clone());
    }
    // Wait for the background writer task to drain.
    for _ in 0..100 {
        if !queue.slot.lock().unwrap().writer_active {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    // Also schedule stale rev 1 after drain completes.
    queue.schedule(1, snap_rev1);
    for _ in 0..100 {
        if !queue.slot.lock().unwrap().writer_active {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }

    let on_disk = load_pool(&path);
    assert_eq!(
        on_disk.pool_balance_micro_usd, 222_000,
        "stale rev 1 must never overwrite rev 2 on disk in async PersistQueue"
    );
}

#[test]
fn video_quote_and_record_charge_canonical_tariffs_with_margin_and_dev_safety() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(SESSION_POOL_FILE_NAME);
    let ledger = SessionSpendLedger::open(path);
    ledger.set_enforced(false);
    assert_eq!(ledger.profit_margin_bps(), 2_000);

    // Dev mode (unenforced): empty pool still quotes and admits HappyWan 480p 4s.
    let dev_quote = ledger
        .estimate_video_charge("alibaba/happy-wan/reference-to-video", 480, 4, 0)
        .expect("unenforced dev mode must not block video play");
    assert_eq!(dev_quote.supplier_micro_usd, 200_000);
    assert_eq!(dev_quote.margin_micro_usd, 40_000);
    assert_eq!(dev_quote.billed_micro_usd, 240_000);

    // Enforced mode refuses on insufficient pool.
    ledger.set_enforced(true);
    let refused = ledger
        .estimate_video_charge("alibaba/happy-wan/reference-to-video", 480, 4, 0)
        .expect_err("enforced mode must refuse unfunded pool");
    assert_eq!(
        refused,
        SpendRefusal::InsufficientPool {
            balance_micro_usd: 0,
            required_micro_usd: 240_000,
        }
    );

    // Fund $5.00 (500 cents = 5_000_000 micro-USD) into the shared session pool.
    ledger.set_account_balance("seat-1", 10_000_000);
    ledger.contribute("seat-1", 500).expect("contribute $5.00");

    // Pre-quote Seedance 2.5 at 720p 4s: 4 * 473_000 = 1_892_000 -> +20% = 2_270_400.
    let seedance_quote = ledger
        .estimate_video_charge("bytedance/seedance-2.5/reference-to-video", 720, 4, 0)
        .expect("funded pool admits Seedance 2.5");
    assert_eq!(seedance_quote.supplier_micro_usd, 1_892_000);
    assert_eq!(seedance_quote.billed_micro_usd, 2_270_400);

    // Charge HappyWan 480p 4s: 200_000 supplier -> 240_000 billed.
    let (entry1, bal1) = ledger.record_video_call(
        "fal",
        "alibaba/happy-wan/reference-to-video",
        480,
        4,
        0,
        Some("seat-1".to_owned()),
    );
    assert_eq!(entry1.kind, ModelKind::Video);
    assert_eq!(entry1.supplier_micro_usd, 200_000);
    assert_eq!(entry1.billed_micro_usd, 240_000);
    assert_eq!(bal1, 4_760_000);

    // Charge Wan 3.0 480p 4s + 2s reference video: 6 * 50_000 = 300_000 -> 360_000 billed.
    let (entry2, bal2) =
        ledger.record_video_call("fal", "alibaba/wan-3.0/reference-to-video", 480, 4, 2, None);
    assert_eq!(entry2.kind, ModelKind::Video);
    assert_eq!(entry2.supplier_micro_usd, 300_000);
    assert_eq!(entry2.billed_micro_usd, 360_000);
    assert_eq!(bal2, 4_400_000);

    let snap = ledger.snapshot();
    assert_eq!(snap.total_supplier_micro_usd, 500_000);
    assert_eq!(snap.total_margin_micro_usd, 100_000);
    assert_eq!(snap.total_billed_micro_usd, 600_000);
}
