//! Actor-side command handlers: the swap, cancel, restart, and unload
//! commands, the shared unload path, the idle sweep, and the proxy touch that
//! feeds it. The state, its fields, and the actor loop stay owned by `mod.rs`.

use crate::config::CategoryId;
use crate::ownership::SpawnTicket;
use std::time::{Duration, Instant};

use super::{
    state_last_used, ActorState, Job, JobId, JobKind, JobTimings, Reply, SchedulerError, Slot,
    SwapState, Victim, Waiter,
};

impl ActorState {
    /// Whether `ticket` names an engine a live job has already committed to
    /// release: its ticket is that job's `victim`, one of its queued `victims`,
    /// or one of its queued expert-offload reclaim victims (a reclaim victim is
    /// just as committed from the moment it is planned, or the idle sweep could
    /// evict it between plan and dequeue and produce two ledger deaths for one
    /// release). The occupant stays installed until that release is confirmed
    /// ([`ActorState::commit_victim_release`] is the window's close, and the same
    /// commit terminalizes the victim's own load row), so an
    /// `Already` receipt for it would promise a slot the harness has already
    /// decided to empty. A terminal job is not a commitment: its unconfirmed
    /// victim stays installed on purpose (G12) and a later swap or restart
    /// re-owns the ticket, so `Already` for it is the point-in-time truth.
    /// This predicate is also the single source of the `releasing` value of
    /// the `/har/status` label below, and the one the admission planner calls
    /// to name a committed-release resident as a blocker.
    /// `O(slots x live jobs)` against
    /// the ledger; both counts are tiny.
    pub(super) fn is_committed_release_target(&self, ticket: &SpawnTicket) -> bool {
        self.jobs.iter().any(|(_, job)| {
            !job.terminal
                && (job.victim.as_ref().is_some_and(|v| &v.ticket == ticket)
                    || job.victims.iter().any(|v| &v.ticket == ticket)
                    || job.reclaim.victims.iter().any(|v| &v.ticket == ticket))
        })
    }

