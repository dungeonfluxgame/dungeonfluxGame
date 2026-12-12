use std::sync::{Arc, OnceLock};

use df_table::ports::{Clock, EventSink};
use df_table::testkit::ManualClock;

use super::fixtures::{
    boundary_failed, dice_drawn, operation_of, received, spawned, step_finished,
};
use super::{
    AttributeValue, DegradedNotice, EventLevel, HistoryFilter, HostEventSink, LossCause, Losses,
    MemoryOutlet, ObservedRecord, OutletError, OutletStatus, RecordClass, RecordOutlet,
    RecordSeverity, compose_shared_path,
};
use crate::event_log::EventLog;

fn sink() -> (HostEventSink, Arc<EventLog>, Arc<ManualClock>) {
    let log = Arc::new(EventLog::default());
    let clock = Arc::new(ManualClock::starting_at(5_000));
    (
        HostEventSink::new(Arc::clone(&log), clock.clone()),
        log,
        clock,
    )
}

/// The texts of the log's lines that start with `prefix`.
fn lines_starting(log: &EventLog, prefix: &str) -> Vec<String> {
    log.newest(100)
        .into_iter()
        .map(|line| line.text)
        .filter(|text| text.starts_with(prefix))
        .collect()
}

/// An outlet that takes every record and then loses the class A ones, as a writer that fails
/// after `accept` would: it counts the loss and tells the sink's notice, as the spool's writer
/// does.
#[derive(Default)]
struct LosingOutlet {
    losses: Losses,
    notice: OnceLock<Arc<DegradedNotice>>,
}

impl RecordOutlet for LosingOutlet {
    fn name(&self) -> &'static str {
        "spool"
    }

    fn accept(&self, record: &ObservedRecord) -> Result<(), OutletError> {
        if record.class == RecordClass::Always {
            self.losses.record(record.class);
            if let Some(notice) = self.notice.get() {
                notice.first_loss("spool", LossCause::WriteFailed, self.losses.always());
            }
        }
        Ok(())
    }

    fn watch_losses(&self, notice: Arc<DegradedNotice>) {
        let _ = self.notice.set(notice);
    }

    fn status(&self, _now_ms: u64) -> OutletStatus {
        OutletStatus {
            name: "spool".to_owned(),
            accepted: 0,
            confirmed: 0,
            pending: 0,
            lag_ms: 0,
            lost_always: self.losses.always(),
            lost_verbose: self.losses.verbose(),
            evicted: 0,
            unconfirmed: 0,
        }
    }
}

/// An outlet that takes nothing, as a full disk would.
#[derive(Default)]
struct FullOutlet {
    losses: Losses,
}

impl RecordOutlet for FullOutlet {
    fn name(&self) -> &'static str {
        "full"
    }

    fn accept(&self, record: &ObservedRecord) -> Result<(), OutletError> {
        self.losses.record(record.class);
        Err(OutletError::Full)
    }

    fn status(&self, _now_ms: u64) -> OutletStatus {
        OutletStatus {
            name: "full".to_owned(),
            accepted: 0,
            confirmed: 0,
            pending: 0,
            lag_ms: 0,
            lost_always: self.losses.always(),
            lost_verbose: self.losses.verbose(),
            evicted: 0,
            unconfirmed: 0,
        }
    }
}

#[test]
fn one_event_is_one_line_and_one_record_made_from_the_same_value() {
    let (sink, log, clock) = sink();
    let event = received(1);

    sink.record(&event);

    let lines = log.newest(10);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].text, event.render_audit_line());
    let page = sink.query(&HistoryFilter::default(), 10);
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].audit_line, lines[0].text);
    assert_eq!(page.records[0].audit_id, 1);
    assert_eq!(page.records[0].observed_ms, clock.now_ms());
}

#[test]
fn class_a_is_never_filtered_and_class_b_is_counted_when_the_level_leaves_it_out() {
    let (sink, log, _clock) = sink();
    let sink = sink.with_level(EventLevel::Always);

    sink.record(&received(1));
    sink.record(&step_finished(1));
    sink.record(&boundary_failed(1));
    sink.record(&step_finished(2));

    let health = sink.health();
    assert_eq!(health.level, "always");
    assert_eq!((health.seen, health.always, health.verbose), (4, 2, 2));
    assert_eq!(health.filtered_verbose, 2);
    assert_eq!(health.retained, 2);
    assert_eq!(log.newest(10).len(), 2);
    let kept = sink.query(&HistoryFilter::default(), 10);
    assert!(
        kept.records
            .iter()
            .all(|record| record.class == RecordClass::Always)
    );

    sink.set_level(EventLevel::Verbose);
    sink.record(&step_finished(3));
    assert_eq!(sink.health().retained, 3);
    assert_eq!(sink.health().filtered_verbose, 2);
}

