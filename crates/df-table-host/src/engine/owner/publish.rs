//! Publication: the only place the published table is replaced.
//!
//! Four paths publish: a batch or a forced change that committed (`publish_committed`), a batch
//! whose table is unchanged (`publish_unchanged`: equal `durable_hash`, no write, published so the
//! notices, views and reports change as before), and parked work that committed or was unchanged
//! (the same two). The order after a commit is: swap the table, the staged events reach the log,
//! each input finishes in the queue, each narration is asked for, each committed resource request
//! goes to the broker, and last the replies are built with the commit's id.
//!
//! What a reply may show is not decided here: a delivery is checked against the fence state at the
//! moment it is built (`DeliveryFilter`), so an update that arrived while the write was out still
//! applies to the output of that write.

use df_table::envelope::{EngineInput, InputOrigin};
use df_table::owner_queue::ServedInput;
use df_table::pipeline::PipelineTable;
use df_table::private_data::LengthClass;

use crate::engine::audit::EngineAudit;
use crate::engine::report::{CommitDisposition, TurnReport};
use crate::engine::turn::TurnContext;

use super::Owner;
use super::batch::{PendingTurn, turn_report};
use super::save::Saved;

impl Owner {
    /// Publishes a table whose commit is durable: path one (and path three, a forced change).
    pub(super) fn publish_committed(&mut self, table: PipelineTable, saved: &Saved, inputs: usize) {
        self.committed = table;
        self.stats.commits += 1;
        self.stats.last_bytes = Some(saved.bytes);
        self.audit(EngineAudit::Committed {
            commit: saved.commit.get(),
            revision: saved.commit.get(),
            generation: saved.generation,
            inputs,
            bytes: saved.bytes,
            ms: saved.ms,
            build_ms: saved.build_ms,
            policy: self.config.policy.key(),
        });
    }

    /// Publishes a table equal to the published one in everything a restart keeps: path two.
    /// What the views show is not worth a checkpoint by itself, so no write was made.
    pub(super) fn publish_unchanged(&mut self, table: PipelineTable, inputs: usize) {
        self.committed = table;
        self.audit(EngineAudit::NothingToCommit { inputs });
    }

    /// Sends to the broker the resource requests the commit recorded, each under the correlation
    /// of the input that asked, and tells the rules owner which reservations the commit released.
    /// A refused batch leaves no request at the broker and releases nothing, which is why this
    /// waits for the commit.
    pub(super) fn issue_committed_requests(&mut self) {
        let ctx = TurnContext {
            registry: &self.registry,
            catalog: &self.catalog,
            settings: &self.config.settings,
            limits: &self.config.limits,
            adapters: &self.adapters,
            sink: &*self.sink,
            machine_surface: self.config.story,
        };
        let committed = &mut self.committed;
        // A pipeline that cannot be built was reported when the batch ran.
        let _ = ctx.with_pipeline(|pipeline| pipeline.issue_requests(committed));
    }

    /// Ends every input of a batch that was saved: its staged events reach the log, the queue
    /// frees its seat, a narration is asked for, a result of the broker that no machine takes is
    /// dropped, and the report carries the commit and the view.
    pub(super) fn release(
        &mut self,
        pending: Vec<PendingTurn>,
        disposition: &CommitDisposition,
    ) -> Vec<TurnReport> {
        let mut reports = Vec::with_capacity(pending.len());
        for turn in pending {
            turn.result.release_events(&*self.sink);
            self.end_in_queue(&turn.served, turn.result.record.outcome);
            self.audit_served(&turn, turn.result.record.outcome);
            self.take_unconsumed_result(&turn.served);
            let narration = self.narrate(&turn);
            let mut report = turn_report(&turn, disposition, self.revision(), narration);
            report.view = turn.view;
            reports.push(report);
        }
        self.remember_turns(&reports);
        reports
    }

    /// A resource result no machine consumes yet is taken out of the broker, so it is not kept for
    /// nobody (the broker's own line says how the request ended).
    fn take_unconsumed_result(&self, served: &ServedInput) {
        if let InputOrigin::Engine(EngineInput::ResourceResult { handle, .. }) =
            served.envelope.origin()
        {
            // A request that failed has no result to take.
            let _ = self.adapters.broker.hub.take_result(*handle);
        }
    }

    /// NARRATE: after the commit, for a turn that asked for it. The narrator answers and the
    /// pipeline qualifies the answer against the clock; it never changes game state.
    fn narrate(&mut self, turn: &PendingTurn) -> Option<LengthClass> {
        let job = turn.result.narration_job.as_ref()?;
        let shown_at_ms = self.now_ms();
        let answer = self
            .adapters
            .narrator
            .narrate(job.correlation, &job.committed);
        let ctx = TurnContext {
            registry: &self.registry,
            catalog: &self.catalog,
            settings: &self.config.settings,
            limits: &self.config.limits,
            adapters: &self.adapters,
            sink: &*self.sink,
            machine_surface: self.config.story,
        };
        let committed = &mut self.committed;
        let attached = ctx
            .with_pipeline(|pipeline| {
                pipeline.attach_narration(committed, job, shown_at_ms, answer)
            })
            .ok()
            .flatten();
        attached.map(|narration| LengthClass::of_length(narration.expose().chars().count()))
    }
}
