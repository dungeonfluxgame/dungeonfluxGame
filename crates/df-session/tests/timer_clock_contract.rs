#![cfg(not(target_arch = "wasm32"))]

//! Bounded evidence for the current native wake and canonical timer boundaries.
//! This does not implement or qualify a session timer-completion owner.
#[path = "support/fixture_model.rs"]
#[allow(
    dead_code,
    reason = "shared test support fixture defines items used across multiple integration binaries"
)]
mod fixture_model;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use df_model::checkpoint::*;
use df_model::commands::{CommandError, CommandLimits, validate_client_command};
use df_session::inbox::{AdmissionSequence, InboxHandle, Reducer, bounded_inbox};
use df_types::OperationId;

const CONTRACT_LITERAL: &str = concat!(
    r##"{"##,
    "\n",
    r##"  "task_id": "B-C-df-session-D03","##,
    "\n",
    r##"  "attempt_id": "B-C-df-session-D03-a2","##,
    "\n",
    r##"  "objective": "Define timer clock generation and recovery modes","##,
    "\n",
    r##"  "original_acceptance": ["##,
    "\n",
    r##"    "paused logical time differs from process wall time","##,
    "\n",
    r##"    "The named outcome has actual source/build-bound evidence; unsupported, "##,
    r##"pending, failed and unperformed checks remain explicit.""##,
    "\n",
    r##"  ],"##,
    "\n",
    r##"  "decision": {"##,
    "\n",
    r##"    "status": "bounded current-source contract; production timer policy unresolved","##,
    "\n",
    r##"    "logical_time": "LogicalTime is canonical checkpoint data. Process monotonic "##,
    r##"deadlines may wake the native owner, but the wake does not advance logical time, "##,
    r##"prove a timer due, or admit gameplay. Only an authorized, source-valid canonical "##,
    r##"candidate acknowledged by the current durable owner can advance committed game "##,
    r##"time.","##,
    "\n",
    r##"    "clock_separation": "std::time::Instant/Duration represent process scheduling "##,
    r##"elapsed time. LogicalTime uses ticks and ticks_per_second. Do not convert process "##,
    r##"elapsed time or downtime into game ticks. A paused owner retains its canonical "##,
    r##"LogicalTime; external process time can pass independently.","##,
    "\n",
    r##"    "timer_instance": "OwnedTimer identity is (id, basis, generation, due, source, "##,
    r##"status). The timer ID names the instance; generation is a distinct callback fence. "##,
    r##"DurableIntent independently retains (id, basis, operation, slot, kind, job, timer, "##,
    r##"generation, status, definition). Neither counter reuse nor the timer ID alone "##,
    r##"replaces full current registration validation.","##,
    "\n",
    r##"    "recovery_epoch": "SessionRevision contains a RecoveryEpoch and an in-epoch "##,
    r##"sequence. A clock or ExecutionMode does not allocate an epoch, owner fence, process "##,
    r##"generation, client generation, or timer generation. Disaster restore/epoch "##,
    r##"retirement remains the protected recovery owner's responsibility.","##,
    "\n",
    r##"    "current_modes": "ExecutionMode is exactly Live, PreparedOnly, or Replay. It is "##,
    r##"preserved as checkpoint state and does not itself authorize a clock advance or "##,
    r##"determine pause/restart policy.","##,
    "\n",
    r##"    "owner_wake": "The current ActorLoop::run_with_owner_wake accepts an "##,
    r##"owner-supplied Instant deadline. It calls the reducer-owned wake outside the inbox "##,
    r##"lock; wake work creates no admission sequence. Stop cancels future wakes and drains "##,
    r##"already accepted inputs in FIFO order. This primitive does not admit logical-time "##,
    r##"gameplay changes or timer completions.","##,
    "\n",
    r##"    "client_boundary": "validate_client_command returns CommandError::InternalInput "##,
    r##"for GameInput::Job and GameInput::Timer. Client DTO admission cannot forge those "##,
    r##"native completion inputs.","##,
    "\n",
    r##"    "invalid_canonical_state": "Checkpoint::new rejects zero ticks_per_second with "##,
    r##"InvalidTime and zero OwnedTimer or DurableIntent generation with InvalidIntent. "##,
    r##"validate_resume rejects an expected stale SessionRevision basis with StaleBasis.","##,
    "\n",
    r##"    "no_fake_completion": "The wake probe never submits GameInput::Timer or "##,
    r##"GameInput::Job and never treats inbox admission as timer completion, decision, or "##,
    r##"commit.""##,
    "\n",
    r##"  },"##,
    "\n",
    r##"  "alternatives": ["##,
    "\n",
    r##"    {"##,
    "\n",
    r##"      "option": "Advance logical time from wall time, process uptime, reconnect, or "##,
    r##"downtime","##,
    "\n",
    r##"      "decision": "rejected","##,
    "\n",
    r##"      "reason": "This advances paused state without an authorized committed "##,
    r##"decision and makes replay depend on process timing.""##,
    "\n",
    r##"    },"##,
    "\n",
    r##"    {"##,
    "\n",
    r##"      "option": "Treat a monotonic wake as proof that a canonical timer expired","##,
    "\n",
    r##"      "decision": "rejected","##,
    "\n",
    r##"      "reason": "A wake is scheduling only. The owner must revalidate current "##,
    r##"basis, run, registration, generation, due value, status, pause policy, and durable "##,
    r##"fence before any candidate can be considered. The current public session APIs do "##,
    r##"not provide that completion-admission path.""##,
    "\n",
    r##"    },"##,
    "\n",
    r##"    {"##,
    "\n",
    r##"      "option": "Use one counter or timer name as both instance identity and "##,
    r##"generation","##,
    "\n",
    r##"      "decision": "rejected","##,
    "\n",
    r##"      "reason": "Replacement and stale callback validation require distinct timer "##,
    r##"instance identity plus generation and current basis.""##,
    "\n",
    r##"    },"##,
    "\n",
    r##"    {"##,
    "\n",
    r##"      "option": "Let a clock or ExecutionMode issue recovery/process generations or "##,
    r##"pause authority","##,
    "\n",
    r##"      "decision": "rejected","##,
    "\n",
    r##"      "reason": "Those authorities belong to session/recovery owners; the current "##,
    r##"API does not select their policy.""##,
    "\n",
    r##"    }"##,
    "\n",
    r##"  ],"##,
    "\n",
    r##"  "recovery_modes": {"##,
    "\n",
    r##"    "current_execution_modes": ["Live", "PreparedOnly", "Replay"],"##,
    "\n",
    r##"    "required_session_scenarios_not_current_modes": ["##,
    "\n",
    r##"      "active run: reload committed logical time and pending records; never derive "##,
    r##"game time from process elapsed time","##,
    "\n",
    r##"      "paused run: retain logical time and pending records; a resume decision is "##,
    r##"required before policy can make due work eligible","##,
    "\n",
    r##"      "restart or owner takeover: reload compatible durable state, obtain current "##,
    r##"owner fence, and reject displaced process callbacks","##,
    "\n",
    r##"      "reset or stopped run: a new run/revision or explicit shutdown policy fences "##,
    r##"old work; shutdown does not invent completed expiry","##,
    "\n",
    r##"      "deterministic replay: consume committed logical inputs/outcomes under "##,
    r##"compatible pinned source without provider calls","##,
    "\n",
    r##"      "disaster restore: the protected recovery owner issues a verified newer "##,
    r##"RecoveryEpoch, retires old namespaces, and reports lost ranges before serving""##,
    "\n",
    r##"    ],"##,
    "\n",
    r##"    "not_implemented_or_admitted_here": ["##,
    "\n",
    r##"      "pause/cause policy owner","##,
    "\n",
    r##"      "registration allocator and current callback-generation admission","##,
    "\n",
    r##"      "general Session timer/job completion entry point","##,
    "\n",
    r##"      "restart, takeover, reset, or disaster-restore integration""##,
    "\n",
    r##"    ]"##,
    "\n",
    r##"  },"##,
    "\n",
    r##"  "actual_source_cases": ["##,
    "\n",
    r##"    "Run the actual df-session ActorLoop::run_with_owner_wake with an expired "##,
    r##"native Instant deadline while its fixture owner marks the scenario paused; observe "##,
    r##"one owner wake and confirm the canonical checkpoint LogicalTime and not-yet-due "##,
    r##"timer remain equal. The callback submits no completion input.","##,
    "\n",
    r##"    "Use the existing df-session support fixture and actual df-model Checkpoint, "##,
    r##"OwnedTimer, DurableIntent, LogicalTime, Basis, and ExecutionMode types. Retain "##,
    r##"complete timer and durable-intent fields; show two distinct timer IDs can share a "##,
    r##"generation.","##,
    "\n",
    r##"    "Confirm Live, PreparedOnly, and Replay survive checkpoint construction without "##,
    r##"becoming clock authority.","##,
    "\n",
    r##"    "Refuse zero timer generation, zero time unit, and a stale resume basis through "##,
    r##"the actual canonical Checkpoint constructor/validator.","##,
    "\n",
    r##"    "Refuse actual TimerExpiry and JobCompletion values through "##,
    r##"validate_client_command as InternalInput.","##,
    "\n",
    r##"    "Preserve admitted inbox sequence/FIFO reduction and stop-drains-accepted-input "##,
    r##"behavior around the owner wake.""##,
    "\n",
    r##"  ],"##,
    "\n",
    r##"  "unresolved": ["##,
    "\n",
    r##"    "No native selected pause/cause policy owner or general Session timer/job "##,
    r##"completion callable is established by current public APIs. This remains explicit "##,
    r##"and is not an I03 implementation claim.","##,
    "\n",
    r##"    "ExecutionMode is Live/PreparedOnly/Replay; it is not authority to allocate a "##,
    r##"recovery epoch, client generation, process generation, timer generation, or pause "##,
    r##"policy. Actor-specific policy is outside the two permitted paths.","##,
    "\n",
    r##"    "No current source admits/revalidates a timer callback against an active "##,
    r##"registration and durably commits timer expiry. The contract therefore does not "##,
    r##"claim a completed expiry path.","##,
    "\n",
    r##"    "No Rust fixture execution, formatting run, compilation, runtime execution, "##,
    r##"source commit/push, or independent frontier acceptance has occurred. Root owns "##,
    r##"gates and integration; finite checks await explicit root release.","##,
    "\n",
    r##"    "Compatibility rules, timer-instance allocation, callback delivery semantics, "##,
    r##"pause/resume transition authority, bounded catch-up order/limits, and recovery "##,
    r##"behavior require their named upstream owners and frozen contracts.""##,
    "\n",
    r##"  ],"##,
    "\n",
    r##"  "next_consumer": {"##,
    "\n",
    r##"    "owner": "df-session actor and its df-persistence repository adapter after "##,
    r##"separately frozen prerequisite contracts","##,
    "\n",
    r##"    "minimum_source_paths": ["crates/df-session/src/actor.rs", "##,
    r##""crates/df-session/src/clock.rs", "crates/df-persistence/src/"],"##,
    "\n",
    r##"    "required_behavior": "A native scheduler only produces an owned wake. The "##,
    r##"serialization owner rechecks the current fenced session/run registration and "##,
    r##"canonical basis/due/source/status/pause policy, produces a source-valid candidate "##,
    r##"with a stable operation identity, and relies on durable acknowledgement before "##,
    r##"state or publication changes. Recovery explicitly invalidates stale registrations. "##,
    r##"These are future requirements, not delivered behavior.""##,
    "\n",
    r##"  },"##,
    "\n",
    r##"  "checks": {"##,
    "\n",
    r##"    "source_contract_tests": "authored; execution UNPERFORMED pending explicit root "##,
    r##"finite-check release","##,
    "\n",
    r##"    "rustfmt": "UNPERFORMED; root owns pinned formatting gate","##,
    "\n",
    r##"    "rustc_rust_2024_d_warnings": "UNPERFORMED; root owns bounded compiler gate","##,
    "\n",
    r##"    "cargo_or_production_qualification": "UNPERFORMED and not claimed","##,
    "\n",
    r##"    "native_wasm_clippy_or_build": "UNPERFORMED","##,
    "\n",
    r##"    "database_restart_or_durable_commit": "UNPERFORMED","##,
    "\n",
    r##"    "browser_or_provider": "UNPERFORMED and not required for this native bounded "##,
    r##"example","##,
    "\n",
    r##"    "independent_frontier_original_boundary_review": "PENDING""##,
    "\n",
    r##"  }"##,
    "\n",
    r##"}"##,
    "\n",
);