#[test]
fn audit_ids_run_in_order_with_no_gap_across_every_event_kind() {
    let (sink, _log, _clock) = sink();
    for event in [received(1), spawned(), dice_drawn(1), step_finished(1)] {
        sink.record(&event);
    }

    let ids: Vec<u64> = sink
        .query(&HistoryFilter::default(), 10)
        .records
        .iter()
        .map(|record| record.audit_id)
        .collect();
    assert_eq!(ids, vec![1, 2, 3, 4]);
}

#[test]
fn the_history_filters_by_area_class_and_operation() {
    let (sink, _log, _clock) = sink();
    for event in [
        received(1),
        step_finished(1),
        received(2),
        spawned(),
        dice_drawn(2),
    ] {
        sink.record(&event);
    }

    let area = HistoryFilter {
        area: Some("input".to_owned()),
        ..HistoryFilter::default()
    };
    assert_eq!(sink.query(&area, 10).matched, 2);
    let verbose = HistoryFilter {
        class: Some(RecordClass::Verbose),
        ..HistoryFilter::default()
    };
    assert_eq!(sink.query(&verbose, 10).records.len(), 1);
    let operation = HistoryFilter {
        operation: Some(operation_of(2)),
        ..HistoryFilter::default()
    };
    let page = sink.query(&operation, 10);
    assert_eq!(page.records.len(), 2);
    assert!(
        page.records
            .iter()
            .all(|record| record.is_about(&operation_of(2)))
    );
}

#[test]
fn a_limit_keeps_the_newest_matches_and_says_how_many_there_were() {
    let (sink, _log, _clock) = sink();
    for turn in 1..=5 {
        sink.record(&received(turn));
    }

    let page = sink.query(&HistoryFilter::default(), 2);

    assert_eq!(page.matched, 5);
    let ids: Vec<u64> = page.records.iter().map(|record| record.audit_id).collect();
    assert_eq!(ids, vec![4, 5]);
}

#[test]
fn the_history_forgets_the_oldest_when_it_is_full_and_counts_what_it_forgot() {
    let log = Arc::new(EventLog::default());
    let sink = HostEventSink::new(log, Arc::new(ManualClock::default()))
        .with_memory(Arc::new(MemoryOutlet::with_bounds(3, usize::MAX)));

    for turn in 1..=5 {
        sink.record(&received(turn));
    }

    let page = sink.query(&HistoryFilter::default(), 10);
    let ids: Vec<u64> = page.records.iter().map(|record| record.audit_id).collect();
    assert_eq!(ids, vec![3, 4, 5]);
    assert_eq!(page.retention.evicted, 2);
    assert_eq!(page.retention.oldest_audit_id, Some(3));
    let health = sink.health();
    assert_eq!((health.retained, health.evicted), (3, 2));
    assert!(
        !health.degraded,
        "keeping within the memory bound is not a loss"
    );
}

#[test]
fn a_sink_without_history_writes_every_line_but_keeps_only_the_newest_record() {
    let log = Arc::new(EventLog::default());
    let sink = HostEventSink::without_history(Arc::clone(&log), Arc::new(ManualClock::default()));

    for turn in 1..=5 {
        sink.record(&received(turn));
    }

    assert_eq!(log.newest(10).len(), 5, "every event is still a line");
    let page = sink.query(&HistoryFilter::default(), 10);
    let ids: Vec<u64> = page.records.iter().map(|record| record.audit_id).collect();
    assert_eq!(ids, vec![5]);
    let health = sink.health();
    assert_eq!((health.retained, health.evicted), (1, 4));
}

#[test]
fn the_history_stays_within_its_byte_bound_but_always_keeps_the_newest_record() {
    let log = Arc::new(EventLog::default());
    let sink = HostEventSink::new(log, Arc::new(ManualClock::default()))
        .with_memory(Arc::new(MemoryOutlet::with_bounds(usize::MAX, 1)));

    sink.record(&received(1));
    sink.record(&received(2));

    let page = sink.query(&HistoryFilter::default(), 10);
    assert_eq!(page.records.len(), 1);
    assert_eq!(page.records[0].audit_id, 2);
}