    /// The single derivation of the `/har/status` `slots[].state` label
    /// (the only writer is `ActorState::snapshot`).
    /// Rules, in order:
    /// - `releasing`: the slot still shows its occupant and
    ///   [`ActorState::is_committed_release_target`] names that occupant — the
    ///   same predicate the `Already` denial uses, so the label and the
    ///   receipts can never disagree about a committed release. It covers the
    ///   plain unload (the job's own `victim`) and cross-slot eviction victims
    ///   (the loading job's queued `victims`) with one read. The window closes
    ///   at driver-confirmed release; a terminal job is not a commitment
    ///   (G12), so a timed-out release reads `serving`, never a stuck
    ///   `releasing`.
    /// - `serving`: an occupant with no release in flight.
    /// - `loading`: a job attached to a slot that has no occupant yet.
    /// - `empty`: neither an occupant nor a job.
    #[must_use]
    pub(super) fn slot_state(&self, slot: &Slot) -> &'static str {
        match (&slot.occupant, slot.job) {
            (Some(occupant), _) if self.is_committed_release_target(&occupant.ticket) => {
                "releasing"
            }
            (Some(_), _) => "serving",
            (None, Some(_)) => "loading",
            (None, None) => "empty",
        }
    }

    /// Answer both halves of a load command with one outcome: the terminal
    /// reply every caller holds, plus the early-decision waiter when the
    /// command carried one (`/har/load`'s async contract). A send into a closed
    /// channel is a no-op, so a client that hung up never cancels the load.
    fn deliver_load(
        reply: Waiter,
        verdict: Option<Waiter>,
        outcome: Result<Reply, SchedulerError>,
    ) {
        if let Some(verdict) = verdict {
            let _ = verdict.send(match &outcome {
                Ok(reply) => Ok(reply.clone()),
                Err(error) => Err(error.clone()),
            });
        }
        let _ = reply.send(outcome);
    }

    /// One accepted load on the early-decision channel: the job id the caller
    /// polls, and whether it is queued behind other work or already in flight.
    fn accepted(job: JobId, model: String, category: CategoryId, queued: bool) -> Reply {
        Reply::Accepted {
            job,
            model,
            category,
            queued,
        }
    }

    /// Test shim over [`Self::on_swap_verdict`] for the verdict-less call shape;
    /// every production command path arrives through `on_command` with the
    /// caller's verdict channel already decided.
    #[cfg(test)]
    pub(super) fn on_swap(&mut self, model: String, category: CategoryId, reply: Waiter) {
        self.on_swap_verdict(model, category, reply, None);
    }

    pub(super) fn on_swap_verdict(
        &mut self,
        model: String,
        category: CategoryId,
        reply: Waiter,
        verdict: Option<Waiter>,
    ) {
        let Some(entry) = self.catalog.iter().find(|m| m.name == model).cloned() else {
            Self::deliver_load(reply, verdict, Err(SchedulerError::UnknownModel(model)));
            return;
        };
        let slots: Vec<usize> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.category == category)
            .map(|(i, _)| i)
            .collect();
        if slots.is_empty() {
            Self::deliver_load(
                reply,
                verdict,
                Err(Self::invariant_error("the category has at least one slot")),
            );
            return;
        }
        // A4 fix: "already serving" matches name AND category.
        for &s in &slots {
            if let (Some(occupant), None) = (&self.slots[s].occupant, self.slots[s].job) {
                if occupant.model == model {
                    // An occupant a live job has committed to kill is
                    // not "already serving" — the eviction in flight empties
                    // this slot, so `Already` would be a success receipt for an
                    // engine the harness has decided to destroy (DOCTRINE 3:
                    // never a receipt for the outcome it undid). Fall through:
                    // the queue and replace path below takes this slot's real
                    // place and the reply describes a real engine.
                    if self.is_committed_release_target(&occupant.ticket) {
                        tracing::info!(
                            %model,
                            ?category,
                            port = occupant.port,
                            slot = self.slots[s].index,
                            "swap of an occupant committed to eviction: not answering \
                             Already, taking a real queue place instead"
                        );
                        continue;
                    }
                    // An occupant that installed with no id is
                    // not sentenced to it — every resolve re-runs discovery
                    // (contract on [`ActorState::install`]). The reply itself
                    // stays the current state: a load never waits on a probe.
                    let retry = occupant.serve_id.is_none().then(|| occupant.ticket.clone());
                    // `Already` is a terminal answer on both channels: there is
                    // nothing to poll, the serve is already up.
                    Self::deliver_load(
                        reply,
                        verdict,
                        Ok(Reply::Already {
                            model: occupant.model.clone(),
                            category,
                            port: occupant.port,
                            serve_id: occupant.serve_id.clone(),
                        }),
                    );
                    if let Some(ticket) = retry {
                        self.retry_serve_id(ticket);
                    }
                    return;
                }
            }
        }
        // An identical in-flight load gets the waiter attached, not a race.
        for &s in &slots {
            if let Some(job_id) = self.slots[s].job {
                if let Some(job) = self.jobs.get(&job_id) {
                    if job.kind == JobKind::Load && job.model == model && !job.terminal {
                        if let Some(job) = self.jobs.get_mut(&job_id) {
                            job.waiters.push(reply);
                        }
                        // The repeat joins a load already in flight: the decision
                        // point already happened, so the early answer is immediate.
                        if let Some(verdict) = verdict {
                            let _ =
                                verdict.send(Ok(Self::accepted(job_id, model, category, false)));
                        }
                        return;
                    }
                }
            }
        }
        // The same attach rule for a parked load: a parked row is not on a slot
        // (it lives in `pending` while the slot keeps its running job), so the
        // loop above cannot see it, and a repeat for the same model must not
        // supersede its own in-flight twin — the idempotency contract says a
        // repeat while a load is in flight joins that load, never mints a
        // second row. A different model still falls to the park-and-supersede
        // path below, which is exactly what it is for.
        for &s in &slots {
            if let Some(&job_id) = self.pending.get(&s) {
                if let Some(job) = self.jobs.get(&job_id) {
                    if job.kind == JobKind::Load
                        && !job.terminal
                        && job.model == model
                        && job.category == category
                    {
                        if let Some(job) = self.jobs.get_mut(&job_id) {
                            job.waiters.push(reply);
                        }
                        // Joining a parked row: the honest early answer is
                        // `queued`, the same verdict the row itself got.
                        if let Some(verdict) = verdict {
                            let _ = verdict.send(Ok(Self::accepted(job_id, model, category, true)));
                        }
                        return;
                    }
                }
            }
        }
        // Target: an empty slot first, else the LRU occupied one, else supersede.
        // A slot holding a parked row is not an offer either:
        // a gate-parked row sits on a slot that shows neither job
        // nor occupant, and arming a second load on it would silently break the
        // wait. A different model instead takes the park-and-supersede path
        // below, which answers the parked row exactly like a busy slot's does.
        let idle = |s: usize| self.slots[s].job.is_none() && !self.pending.contains_key(&s);
        let target = slots
            .iter()
            .copied()
            .find(|&s| idle(s) && self.slots[s].occupant.is_none())
            .or_else(|| {
                slots.iter().copied().filter(|&s| idle(s)).min_by_key(|&s| {
                    self.slots[s]
                        .occupant
                        .as_ref()
                        .map_or(Instant::now(), |o| o.loaded_at)
                })
            });
        match target {
            Some(target) => self.begin_load_verdict(target, entry, vec![reply], verdict),
            None => {
                // Every slot runs a job or parks a row: cancel the oldest, park
                // this load. A slot whose queue place is free of any job
                // (a gate-parked row waits there) is
                // taken
                // first: superseding a row that never started is the lighter
                // replacement, and the different model never silently steals a
                // parked row's place while an in-flight load could be killed
                // instead. A parked row behind a running job stays under that
                // job's slot exactly as before.
                let Some(target) = slots
                    .iter()
                    .copied()
                    .filter(|&s| self.slots[s].job.is_none() && self.pending.contains_key(&s))
                    .min_by_key(|&s| {
                        self.pending
                            .get(&s)
                            .and_then(|j| self.jobs.get(j))
                            .map_or(Instant::now(), |j| j.t0)
                    })
                    .or_else(|| {
                        slots.iter().copied().min_by_key(|&s| {
                            self.slots[s]
                                .job
                                .and_then(|j| self.jobs.get(&j))
                                .map_or(Instant::now(), |j| j.t0)
                        })
                    })
                else {
                    Self::deliver_load(
                        reply,
                        verdict,
                        Err(Self::invariant_error("the category has at least one slot")),
                    );
                    return;
                };
                // The parked load gets its ledger row now, not when it starts: a
                // queued load must be visible at `/har/jobs` while its caller waits
                // One queue place per slot, so the load it
                // replaces is answered and terminalized rather than left stranded.
                let queued = self.register_queued_load(target, &entry, vec![reply]);
                if let Some(old) = self.pending.insert(target, queued) {
                    self.finish_queued_load(
                        old,
                        Err(SchedulerError::Cancelled(
                            "superseded by a newer load before it started".to_string(),
                        )),
                        "cancelled",
                    );
                }
                // Superseding a gate-parked row on a free slot just armed `queued`
                // there (the terminal funnel re-gates a row whose slot came
                // free): the cancel below targets the job the slot
                // ran before this command, never the row this command just
                // started. A busy slot keeps its running job under this check -
                // it is a different id than `queued`, exactly as before.
                if let Some(job_id) = self.slots[target].job.filter(|&j| j != queued) {
                    self.cancel_job(job_id, "superseded by a newer load");
                }
                // The park verdict is this command's decision point: the row is
                // registered and queued behind the work holding the slot, and its
                // receipt rides the ledger like every other load's.
                if let Some(verdict) = verdict {
                    let _ = verdict.send(Ok(Self::accepted(queued, model, category, true)));
                }
            }
        }
    }

    pub(super) fn on_cancel(&mut self, job_id: JobId, reply: Waiter) {
        match self.jobs.get(&job_id) {
            Some(job) if job.terminal => {
                let _ = reply.send(Ok(Reply::Done));
            }
            Some(_) => {
                self.cancel_job(job_id, "cancelled by request");
                let _ = reply.send(Ok(Reply::Done));
            }
            None => {
                let _ = reply.send(Err(SchedulerError::UnknownJob(job_id)));
            }
        }
    }

    /// The crash-retry primitive: kill the (dead) occupant of `model`'s slot and
    /// load it fresh. Reuses the standard replacement path — the dead occupant
    /// becomes the victim, so release + settle + spawn all run normally.
    ///
    /// `failed_port` is the engine the caller's forward refused on — the
    /// corpse it witnessed. A second `Restart` for the same model can arrive after
    /// the first retry already reloaded it and installed a successor: when the
    /// occupant serves a port other than the refused one, it is a different, live
    /// generation, and `begin_load` would book it as the victim of a crash that is
    /// already recovered (evicting the successor mid-generation). Answer that
    /// command through the plain swap path — which replies `Already` for the
    /// successor, or queues honestly when a release of it is already committed.
    /// Residual: a port allocator that hands the successor the corpse's exact port
    /// is indistinguishable from a restart of the very generation that died, and
    /// the reload proceeds; closing that corner needs port + generation identity,
    /// which the command does not carry.
    pub(super) fn on_restart_verdict(
        &mut self,
        model: String,
        category: CategoryId,
        failed_port: u16,
        reply: Waiter,
        verdict: Option<Waiter>,
    ) {
        let Some(entry) = self.catalog.iter().find(|m| m.name == model).cloned() else {
            Self::deliver_load(reply, verdict, Err(SchedulerError::UnknownModel(model)));
            return;
        };
        let slot = self.slots.iter().position(|s| {
            s.category == category
                && s.job.is_none()
                && s.occupant.as_ref().is_some_and(|o| o.model == model)
        });
        match slot {
            Some(slot) => {
                let Some(occupant_port) = self.slots[slot].occupant.as_ref().map(|o| o.port) else {
                    Self::deliver_load(
                        reply,
                        verdict,
                        Err(Self::invariant_error("the matched slot has an occupant")),
                    );
                    return;
                };
                if occupant_port != failed_port {
                    tracing::info!(
                        %model,
                        ?category,
                        failed_port,
                        port = occupant_port,
                        "crash-retry for a port the slot no longer serves: a previous \
                         retry already reloaded this model; answering the swap, not \
                         reaping the successor"
                    );
                    self.on_swap_verdict(model, category, reply, verdict);
                } else {
                    self.begin_load_verdict(slot, entry, vec![reply], verdict);
                }
            }
            None => {
                // Already reaped (idle sweep) or never loaded: a plain load covers it.
                self.on_swap_verdict(model, category, reply, verdict);
            }
        }
    }

    /// Terminalize a resident the proxy witnessed dead. The caller is
    /// the proxy's exhausted crash-retry arm — the port refused a second
    /// connection after the reload had already installed a successor, so the
    /// slot's occupant is a corpse by witness. The command arms the one
    /// standard release path for that slot (`begin_unload_slot`, note
    /// `engine died`): the reap runs under the occupant's own ticket, the slot
    /// frees at the driver-confirmed release, and the victim's owning load row
    /// terminalizes at the same commit point ([`ActorState::commit_victim_release`])
    /// — so `/har/status` never goes on reporting a resident nobody
    /// can reach, and the next load replaces it.
    ///
    /// The match is the identity the witness carries — `model` + `category` +
    /// the occupant's own `port`, and a slot no live job owns: a slot behind an
    /// in-flight job belongs to that job (the second-generation posture), a different
    /// port is a different generation, and no other resident is ever touched.
    /// The reply is the acceptance ledger every unload-class command gives
    /// what the actor actually armed, never a blanket
    /// acceptance while nothing moved.
    pub(super) fn on_report_dead_engine(
        &mut self,
        model: String,
        category: CategoryId,
        dead_port: u16,
        reply: Waiter,
    ) {
        let slot = self.slots.iter().position(|s| {
            s.category == category
                && s.job.is_none()
                && s.occupant
                    .as_ref()
                    .is_some_and(|o| o.model == model && o.port == dead_port)
        });
        match slot {
            Some(slot) => {
                tracing::warn!(
                    %model,
                    ?category,
                    port = dead_port,
                    slot = self.slots[slot].index,
                    "the proxy's forward refused a second connection to this resident: \
                     terminalizing the dead engine"
                );
                if self.begin_unload_slot(slot, "engine died") {
                    let _ = reply.send(Ok(Reply::Unloaded {
                        unloading: 1,
                        jobs_cancelled: 0,
                    }));
                } else {
                    let _ =
                        reply.send(Err(Self::invariant_error("begin unload for a dead engine")));
                }
            }
            None => {
                // The witness is stale or the slot moved on: a successor on
                // another port, a job already replacing this one, or a slot
                // already empty. None of those is this command's to reap;
                // answering `Done`-honestly keeps the report idempotent.
                tracing::info!(
                    %model,
                    ?category,
                    port = dead_port,
                    "a death report for a port no job-free slot of this category serves: \
                     nothing to terminalize"
                );
                let _ = reply.send(Ok(Reply::Unloaded {
                    unloading: 0,
                    jobs_cancelled: 0,
                }));
            }
        }
    }

    pub(super) fn on_unload(&mut self, category: CategoryId, reply: Waiter) {
        let targets: Vec<usize> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.category == category)
            .map(|(i, _)| i)
            .collect();
        self.unload_slots(targets, reply);
    }

    /// Unload one model's slot; a loading swap for it is cancelled first and
    /// the slot is unloaded after that cancel terminalizes. A loading slot has no
    /// occupant yet — the in-flight job's model is the only way to find it
    /// (unload during load = cancel, cleanup completes). A load queued on the model
    /// counts as a target too, so the row the operator can see is the row the command
    /// removes.
    pub(super) fn on_unload_model(&mut self, model: &str, reply: Waiter) {
        let targets: Vec<usize> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                s.occupant.as_ref().is_some_and(|o| o.model == model)
                    || s.job
                        .is_some_and(|j| self.jobs.get(&j).is_some_and(|job| job.model == model))
            })
            .map(|(i, _)| i)
            .collect();
        let queued: Vec<usize> = self
            .pending
            .iter()
            .filter(|(_, queued)| {
                self.jobs
                    .get(queued)
                    .is_some_and(|job| job.model == model && !job.terminal)
            })
            .map(|(slot, _)| *slot)
            .collect();
        let mut targets: Vec<usize> = targets.into_iter().chain(queued).collect();
        targets.sort_unstable();
        targets.dedup();
        self.unload_slots(targets, reply);
    }

    /// Unload every occupied slot; loading jobs are cancelled, and the slot
    /// they still leave occupied is unloaded when the cancel terminalizes. A slot
    /// holding only a parked row is a target too: the
    /// row is
    /// the load the operator can see waiting, and an Unload All that skipped it
    /// would let it re-gate onto the card the very same gesture just emptied -
    /// the same "the row the command can see is the row the command removes"
    /// contract `on_unload_model` gives a queued row.
    pub(super) fn on_unload_all(&mut self, reply: Waiter) {
        let targets: Vec<usize> = (0..self.slots.len())
            .filter(|&i| {
                self.slots[i].occupant.is_some()
                    || self.slots[i].job.is_some()
                    || self.pending.contains_key(&i)
            })
            .collect();
        self.unload_slots(targets, reply);
    }

    /// Shared unload path: free slots start an unload job; a slot with an in-flight
    /// job has that job cancelled **and** — when it still holds an occupant — unloaded
    /// the moment the cancellation terminalizes (an unload means
    /// cancel *and* unload, never either/or). The occupant survives a cancelled swap
    /// whenever the swap's release was never confirmed (the committed-release rule
    /// keeps an engine
    /// nobody proved dead installed), so cancelling alone can leave the model loaded
    /// and serving while the caller is told `Done`. A load parked on a targeted slot
    /// is dropped here too: an operator's unload must never be followed by the load
    /// they abandoned starting on the slot it just freed.
    /// The reply reports the facts the command moved (`Reply::Unloaded`)
    /// — never a blanket acceptance while nothing moved. A
    /// repeat command therefore moves nothing it can report: re-arming a slot
    /// already armed behind the same job is a set no-op, and
    /// cancelling a job that already carries `CancelRequested` cancels nothing
    /// new. Cancelling an in-flight UNLOAD job is not a `jobs_cancelled` fact
    /// either: it removes an unloading commitment rather than a load, and the
    /// re-armed release rides `unloading`.
    fn unload_slots(&mut self, slots: Vec<usize>, reply: Waiter) {
        let mut unloading = 0usize;
        let mut jobs_cancelled = 0usize;
        for slot in slots {
            if let Some(queued) = self.pending.remove(&slot) {
                self.finish_queued_load(
                    queued,
                    Err(SchedulerError::Cancelled(
                        "unloaded by request before it started".to_string(),
                    )),
                    "cancelled",
                );
                jobs_cancelled += 1;
            }
            match self.slots[slot].job {
                Some(job_id) => {
                    let (job_live, cancels_a_fresh_load) = self
                        .jobs
                        .get(&job_id)
                        .map(|job| {
                            (
                                !job.terminal,
                                !job.terminal
                                    && job.kind == JobKind::Load
                                    && job.state != SwapState::CancelRequested,
                            )
                        })
                        .unwrap_or((false, false));
                    // Flagged before the cancel: it may terminalize the job inline,
                    // and that finish is exactly where the flag is consumed. The
                    // set's answer IS the count: only a slot not armed until now
                    // gained a commitment from this command.
                    if job_live
                        && self.slots[slot].occupant.is_some()
                        && self.unload_after_finish.insert(slot)
                    {
                        unloading += 1;
                    }
                    if cancels_a_fresh_load {
                        jobs_cancelled += 1;
                    }
                    self.cancel_job(job_id, "unloaded by request");
                }
                None => {
                    if self.slots[slot].occupant.is_some()
                        && self.begin_unload_slot(slot, "unloaded")
                    {
                        unloading += 1;
                    }
                }
            }
        }
        let _ = reply.send(Ok(Reply::Unloaded {
            unloading,
            jobs_cancelled,
        }));
    }

    /// Starts one unload job for a specific slot (`note` becomes the job outcome:
    /// "unloaded" for operator/eviction paths, "idle timeout" for the sweep).
    pub(super) fn begin_unload_slot(&mut self, slot: usize, note: &str) -> bool {
        let (job_id, category, victim) = match self.slots.get(slot) {
            Some(slot_state) => {
                let Some(occupant) = slot_state.occupant.as_ref() else {
                    tracing::error!(
                        slot = slot_state.index,
                        "scheduler invariant violation: an unload was asked for an empty slot"
                    );
                    return false;
                };
                let victim = Victim {
                    model: occupant.model.clone(),
                    ticket: occupant.ticket.clone(),
                    slot,
                    evicted: false,
                    cost: occupant.need.0,
                    card_id: occupant.card_id.clone(),
                };
                (JobId(self.next_job), slot_state.category, victim)
            }
            None => {
                tracing::error!(
                    slot,
                    "scheduler invariant violation: an unload named a missing slot"
                );
                return false;
            }
        };
        self.next_job += 1;
        let job = Job {
            kind: JobKind::Unload,
            // An unload row never stands before the admission gate: no rung.
            path: None,
            model: victim.model.clone(),
            engine: String::new(),
            category,
            state: SwapState::Idle,
            terminal: false,
            outcome: None,
            error: None,
            need: None,
            // An unload row books neither resource: it never stands before a
            // gate, and both in-flight sums count `Load` rows only. The tag
            // is the inert default, never a claim about the departing row.
            resource: crate::model::Resource::Gpu,
            ram_need: None,
            cost: crate::model::CostClass::Fixed,
            vram_gate: crate::model::VramGate::default(),
            load_timeout_s: None,
            gate_target: None,
            free_at_admit: None,
            observed_at_admit: None,
            release_first: false,
            container: None,
            timings: JobTimings::default(),
            t0: Instant::now(),
            waiters: Vec::new(),
            // Only a load command registers early-decision waiters, and only the
            // load registration carries them: an unload row never has one.
            verdict_waiters: Vec::new(),
            port: None,
            serve_id: None,
            tasks: Vec::new(),
            spawned: None,
            readiness: None,
            measured: None,
            victim: Some(victim),
            victims: Vec::new(),
            reclaim: super::Reclaim::default(),
            victims_released: Vec::new(),
            released_cost: 0.0,
            holder_released_cost: 0.0,
            other_need_at_admit: 0.0,
            note: Some(note.to_string()),
            warnings: Vec::new(),
            slot: Some(slot),
            card_id: None,
            gpu_placement: crate::model::GpuPlacement::Auto,
            // Unload rows queue against an occupant, not a file: nothing to compare.
            queue_fingerprint: None,
        };
        self.jobs.insert(job_id, job);
        if let Some(slot_state) = self.slots.get_mut(slot) {
            slot_state.job = Some(job_id);
        } else {
            self.jobs.remove(&job_id);
            tracing::error!(
                slot,
                "scheduler invariant violation: a slot vanished during unload setup"
            );
            return false;
        }
        if !self.step(job_id, SwapState::Admit)
            || !self.step(job_id, SwapState::Quiesce)
            || !self.step(job_id, SwapState::Dispose)
        {
            if let Some(slot_state) = self.slots.get_mut(slot) {
                if slot_state.job == Some(job_id) {
                    slot_state.job = None;
                }
            }
            self.jobs.remove(&job_id);
            return false;
        }
        self.spawn_kill_confirm(job_id)
    }

    /// The idle sweep (tick-driven): every occupied, job-free slot whose
    /// category has `idle_timeout_s > 0` and whose model has been unused for the
    /// threshold starts an unload. WORK defaults to 0 (never idles); config is king.
    /// An occupant a live job has already committed to release is skipped: a
    /// cross-slot victim's slot stays job-free while that release runs, and a
    /// second unload behind it would name two causes of death for one model.
    pub(super) fn on_tick(&mut self) {
        let now = Instant::now();
        let due: Vec<usize> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| {
                let (Some(occupant), None) = (&slot.occupant, slot.job) else {
                    return false;
                };
                // A live proxied request is activity, whatever its start time:
                // the proxy holds a lease for the stream's whole life.
                if self
                    .in_flight
                    .get(&occupant.model)
                    .is_some_and(|count| *count > 0)
                {
                    return false;
                }
                // Same window [`ActorState::is_committed_release_target`]
                // guards in `on_swap`: the sweep's `job.is_none()` spare
                // never covers a cross-slot victim, so consult the commitment.
                if self.is_committed_release_target(&occupant.ticket) {
                    return false;
                }
                let Some(timeout) = self
                    .cfg
                    .categories
                    .iter()
                    .find(|cat| cat.id == slot.category)
                    .map(|cat| cat.idle_timeout_s)
                    .filter(|timeout| *timeout > 0)
                else {
                    return false;
                };
                now.duration_since(state_last_used(occupant, &self.last_used))
                    >= Duration::from_secs(timeout)
            })
            .map(|(index, _)| index)
            .collect();
        for slot in due {
            let model = self.slots[slot]
                .occupant
                .as_ref()
                .map(|o| o.model.clone())
                .unwrap_or_default();
            tracing::info!(slot = self.slots[slot].index, category = %self.slots[slot].category, %model,
                "idle timeout reached; unloading");
            self.begin_unload_slot(slot, "idle timeout");
        }
    }

    /// Records a proxy-side use of `model` (last-use input for the idle sweep).
    pub(super) fn touch_model(&mut self, model: &str) {
        self.last_used.insert(model.to_string(), Instant::now());
    }

    /// Records a proxied request's start for `model` (idle-sweep guard). The
    /// proxy holds the lease until the stream ends, so a live request is never
    /// "idle" however old its start.
    pub(super) fn begin_request(&mut self, model: &str) {
        *self.in_flight.entry(model.to_string()).or_insert(0) += 1;
    }

    /// Records a proxied request's end: the count falls and the idle clock
    /// restarts, so the threshold counts idleness after the request. A missing
    /// begin (a dropped actor or a raced lease) is clamped at 0, never an
    /// underflow.
    pub(super) fn end_request(&mut self, model: &str) {
        if let Some(count) = self.in_flight.get_mut(model) {
            *count = count.saturating_sub(1);
        }
        if self.in_flight.get(model) == Some(&0) {
            self.in_flight.remove(model);
        }
        self.touch_model(model);
    }

    /// Applies a landed idle-threshold change to the live scheduler. The actor
    /// owns this runtime copy of the config; the page's handler persists the
    /// value first and sends this only after the bytes reached the boot file, so
    /// the file stays king and the sweep changes no earlier than the write.
    /// An unknown category is a caller bug: it is refused, never silently
    /// dropped.
    pub(super) fn on_set_idle_timeout(
        &mut self,
        category: CategoryId,
        seconds: u64,
        reply: Waiter,
    ) {
        let Some(entry) = self
            .cfg
            .categories
            .iter_mut()
            .find(|cat| cat.id == category)
        else {
            let _ = reply.send(Err(SchedulerError::InvariantViolation {
                reason: format!("SetIdleTimeout names unknown category {category}"),
            }));
            return;
        };
        entry.idle_timeout_s = seconds;
        let _ = reply.send(Ok(Reply::Done));
    }
}