struct PausedOwner {
    sender: InboxHandle<GameInput>,
    checkpoint: Checkpoint,
    paused_fixture: bool,
    wake_at: Option<Instant>,
    wake_count: usize,
    observed_deadline: Option<Instant>,
    inputs: Vec<(AdmissionSequence, GameInput)>,
}

impl Reducer<GameInput> for PausedOwner {
    fn reduce(&mut self, sequence: AdmissionSequence, input: GameInput) {
        self.inputs.push((sequence, input));
    }
}

fn timer_state(mode: ExecutionMode) -> GameState {
    let mut state = fixture_model::state();
    state.mode = mode;
    state.timers = vec![
        OwnedTimer {
            id: TimerId::from_bytes(&[81; 16]).unwrap(),
            basis: fixture_model::basis(),
            generation: 4,
            due: LogicalTime {
                ticks: 130,
                ticks_per_second: 10,
            },
            source: fixture_model::rule(),
            status: DurableStatus::Pending,
        },
        OwnedTimer {
            id: TimerId::from_bytes(&[82; 16]).unwrap(),
            basis: fixture_model::basis(),
            generation: 4,
            due: LogicalTime {
                ticks: 140,
                ticks_per_second: 10,
            },
            source: fixture_model::rule(),
            status: DurableStatus::Cancelled,
        },
    ];
    state.intents.push(DurableIntent {
        id: EffectId::from_bytes(&[83; 16]).unwrap(),
        basis: fixture_model::basis(),
        operation: OperationId::from_bytes(&[84; 16]).unwrap(),
        slot: 0,
        kind: EffectKind::ArmTimer,
        job: None,
        timer: Some(TimerId::from_bytes(&[81; 16]).unwrap()),
        generation: 4,
        status: DurableStatus::Pending,
        definition: fixture_model::content(),
    });
    state
}