#[test]
fn an_outlet_that_refuses_is_counted_by_class_and_the_stream_is_degraded_but_the_rest_is_kept() {
    let log = Arc::new(EventLog::default());
    let sink = HostEventSink::new(Arc::clone(&log), Arc::new(ManualClock::default()))
        .with_outlet(Arc::new(FullOutlet::default()));

    sink.record(&received(1));
    sink.record(&step_finished(1));

    let health = sink.health();
    assert_eq!((health.lost_always, health.lost_verbose), (1, 1));
    assert!(health.degraded);
    assert_eq!(health.outlets.len(), 2);
    assert_eq!(health.outlets[1].name, "full");
    assert_eq!(health.retained, 2, "the history still has both");
    let lines: Vec<String> = log.newest(10).into_iter().map(|line| line.text).collect();
    assert_eq!(
        lines.len(),
        3,
        "so does the line log, with the one degraded line"
    );
    assert_eq!(
        lines[1],
        "HOST sink_degraded outlet=full cause=full lost_always=1"
    );
}

#[test]
fn the_health_of_an_untroubled_sink_has_no_lag_and_is_not_degraded() {
    let (sink, _log, clock) = sink();
    let health = sink.health();
    assert_eq!(health.lag_ms, 0);
    assert!(!health.degraded);
    assert_eq!(health.outlets[0].name, "memory");
    clock.advance_ms(40);
    assert_eq!(sink.health().lag_ms, 0, "memory confirms at once");
}

#[test]
fn the_first_class_a_loss_writes_sink_degraded_once_and_later_losses_are_only_counted() {
    let log = Arc::new(EventLog::default());
    let sink = HostEventSink::new(Arc::clone(&log), Arc::new(ManualClock::default()))
        .with_outlet(Arc::new(FullOutlet::default()));

    sink.record(&step_finished(1));
    assert!(
        lines_starting(&log, "HOST sink_degraded").is_empty(),
        "a class B loss is counted, not announced"
    );
    sink.record(&received(1));
    sink.record(&received(2));
    sink.record(&boundary_failed(2));

    assert_eq!(
        lines_starting(&log, "HOST sink_degraded"),
        ["HOST sink_degraded outlet=full cause=full lost_always=1"]
    );
    assert_eq!(sink.health().lost_always, 3);
    assert_eq!(lines_starting(&log, "HOST sink_degraded").len(), 1);
}

#[test]
fn a_loss_an_outlet_finds_after_accepting_is_announced_once_when_found_without_a_health_read() {
    let log = Arc::new(EventLog::default());
    let sink = HostEventSink::new(Arc::clone(&log), Arc::new(ManualClock::default()))
        .with_outlet(Arc::new(LosingOutlet::default()));

    sink.record(&received(1));
    assert_eq!(
        lines_starting(&log, "HOST sink_degraded"),
        ["HOST sink_degraded outlet=spool cause=write_failed lost_always=1"],
        "written when the outlet found the loss, before anyone read the health"
    );

    sink.record(&received(2));
    assert!(sink.health().degraded);
    assert_eq!(lines_starting(&log, "HOST sink_degraded").len(), 1);
}

#[test]
fn a_refusal_and_a_later_loss_after_accept_share_the_one_degraded_line() {
    let log = Arc::new(EventLog::default());
    let sink = HostEventSink::new(Arc::clone(&log), Arc::new(ManualClock::default()))
        .with_outlet(Arc::new(FullOutlet::default()))
        .with_outlet(Arc::new(LosingOutlet::default()));

    sink.record(&received(1));
    sink.record(&received(2));

    assert_eq!(
        lines_starting(&log, "HOST sink_degraded"),
        ["HOST sink_degraded outlet=full cause=full lost_always=1"]
    );
}

#[test]
fn health_has_no_shared_path_part_when_the_sink_has_no_shared_path() {
    let (sink, _log, _clock) = sink();
    assert_eq!(sink.health().shared, None);
}