fn checkpoint(state: GameState) -> Checkpoint {
    fixture_model::checkpoint(state).unwrap()
}

fn assert_client_input_refused(current: &Checkpoint, input: &GameInput) {
    let rules = [fixture_model::rule()];
    let contents = [fixture_model::content()];
    let resources = fixture_model::resource_constraints();
    let inventory = ReferenceInventory {
        rules: &rules,
        content: &contents,
        resources: &resources,
        assets: &[],
    };
    let limits = CommandLimits {
        maximum_records: 16,
        maximum_text_bytes: 1024,
        maximum_retained_bytes: 65536,
    };
    assert_eq!(
        validate_client_command(input, current, inventory, limits),
        Err(CommandError::InternalInput)
    );
}

#[test]
fn owner_monotonic_wake_does_not_advance_canonical_time_or_fake_timer_admission() {
    let (sender, actor) = bounded_inbox::<GameInput>();
    let current = checkpoint(timer_state(ExecutionMode::Live));
    let before = current.state().logical_time;
    let due_timer = current.state().timers[0].clone();
    let first = fixture_model::action();
    let second = GameInput::Host(HostInput {
        basis: fixture_model::basis(),
        operation: OperationId::from_bytes(&[85; 16]).unwrap(),
        host: fixture_model::member(3),
        command: HostCommand::RequestCheckpoint,
    });
    assert!(sender.try_submit(first.clone()).is_ok());
    assert!(sender.try_submit(second.clone()).is_ok());

    // This owner flag is a test condition only; current canonical Session state has
    // no selected pause policy field or timer callback admission port.
    let started_at = Instant::now();
    let deadline = started_at + Duration::from_millis(5);
    let mut owner = PausedOwner {
        sender: sender.clone(),
        checkpoint: current.clone(),
        paused_fixture: true,
        wake_at: Some(deadline),
        wake_count: 0,
        observed_deadline: None,
        inputs: Vec::new(),
    };
    let outcome = actor
        .run_with_owner_wake(
            &mut owner,
            |owner| {
                assert!(owner.sender.usage().is_ok());
                owner.wake_at
            },
            |owner| {
                owner.wake_count += 1;
                owner.observed_deadline = Some(Instant::now());
                owner.wake_at = None;
                // A scheduler wake is not submitted as GameInput::Timer or Job.
                owner.sender.stop().unwrap();
            },
        )
        .unwrap();

    assert_eq!(owner.wake_count, 1);
    assert!(owner.observed_deadline.unwrap() >= deadline);
    assert!(
        owner.observed_deadline.unwrap().duration_since(started_at) >= Duration::from_millis(5)
    );
    assert!(owner.paused_fixture);
    assert_eq!(
        before,
        LogicalTime {
            ticks: 120,
            ticks_per_second: 10
        }
    );
    assert_eq!(owner.checkpoint.state().logical_time, before);
    assert_eq!(owner.checkpoint.state().timers[0], due_timer);
    assert!(due_timer.due.ticks > before.ticks);
    assert_eq!(
        owner.inputs,
        vec![
            (AdmissionSequence(1), first),
            (AdmissionSequence(2), second)
        ]
    );
    assert_eq!(outcome.reduced_inputs, 2);
    assert!(!sender.usage().unwrap().accepting);
}

#[test]
fn stop_notification_cancels_future_wake_and_drains_admitted_input() {
    let (sender, actor) = bounded_inbox::<GameInput>();
    let current = checkpoint(timer_state(ExecutionMode::Replay));
    let before = current.state().logical_time;
    let entered = Arc::new(Barrier::new(2));
    let resume = Arc::new(Barrier::new(2));
    let (owner_entered, owner_resume) = (entered.clone(), resume.clone());
    let already_waited = Arc::new(AtomicBool::new(false));
    let check_once = already_waited.clone();
    let producer = sender.clone();
    let input = fixture_model::action();
    let mut owner = PausedOwner {
        sender,
        checkpoint: current,
        paused_fixture: true,
        wake_at: Some(Instant::now() + Duration::from_secs(3600)),
        wake_count: 0,
        observed_deadline: None,
        inputs: Vec::new(),
    };
    let thread = std::thread::spawn(move || {
        let outcome = actor
            .run_with_owner_wake(
                &mut owner,
                |owner| {
                    if !check_once.swap(true, Ordering::SeqCst) {
                        owner_entered.wait();
                        owner_resume.wait();
                    }
                    owner.wake_at
                },
                |_| panic!("stop notification cancels a future owner wake"),
            )
            .unwrap();
        (owner, outcome)
    });

    entered.wait();
    assert!(producer.try_submit(input.clone()).is_ok());
    producer.stop().unwrap();
    resume.wait();
    let (owner, outcome) = thread.join().unwrap();

    assert_eq!(owner.wake_count, 0);
    assert!(owner.observed_deadline.is_none());
    assert!(owner.paused_fixture);
    assert_eq!(owner.checkpoint.state().logical_time, before);
    assert_eq!(owner.inputs, vec![(AdmissionSequence(1), input)]);
    assert_eq!(outcome.reduced_inputs, 1);
    assert!(!producer.usage().unwrap().accepting);
}