#[test]
fn deliver_line_extracts_leading_session_real_event_kind_and_severity() {
    let (sink, _log, _clock) = sink();
    sink.deliver_line("session=13701670 NARRATIVE turn_done turn=3");
    sink.deliver_line("session=13701670 HOST media_refused reason=unsigned file=head-3.png");
    sink.deliver_line("session=13701670 SPEND billed kind=text micro_usd=420");
    sink.deliver_line("session=13701670 NARRATIVE turn_failed error=timeout");
    sink.deliver_line("session=13701670 SPEECH key_terms_unavailable error=no_layout");
    sink.deliver_line("session=13701670 TEMPO prepared profiles=5 reused=5 composed=0 failed=0");
    sink.deliver_line("HOST spool failed cause=io");
    sink.deliver_line("NARRATIVE turn_cancelled reason=stopped");
    sink.deliver_line("HOST panic message=boom");
    sink.deliver_line("TEMPO cue_rejected reason=stale");
    sink.deliver_line("NARRATIVE tempo_warning action=signal error=no_table");

    let records = sink.query(&HistoryFilter::default(), 20).records;
    assert_eq!(records.len(), 11);

    let session_attr = |record: &ObservedRecord| {
        record
            .attributes
            .iter()
            .find(|(name, _)| name == "df.session")
            .map(|(_, value)| value.clone())
    };
    let event_attr = |record: &ObservedRecord| {
        record
            .attributes
            .iter()
            .find(|(name, _)| name == "df.event")
            .map(|(_, value)| value.clone())
    };

    assert_eq!(
        session_attr(&records[0]),
        Some(AttributeValue::Text("13701670".to_owned()))
    );
    assert_eq!(records[0].kind, "NARRATIVE.turn_done");
    assert_eq!(
        event_attr(&records[0]),
        Some(AttributeValue::Text("NARRATIVE.turn_done".to_owned()))
    );
    assert_eq!(records[0].severity, RecordSeverity::Info);

    assert_eq!(
        session_attr(&records[1]),
        Some(AttributeValue::Text("13701670".to_owned()))
    );
    assert_eq!(records[1].kind, "HOST.media_refused");
    assert_eq!(records[1].severity, RecordSeverity::Warn);

    assert_eq!(records[2].kind, "SPEND.billed");
    assert_eq!(records[2].severity, RecordSeverity::Info);

    assert_eq!(records[3].kind, "NARRATIVE.turn_failed");
    assert_eq!(records[3].severity, RecordSeverity::Error);

    assert_eq!(records[4].kind, "SPEECH.key_terms_unavailable");
    assert_eq!(records[4].severity, RecordSeverity::Warn);

    assert_eq!(records[5].kind, "TEMPO.prepared");
    assert_eq!(records[5].severity, RecordSeverity::Info);

    assert_eq!(session_attr(&records[6]), None);
    assert_eq!(records[6].kind, "HOST.spool");
    assert_eq!(records[6].severity, RecordSeverity::Error);

    assert_eq!(records[7].kind, "NARRATIVE.turn_cancelled");
    assert_eq!(records[7].severity, RecordSeverity::Warn);

    assert_eq!(records[8].kind, "HOST.panic");
    assert_eq!(records[8].severity, RecordSeverity::Error);

    assert_eq!(records[9].kind, "TEMPO.cue_rejected");
    assert_eq!(records[9].severity, RecordSeverity::Warn);

    assert_eq!(records[10].kind, "NARRATIVE.tempo_warning");
    assert_eq!(records[10].severity, RecordSeverity::Warn);
}

#[test]
fn deliver_line_indexes_session_column_in_sqlite_telemetry_store() {
    let directory = tempfile::TempDir::new().expect("a directory");
    let root = directory.path().join("telemetry");
    let (path, _line) = compose_shared_path(Some(&root));
    let path = path.expect("the shared path opens");
    let sink = HostEventSink::new(
        Arc::new(EventLog::default()),
        Arc::new(ManualClock::starting_at(10_000)),
    )
    .with_outlet(path.outlet());

    sink.deliver_line("session=13701670 NARRATIVE turn_done turn=1");
    sink.deliver_line("session=99887766 HOST media_refused reason=unsigned file=head-3.png");
    path.shutdown(std::time::Duration::from_secs(10))
        .expect("the store drains cleanly");

    let mut reader = df_telemetry::DiagnosticReader::open(&root).expect("read-only reader");
    let filtered = reader
        .query(
            &df_telemetry::QueryFilter {
                session: Some("13701670".to_owned()),
                ..df_telemetry::QueryFilter::default()
            },
            0,
            100,
        )
        .expect("query succeeds");
    assert_eq!(filtered.records.len(), 1);
    assert!(
        filtered.records[0]
            .otlp
            .windows("NARRATIVE.turn_done".len())
            .any(|window| window == b"NARRATIVE.turn_done")
    );
    assert!(
        !filtered.records[0]
            .otlp
            .windows("session13701670".len())
            .any(|window| window == b"session13701670")
    );
    let warn_only = reader
        .query(
            &df_telemetry::QueryFilter {
                session: Some("99887766".to_owned()),
                minimum_severity: Some(13),
                ..df_telemetry::QueryFilter::default()
            },
            0,
            100,
        )
        .expect("severity query succeeds");
    assert_eq!(warn_only.records.len(), 1);
    assert!(
        warn_only.records[0]
            .otlp
            .windows("HOST.media_refused".len())
            .any(|window| window == b"HOST.media_refused")
    );
}