#[test]
fn checkpoint_retains_timer_identity_generation_due_source_status_and_execution_modes() {
    for mode in [
        ExecutionMode::Live,
        ExecutionMode::PreparedOnly,
        ExecutionMode::Replay,
    ] {
        let canonical = checkpoint(timer_state(mode));
        assert_eq!(canonical.state().mode, mode);
        assert_eq!(canonical.state().timers.len(), 2);
        let first = &canonical.state().timers[0];
        let second = &canonical.state().timers[1];
        assert_ne!(first.id, second.id);
        assert_eq!(first.generation, second.generation);
        assert_eq!(first.basis, canonical.basis());
        assert_eq!(first.due.ticks, 130);
        assert_eq!(first.source, fixture_model::rule());
        assert_eq!(first.status, DurableStatus::Pending);
        assert_eq!(second.due.ticks, 140);
        assert_eq!(second.status, DurableStatus::Cancelled);

        let intent = &canonical.state().intents[0];
        assert_eq!(intent.basis, canonical.basis());
        assert_eq!(
            intent.operation,
            OperationId::from_bytes(&[84; 16]).unwrap()
        );
        assert_eq!(intent.job, None);
        assert_eq!(intent.timer, Some(first.id));
        assert_eq!(intent.generation, first.generation);
        assert_eq!(intent.status, DurableStatus::Pending);
    }
}

#[test]
fn checkpoint_rejects_invalid_timer_generation_time_unit_and_stale_basis() {
    let mut invalid_generation = timer_state(ExecutionMode::Replay);
    invalid_generation.timers[0].generation = 0;
    assert!(matches!(
        fixture_model::checkpoint(invalid_generation),
        Err(CheckpointError::InvalidIntent)
    ));

    let mut invalid_intent_generation = timer_state(ExecutionMode::Replay);
    invalid_intent_generation.intents[0].generation = 0;
    assert!(matches!(
        fixture_model::checkpoint(invalid_intent_generation),
        Err(CheckpointError::InvalidIntent)
    ));

    let mut invalid_time = timer_state(ExecutionMode::Replay);
    invalid_time.logical_time.ticks_per_second = 0;
    assert!(matches!(
        fixture_model::checkpoint(invalid_time),
        Err(CheckpointError::InvalidTime)
    ));

    let current = checkpoint(timer_state(ExecutionMode::Replay));
    let mut stale_basis = current.basis();
    stale_basis.revision = fixture_model::revision(2, 9);
    assert!(matches!(
        current.validate_resume(stale_basis, &fixture_model::pins()),
        Err(CheckpointError::StaleBasis)
    ));
}

#[test]
fn client_command_validator_refuses_timer_and_job_completion_inputs() {
    let current = checkpoint(timer_state(ExecutionMode::Live));
    let timer = GameInput::Timer(TimerExpiry {
        basis: current.basis(),
        timer: current.state().timers[0].id,
        generation: current.state().timers[0].generation,
        observed_time: current.state().logical_time,
    });
    let job = GameInput::Job(JobCompletion {
        basis: current.basis(),
        operation: OperationId::from_bytes(&[86; 16]).unwrap(),
        job: JobId::from_bytes(&[87; 16]).unwrap(),
        generation: 4,
        outcome: JobOutcome::Failed(NativeFailure::Unavailable),
    });

    assert_client_input_refused(&current, &timer);
    assert_client_input_refused(&current, &job);
    assert_eq!(current.state().logical_time.ticks, 120);
    assert_eq!(current.state().timers[0].status, DurableStatus::Pending);
}

#[test]
fn saved_contract_is_byte_equal_to_the_rust_literal() {
    assert_eq!(include_str!("timer_clock_contract.json"), CONTRACT_LITERAL);
}
