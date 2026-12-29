//! Actor-side load registration, booking, and admission: the ordinary load path,
//! the ledger-row registration, the booking-need decision, the admit arming and
//! decision paths, and the victim planner. The state stays owned by `mod.rs`.

use crate::budget::{self, AdmissionError, BudgetFacts, Gibibytes, WaitHint};
use crate::config::{CardRole, CategoryId};
use crate::model::ModelEntry;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{
    vocab, ActorMsg, ActorState, AdmissionPath, Event, Job, JobId, JobKind, JobTimings, Reply,
    SchedulerError, SwapState, Victim, Waiter,
};

/// The one fail arm of the invariant `let`-`else` guards in this file: name
/// the invariant error, finish the row under the `invariant` note, and return
/// from the guarded step. The macro keeps the guard's `return` beside its
/// `finish` call so the repeated arm reads once at every site; the expansion
/// is exactly the inline arm it replaces.
macro_rules! invariant_guard {
    ($self:expr, $job_id:expr, $note:literal) => {{
        $self.finish($job_id, Err(Self::invariant_error($note)), "invariant");
        return;
    }};
}

enum VictimPlan {
    Planned(Vec<Victim>),
    /// The refusal arms' reads: the candidates considered, the named blockers,
    /// and the slot indices of the occupants this decision can never release
    /// (matrix-refused and `min_turn` holders — never a committed release,
    /// which is leaving under command). The third read identifies holders by
    /// the slot the planner stood in, never by model name: the same model in
    /// two slots is a supported state, and only the refused occupant is a
    /// holder (the occupant-identity rule, `BlockerInfo::is_release_in_progress`).
    NoPlan(
        Vec<crate::budget::VictimInfo>,
        Vec<crate::budget::BlockerInfo>,
        Vec<usize>,
    ),
    Invariant(String),
}

/// One eligible card candidate for auto placement.
struct AutoCandidate {
    card_id: String,
    total: f64,
    uuid: String,
    index: u32,
    display: bool,
}

/// Orders two eligible cards from least preferred to most preferred.
///
/// The rule follows the approved actor tie-break: configured-total match,
/// display-free, largest total, then UUID and resolved index.
fn candidate_preference(
    a: &AutoCandidate,
    b: &AutoCandidate,
    configured_total: f64,
    tolerance: f64,
) -> std::cmp::Ordering {
    let matches = |card: &AutoCandidate| {
        card.total.is_finite() && (card.total - configured_total).abs() <= tolerance
    };
    match (matches(a), matches(b)) {
        (true, false) => return std::cmp::Ordering::Greater,
        (false, true) => return std::cmp::Ordering::Less,
        _ => {}
    }
    match (a.display, b.display) {
        (false, true) => return std::cmp::Ordering::Greater,
        (true, false) => return std::cmp::Ordering::Less,
        _ => {}
    }
    match a.total.partial_cmp(&b.total) {
        Some(std::cmp::Ordering::Greater) => return std::cmp::Ordering::Greater,
        Some(std::cmp::Ordering::Less) => return std::cmp::Ordering::Less,
        _ => {}
    }
    match a.uuid.cmp(&b.uuid) {
        std::cmp::Ordering::Less => return std::cmp::Ordering::Greater,
        std::cmp::Ordering::Greater => return std::cmp::Ordering::Less,
        std::cmp::Ordering::Equal => {}
    }
    b.index.cmp(&a.index)
}

/// How many recent confirmed releases the wait-estimate ring keeps. Bounded by
/// design (same posture as the log ring): the median answers a refusal, and 32
/// confirmed releases describe recent release behavior as well as a longer
/// window without letting one old swap dominate.
pub(super) const RELEASE_SAMPLE_CAP: usize = 32;

/// Rolling ring of the harness's own measured release durations, in seconds
/// (accept to driver-confirmed). Memory-only by ruling: nothing is persisted,
/// so a fresh process has no sample and quotes no estimate — the honest
/// starting state, not a missing cache.
pub(super) struct ReleaseSamples {
    pub(super) seconds: std::collections::VecDeque<f64>,
}

impl ReleaseSamples {
    pub(super) fn new() -> Self {
        Self {
            seconds: std::collections::VecDeque::with_capacity(RELEASE_SAMPLE_CAP),
        }
    }

    /// Appends one confirmed release, dropping the oldest sample past the cap.
    pub(super) fn push(&mut self, elapsed: Duration) {
        if self.seconds.len() == RELEASE_SAMPLE_CAP {
            self.seconds.pop_front();
        }
        self.seconds.push_back(elapsed.as_secs_f64());
    }

    /// The median release duration in seconds. Odd count: the middle value.
    /// Even count: the mean of the two middle values (the exact-even rule —
    /// it never invents a sample that was not measured). `None` on an empty
    /// ring: with no confirmed release there is no basis to quote an estimate.
    pub(super) fn median_s(&self) -> Option<f64> {
        if self.seconds.is_empty() {
            return None;
        }
        let mut sorted: Vec<f64> = self.seconds.iter().copied().collect();
        sorted.sort_by(f64::total_cmp);
        let mid = sorted.len() / 2;
        Some(if sorted.len() % 2 == 1 {
            sorted[mid]
        } else {
            (sorted[mid - 1] + sorted[mid]) / 2.0
        })
    }
}

impl ActorState {
    /// Test shim over [`Self::begin_load_verdict`] for the verdict-less call
    /// shape; every production arm comes through the swap path.
    #[cfg(test)]
    pub(super) fn begin_load(&mut self, slot: usize, entry: ModelEntry, waiters: Vec<Waiter>) {
        self.begin_load_verdict(slot, entry, waiters, None);
    }

    /// [`Self::begin_load`] with the early-decision waiter attached: the gate
    /// answers it when it admits (before the spawn) or parks the load, and the
    /// finish funnel's backstop answers it with the refusal when the gate
    /// refused — every load command gets exactly one early answer.
    pub(super) fn begin_load_verdict(
        &mut self,
        slot: usize,
        entry: ModelEntry,
        waiters: Vec<Waiter>,
        verdict: Option<Waiter>,
    ) {
        let job_id = self.register_queued_load_verdict(slot, &entry, waiters, verdict);
        self.start_queued_load(job_id, slot, entry);
    }

    /// Creates the ledger row of a load that has not started yet — `kind: Load`,
    /// non-terminal, state `Idle`, holding its waiters. Every load begins here, so a
    /// parked one is already on the ledger while its caller waits, instead of being a
    /// request with no row and no answer.
    ///
    /// # Arguments
    ///
    /// * `slot` - the slot the load is queued on (its `pending` place).
    /// * `entry` - the catalog entry, whose keys pre-fill the booking fields.
    /// * `waiters` - the callers attached to this load (duplicates share one row).
    ///
    /// # Returns
    ///
    /// The id of the row just registered, which is what `pending` stores.
    pub(super) fn register_queued_load(
        &mut self,
        slot: usize,
        entry: &ModelEntry,
        waiters: Vec<Waiter>,
    ) -> JobId {
        self.register_queued_load_verdict(slot, entry, waiters, None)
    }

    /// [`Self::register_queued_load`] carrying an early-decision waiter onto the
    /// row. A caller that parks through `on_swap` answers its waiter there and
    /// registers with `None`; a caller that arms immediately hands the waiter to
    /// the gate, which answers or lets the funnel's backstop answer.
    pub(super) fn register_queued_load_verdict(
        &mut self,
        slot: usize,
        entry: &ModelEntry,
        waiters: Vec<Waiter>,
        verdict: Option<Waiter>,
    ) -> JobId {
        let job_id = JobId(self.next_job);
        self.next_job += 1;
        let job = Job {
            kind: JobKind::Load,
            // The rung arrives with the gate decision in `finish_admit`.
            path: None,
            model: entry.name.clone(),
            engine: entry.engine.clone(),
            category: entry.category,
            state: SwapState::Idle,
            terminal: false,
            outcome: None,
            error: None,
            need: None,
            resource: entry.resource(),
            ram_need: None,
            free_at_admit: None,
            observed_at_admit: None,
            release_first: false,
            container: None,
            timings: JobTimings::default(),
            t0: Instant::now(),
            waiters,
            verdict_waiters: verdict.into_iter().collect(),
            tasks: Vec::new(),
            spawned: None,
            readiness: None,
            measured: None,
            victim: None,
            victims: Vec::new(),
            reclaim: super::Reclaim::default(),
            victims_released: Vec::new(),
            released_cost: 0.0,
            holder_released_cost: 0.0,
            other_need_at_admit: 0.0,
            note: None,
            warnings: Vec::new(),
            slot: Some(slot),
            card_id: None,
            gpu_placement: entry.gpu.clone(),
            port: None,
            serve_id: None,
            cost: entry.cost,
            vram_gate: entry.vram_gate,
            load_timeout_s: entry.load_timeout_s,
            gate_target: None,
            // The yaml as the catalog saw it, statted inline once per
            // registration on the park path: `apply_catalog` itself is now
            // zero-fs, so this is the reload flow's one
            // surviving inline stat. Accepted as-is: it rides
            // a file the just-applied scan already read, moves no engine and
            // no volume, and an offload would add a second read or couple
            // queue registration to scan internals for one `metadata` call.
            queue_fingerprint: entry.file.as_deref().and_then(crate::model::fingerprint),
        };
        self.jobs.insert(job_id, job);
        self.set_timing(job_id, |t| &mut t.queue_ms);
        job_id
    }

    /// One decision (`ModelEntry::cost_source`) drives the gate; the page's Cost
    /// column reads the same one, so the two cannot drift. The figure follows
    /// the decision, not the key that happens to exist: a Measured source books
    /// the measured figure - including the guarded engine_report that OVERSHADOWS
    /// a smaller declared `vram_gb` — reserve what the
    /// container itself reserves, and so does a Fit projection, the same
    /// max truth. Greedy keeps nominal semantics: a post-spill measurement is
    /// not a nominal size and must not shrink the booking (review, 2026-10-26);
    /// `may_book_measured` keeps it off Measured anyway — but a greedy row with
    /// a fit figure floors its booking at what the engine says it will reserve:
    /// max truth is not the measured pair's monopoly, and a projection is not a
    /// post-spill size that could wrongly SHRINK the booking. `Ok(None)` is the
    /// legal unknown-size greedy load (an unknown nominal is allowed because
    /// booking uses the room at admit).
    pub(super) fn booking_need(entry: &ModelEntry) -> Result<Option<Gibibytes>, AdmissionError> {
        let need = match entry.cost_source() {
            // `exact` is a precision claim: the engine's number, not an estimate.
            // No `vram_gb`, no load — the size×1.15+2 fallback would be a guess.
            crate::model::CostSource::Undeclared => Err(AdmissionError::ExactUndeclared),
            crate::model::CostSource::Measured => budget::need_gb(
                entry.measured_gb.map(Gibibytes),
                entry.gguf_size_gb.map(Gibibytes),
            ),
            crate::model::CostSource::Fit => budget::need_gb(
                entry.fit_gb.map(Gibibytes),
                entry.gguf_size_gb.map(Gibibytes),
            ),
            crate::model::CostSource::Declared | crate::model::CostSource::Estimate => {
                budget::need_gb(
                    entry.vram_gb.map(Gibibytes),
                    entry.gguf_size_gb.map(Gibibytes),
                )
            }
        };
        let fit_floor = (entry.cost == crate::model::CostClass::Greedy
            && crate::engine::policy::fit_capable(&entry.engine))
        .then(|| entry.fit_gb.map(Gibibytes))
        .flatten();
        match need {
            Ok(need) => Ok(Some(match fit_floor {
                Some(floor) if floor.0 > need.0 => floor,
                _ => need,
            })),
            Err(_) if entry.cost == crate::model::CostClass::Greedy => Ok(fit_floor),
            Err(error) => Err(error),
        }
    }

    /// The CPU-resident booking ladder: the
    /// floor first — declared `ram_gb`, else the GGUF-size estimate
    /// `gguf_size_gb * 1.0 + 2.0` GiB, the weights page in, not the card's
    /// `x 1.15 + 2` KV multiplier, because an offloaded row holds the file
    /// and its working set, not VRAM-pinned KV — then the max truth (DOCTRINE
    /// 12 amended ruling): the trusted measured working set books when it
    /// exceeds the floor, and the declared floor is never undercut. The pair
    /// can only carry `per_process` tree truth here: the `cpu_offload` flip
    /// voids it at scan (`read_measured_ram`) and the fold refuses a
    /// `total_diff` reading before it can persist (`on_measured_ram`). The
    /// VRAM cost ladder is never consulted here — a CPU row's `vram_gb`
    /// changes no RAM figure, and a `ram_gb` changes no VRAM figure. No basis
    /// at all (no `ram_gb`, no GGUF size, no trusted pair) is under-specified:
    /// the gate refuses rather than guess the host's footprint. The ladder
    /// itself is the entry's own one derivation ([`ModelEntry::ram_booking`]),
    /// shared with the `/har/models` and `/har/status` surfaces so a page can
    /// never display a basis the gate did not take.
    pub(super) fn ram_booking(entry: &ModelEntry) -> Result<Gibibytes, AdmissionError> {
        entry
            .ram_booking()
            .map(|(need, _)| Gibibytes(need))
            .ok_or(AdmissionError::UnderSpecified)
    }

    /// Placement refusal for pool mode, and for a harness card pin outside pool
    /// mode. Unknown, disabled, display-only, and engine-conflicting bindings
    /// refuse by name before any witness sample or victim plan.
    pub(super) fn placement_refusal(&self, entry: &ModelEntry) -> Option<(String, AdmissionError)> {
        if !self.pool_mode() {
            let card = entry.gpu.card_id()?.to_string();
            let label = self.card_display_label(&card);
            return Some((
                label.clone(),
                AdmissionError::CardPlacement {
                    card: label,
                    reason: "harness `gpu` card pin requires `gpu_mode: pool`; use `auto` or \
                             the single-card selector"
                        .to_string(),
                },
            ));
        }
        if let Some(conflict) = entry.engine_placement_conflict() {
            let card = entry.gpu.card_id().unwrap_or("auto").to_string();
            let label = if card == "auto" {
                card.clone()
            } else {
                self.card_display_label(&card)
            };
            return Some((
                label.clone(),
                AdmissionError::CardPlacement {
                    card: label,
                    reason: format!(
                        "harness `gpu` placement conflicts with engine-side {conflict}; \
                         pool mode owns card placement"
                    ),
                },
            ));
        }
        let card_id = entry.gpu.card_id()?;
        let card = card_id.to_string();
        let label = self.card_display_label(&card);
        let Some(config) = self.cfg.gpu_card(card_id) else {
            return Some((
                label.clone(),
                AdmissionError::CardPlacement {
                    card: label,
                    reason: "unknown card: no configured `gpus[]` entry has this id".to_string(),
                },
            ));
        };
        if !config.enabled {
            return Some((
                label.clone(),
                AdmissionError::CardPlacement {
                    card: label,
                    reason: "disabled card: `enabled` is false".to_string(),
                },
            ));
        }
        if !config.allow_inference {
            let reason = if config.role == CardRole::Display {
                "display-only card: `allow_inference` is false".to_string()
            } else {
                "`allow_inference` is false".to_string()
            };
            return Some((
                label.clone(),
                AdmissionError::CardPlacement {
                    card: label,
                    reason,
                },
            ));
        }
        None
    }

    /// The short operator-facing card label used by refusals and logs, matching
    /// the control page. An unresolved card keeps its stable configured id.
    pub(super) fn card_display_label(&self, card_id: &str) -> String {
        crate::gpu::card_label(card_id, self.witness.selected_gpu_card(card_id).as_ref())
    }

    /// Wraps one admission refusal in the target card label so the refusal names
    /// the card beside its numeric blockers. Single-card mode keeps the unwrapped
    /// shape.
    fn card_admission_error(&self, card_id: Option<&str>, error: AdmissionError) -> AdmissionError {
        match card_id {
            Some(card) => AdmissionError::Card {
                card: self.card_display_label(card),
                inner: Box::new(error),
            },
            None => error,
        }
    }

    /// Arms a registered load row: takes over its slot, books the need, records the
    /// occupant it must release, and starts the witness sample that drives `Admit`.
    /// Arming clears any unload still queued behind a cancelled swap on that slot
    /// a load the operator asked for after pressing Unload is the
    /// later instruction.
    pub(super) fn start_queued_load(&mut self, job_id: JobId, slot: usize, mut entry: ModelEntry) {
        self.unload_after_finish.remove(&slot);
        // The row's live fit figure rides the booking decision — cache
        // hit books the projection (through `cost_source`), a miss books the
        // ladder now and fires the probe fire-and-forget (never parking the
        // admit behind a volume). The version epoch rides every llama admit.
        // A CPU-resident row is skipped: the VRAM calculator answers a
        // question this row's gate never asks.
        if entry.resource() == crate::model::Resource::Gpu {
            if self.pool_mode() {
                if let Some(card_id) = entry.gpu.card_id() {
                    let card_id = self
                        .cfg
                        .canonical_gpu_card_id(card_id)
                        .unwrap_or_else(|| card_id.to_string());
                    self.refresh_fit_on_admit_for(&mut entry, Some(&card_id));
                } else {
                    // Auto placement resolves the chosen card first; the probe
                    // runs after selection in `finish_admit_cards`.
                    entry.fit_gb = None;
                }
            } else {
                self.refresh_fit_on_admit(&mut entry);
            }
        }
        // Port separation ("8003-8005 are manual only"): a
        // container's internal port is a third namespace; a row claiming a manual
        // or harness number is refused BEFORE spawn, whatever docker would have
        // done with it. `apply_catalog` reports the same verdict at rescan.
        if let Some(port) = crate::engine::ninfer::declared_internal_port(&entry) {
            if let Some(claim) = self.cfg.port_claim(port) {
                let error = SchedulerError::Admission(AdmissionError::PortClaimed { port, claim });
                let Some(slot_state) = self.slots.get_mut(slot) else {
                    invariant_guard!(self, job_id, "the load slot exists")
                };
                slot_state.job = Some(job_id);
                self.step(job_id, SwapState::Admit);
                self.step(job_id, SwapState::AdmitFail);
                self.log_refusal(job_id, &error, "config");
                self.finish(job_id, Err(error), "port claimed");
                return;
            }
        }
        // The gate's figure, by the one decision the page also reads. The
        // two ladders answer separately: a
        // CPU-resident row books host RAM and zero VRAM; a VRAM row books
        // exactly as before and holds no RAM figure.
        let (booking, ram_booking) = if entry.resource() == crate::model::Resource::Ram {
            match Self::ram_booking(&entry) {
                Ok(ram) => (Some(Gibibytes(0.0)), Some(ram)),
                Err(error) => {
                    let error = SchedulerError::Admission(error);
                    let Some(slot_state) = self.slots.get_mut(slot) else {
                        invariant_guard!(self, job_id, "the load slot exists")
                    };
                    slot_state.job = Some(job_id);
                    self.step(job_id, SwapState::Admit);
                    self.step(job_id, SwapState::AdmitFail);
                    self.log_refusal(job_id, &error, "need");
                    self.finish(job_id, Err(error), "under-specified");
                    return;
                }
            }
        } else {
            match Self::booking_need(&entry) {
                Ok(booking) => (booking, None),
                Err(error) => {
                    let error = SchedulerError::Admission(error);
                    let Some(slot_state) = self.slots.get_mut(slot) else {
                        invariant_guard!(self, job_id, "the load slot exists")
                    };
                    slot_state.job = Some(job_id);
                    self.step(job_id, SwapState::Admit);
                    self.step(job_id, SwapState::AdmitFail);
                    self.log_refusal(job_id, &error, "need");
                    self.finish(job_id, Err(error), "under-specified");
                    return;
                }
            }
        };
        if let Some((_, error)) = self.placement_refusal(&entry) {
            let error = SchedulerError::Admission(error);
            let Some(slot_state) = self.slots.get_mut(slot) else {
                invariant_guard!(self, job_id, "the load slot exists")
            };
            slot_state.job = Some(job_id);
            self.step(job_id, SwapState::Admit);
            self.step(job_id, SwapState::AdmitFail);
            self.log_refusal(job_id, &error, "placement");
            self.finish(job_id, Err(error), "placement refused");
            return;
        }
        // The figure a confirmed holder release credits:
        // the bytes this release frees in the resource the drain is planning. A
        // Ram row drains the RAM ledger, so its own-slot figure is the holder's
        // RAM booking — credited once (the drain re-check subtracts the holder leg
        // from the ledger term once, and the physical reading already held
        // it at sample time), and 0.0 for a GPU holder: its host RAM is real but
        // unbooked, so the RAM settle witness reads the freed bytes instead of a
        // credit this gate cannot honestly state. A VRAM row keeps the card
        // figure, unchanged.
        let Some(slot_state) = self.slots.get(slot) else {
            invariant_guard!(self, job_id, "the load slot exists")
        };
        let victim = slot_state.occupant.as_ref().map(|o| Victim {
            model: o.model.clone(),
            ticket: o.ticket.clone(),
            slot,
            evicted: false,
            card_id: o.card_id.clone(),
            cost: if entry.resource() == crate::model::Resource::Ram {
                o.ram_need.map_or(0.0, |need| need.0)
            } else {
                o.need.0
            },
        });
        let Some(job) = self.jobs.get_mut(&job_id) else {
            self.log_invariant_missing_job(job_id, "arm load booking");
            return;
        };
        job.need = booking;
        job.ram_need = ram_booking;
        job.victim = victim;
        let Some(slot_state) = self.slots.get_mut(slot) else {
            invariant_guard!(self, job_id, "the load slot exists")
        };
        slot_state.job = Some(job_id);
        self.step(job_id, SwapState::Admit);
        // The gate is evaluated against the card's own
        // reading, sampled on a task — never inline in the actor, which must not stall
        // behind a witness call. The two ladders sample their own witness: a
        // CPU-resident row never reads the card (not even to
        // waste a cached sample on it), and a VRAM row never spends the host reading.
        let Some(ram_row) = self
            .jobs
            .get(&job_id)
            .map(|job| job.resource == crate::model::Resource::Ram)
        else {
            invariant_guard!(self, job_id, "caller holds a live job id")
        };
        let witness = Arc::clone(&self.witness);
        let ram_witness = Arc::clone(&self.ram_witness);
        let tx = self.tx.clone();
        let pool_cards = if self.pool_mode() && !ram_row {
            Some(
                entry
                    .gpu
                    .card_id()
                    .map(|id| {
                        vec![self
                            .cfg
                            .canonical_gpu_card_id(id)
                            .unwrap_or_else(|| id.to_string())]
                    })
                    .unwrap_or_else(|| self.cfg.pool_enabled_card_ids()),
            )
        } else {
            None
        };
        let handle = tokio::spawn(async move {
            let event = if ram_row {
                Event::Admitted(None, ram_witness.sample())
            } else if let Some(card_ids) = pool_cards {
                let mut samples = BTreeMap::new();
                for card_id in card_ids {
                    let sample = witness.sample_card(&card_id).await;
                    samples.insert(card_id, sample);
                }
                Event::AdmittedCards(samples)
            } else {
                Event::Admitted(Some(witness.sample().await), None)
            };
            let _ = tx.send(ActorMsg::Event { job: job_id, event });
        });
        if !self.attach_task(job_id, handle) {
            self.finish(
                job_id,
                Err(Self::invariant_error("caller holds a live job id")),
                "invariant",
            );
        }
    }

    /// The Admit decision, once the witness sample returns. The card's own reading
    /// is the budget: `total - reserve - observed_used`,
    /// credited for the occupant this job is about to release and debited for what
    /// other loads have already committed. The same-slot credit is the larger of
    /// that occupant's booking and the VRAM footprint its own spawn folded —
    /// a projection, never a booking: the settle
    /// window re-gates against the physically re-sampled card before spawn, so
    /// that re-gate stays the physical truth and a wrong projection cannot
    /// overcommit. The ledger survives only as the `budget` figure a refusal
    /// quotes, and as the whole basis of `ledger_only` witness mode.
    ///
    /// The two ladders decide here and share one admitted tail: a RAM row is
    /// dispatched to [`Self::finish_admit_ram`] and the card is never consulted
    /// for it; the VRAM leg below is unchanged.
    pub(super) fn finish_admit(
        &mut self,
        job_id: JobId,
        card: Option<Result<crate::budget::MemorySample, String>>,
        ram: Option<crate::witness::RamSample>,
    ) {
        let Some(resource) = self.jobs.get(&job_id).map(|job| job.resource) else {
            self.log_invariant_missing_job(job_id, "admit decision");
            return;
        };
        if resource == crate::model::Resource::Ram {
            self.finish_admit_ram(job_id, ram);
            return;
        }
        // A RAM row never gets here, so the absent-card slot can only mean the
        // dispatcher forgot the reading — named, never silently waved through.
        let sample = card.unwrap_or_else(|| Err("no card sample was dispatched".to_string()));
        let card_id = self.jobs.get(&job_id).and_then(|job| job.card_id.clone());
        let card_ref = card_id.as_deref();
        // A real witness that cannot answer is a refusal, never a fallback onto a
        // bookkeeping guess — that fallback is exactly how the harness over-commits.
        if sample.is_err() && !self.witness.ledger_only() {
            let reason = sample
                .as_ref()
                .err()
                .map_or_else(|| "no sample".to_string(), String::clone);
            self.step(job_id, SwapState::AdmitFail);
            let error = SchedulerError::Admission(
                self.card_admission_error(card_ref, AdmissionError::WitnessUnavailable { reason }),
            );
            self.log_refusal(job_id, &error, "witness");
            self.finish(job_id, Err(error), "witness down");
            return;
        }
        // A finite negative `used` is the same garbage as NaN at the other
        // sign: subtracting it would INFLATE the compared free instead of
        // shrinking it. The nvidia-smi parser refuses it now, but the NVML
        // in-process path builds samples without that parser and the witness
        // is an open set, so the decision point itself fails closed on it
        // (DOCTRINE item 4): an unreadable reading, never a silent clamp and
        // never a flattering figure.
        if let Ok(sample) = &sample {
            if sample.used_gib < 0.0 {
                self.step(job_id, SwapState::AdmitFail);
                let error = SchedulerError::Admission(self.card_admission_error(
                    card_ref,
                    AdmissionError::WitnessUnavailable {
                        reason: format!("unreadable witness reading: {} GiB used", sample.used_gib),
                    },
                ));
                self.log_refusal(job_id, &error, "witness");
                self.finish(job_id, Err(error), "witness unreadable");
                return;
            }
        }
        let (total_gib, occupied, observed_free) = match &sample {
            Ok(sample) => (sample.total_gib, sample.used_gib, Some(sample.free_gib())),
            Err(_) => {
                // The declared mode of a witness that never answers (tests, a box
                // without a GPU): the ledger is then the only truth there is.
                tracing::debug!("witness never answers (ledger_only); budgeting the ledger");
                let total = card_ref
                    .and_then(|card| self.resolved_card(card))
                    .and_then(|selected| selected.total_gib)
                    .unwrap_or(self.cfg.vram_total_gb);
                let occupied = card_ref
                    .map_or_else(|| self.ledger_sum().0, |card| self.card_ledger_sum(card).0);
                (total, occupied, None)
            }
        };
        let Some((declared, vram_gate, job_slot, job_cost, job_card)) =
            self.jobs.get(&job_id).map(|job| {
                (
                    job.need,
                    job.vram_gate,
                    job.slot,
                    job.cost,
                    job.card_id.clone(),
                )
            })
        else {
            self.log_invariant_missing_job(job_id, "admit budget facts");
            return;
        };
        let need = declared.unwrap_or_default();
        let reserve = job_card
            .as_deref()
            .map_or(self.cfg.vram_reserve_gb, |card| self.card_reserve_gb(card));
        // The whole determination reads only the job's gate, so it stands before
        // the victim block: the whole posture never evicts, so the release
        // projection must not ride its `free` either. The greedy block below
        // uses these same reads and must not redefine them.
        let whole = matches!(vram_gate, crate::model::VramGate::Whole);
        let victim_occupant = job_slot
            .and_then(|slot| self.slots.get(slot))
            .and_then(|slot| slot.occupant.as_ref());
        let victim_same_card = victim_occupant
            .is_none_or(|occupant| job_card.is_none() || occupant.card_id == job_card);
        let victim_need = if victim_same_card {
            victim_occupant.map_or(0.0, |o| o.need.0)
        } else {
            0.0
        };
        // The release projection for the same-slot victim: a release frees what the
        // resident physically holds, and a greedy booking can understate it. The
        // projection is the larger of the booking and the folded footprint, clamped
        // to the occupied figure. It rides the non-whole credit only: a whole row
        // replaces its named occupant but never spends a projection for its wait.
        let victim_release = if victim_same_card {
            victim_occupant.map_or(0.0, |o| {
                o.need
                    .0
                    .max(o.live_measured_gb.unwrap_or(0.0))
                    .min(occupied)
            })
        } else {
            0.0
        };
        // One figure per posture: a `whole` row waits and replaces nothing beyond
        // its named occupant's booking, so it never spends a projection; every
        // other posture credits the projected release.
        let victim_credit = if whole { victim_need } else { victim_release };
        // The bytes this job is about to reclaim are still physically on the card at
        // sample time, so they are credited at the posture's figure; what other
        // loads have committed but not yet installed is debited, or two concurrent
        // loads spend the same free GiB.
        let in_flight = job_card.as_deref().map_or_else(
            || self.in_flight_need(job_id),
            |card| self.card_in_flight_need(card, job_id),
        );
        let free = Gibibytes(total_gib - reserve - occupied + victim_credit - in_flight);
        // The in-progress release credit: a non-terminal `Unload` row whose slot still holds its GPU
        // resident projects the bytes that release will free. The projection
        // rides neither `free` nor the compared deficit — an in-progress
        // release is not yet physical free. It is the park arm's waitable
        // fact and the floor guard's reach, clamped to the occupied
        // reading so a stale row cannot project more than the card holds.
        let (releasing_projected, releasing_models) =
            self.releasing_vram_need(job_id, job_card.as_deref());
        let releasing_credit = releasing_projected.min(occupied).max(0.0);
        let facts = BudgetFacts {
            budget: Some(budget::free_gb(
                Gibibytes(total_gib),
                Gibibytes(reserve),
                job_card
                    .as_deref()
                    .map_or_else(|| self.ledger_sum(), |card| self.card_ledger_sum(card)),
            )),
            observed_free: observed_free.map(Gibibytes),
            // Filled in the refusal arm from the planner's candidate set;
            // a passing admission never prints them.
            ..Default::default()
        };
        if let Some(job) = self.jobs.get_mut(&job_id) {
            job.free_at_admit = Some(free);
            job.observed_at_admit = observed_free;
        }
        self.set_timing(job_id, |t| &mut t.admit_ms);
        let greedy = job_cost == crate::model::CostClass::Greedy;
        // Launch floor: the model's numeric key, else the global greedy
        // default — a greedy quant spawned onto a card already busy with
        // foreign processes thrashes RAM/SSD for minutes before serving.
        // `whole` REPLACES this leg: the auto floor below is the whole-machine gate
        // expressed in this leg's own units — `free` already nets the
        // reserve, so "the card holds nothing beyond the reserve and the
        // credited same-slot replacement" reads as `free >= total -
        // 2 * reserve` on the same credited witness reading the numeric
        // floor leg compares ([`AdmissionError::WholeMachineBusy`] owns the
        // full "fully free" definition). A greedy `whole` row keeps no
        // numeric floor: the global default never consults it, `whole`
        // replaces the greedy floor leg exactly as it replaces the row one.
        let floor = match vram_gate {
            crate::model::VramGate::Whole => Some(total_gib - 2.0 * reserve),
            crate::model::VramGate::Floor(model_floor) => model_floor.or(if greedy {
                Some(self.cfg.greedy_launch_min_free_gb)
            } else {
                None
            }),
        };
        // The card itself can be misread: `nvidia-smi` parses `NaN` as a number, and
        // every comparison against NaN is false, which would silently read as
        // "fits". An unreadable reading is named as one (fail closed, §0.3).
        if !free.0.is_finite() {
            self.step(job_id, SwapState::AdmitFail);
            let error = SchedulerError::Admission(self.card_admission_error(
                card_ref,
                AdmissionError::WitnessUnavailable {
                    reason: format!("unreadable witness reading: {} GiB free", free.0),
                },
            ));
            self.log_refusal(job_id, &error, "witness");
            self.finish(job_id, Err(error), "witness unreadable");
            return;
        }
        // Defense in depth (review, 2026-10-26): the scan parser rejects
        // non-finite sizes, but no value may ever *silently* pass the gate —
        // every NaN comparison is false, which would read as "fits".
        if need.0.is_nan() || floor.is_some_and(|f| !f.is_finite()) {
            self.step(job_id, SwapState::AdmitFail);
            let error = SchedulerError::Admission(
                self.card_admission_error(card_ref, AdmissionError::UnderSpecified),
            );
            self.log_refusal(job_id, &error, "bad-size");
            self.finish(job_id, Err(error), "under-specified");
            return;
        }
        // The whole-machine leg: a WAIT posture
        // on top of the auto floor — refuse naming every holder, never evict
        // to get there. The numeric-deficit machinery below is never reached
        // while the card is not fully free, so the planner is never asked for
        // victims on a `whole` refusal and the B1 `min_turn` interplay is
        // trivially safe. The settle-window re-check posture is unchanged:
        // the auto floor rides `gate_target` like any numeric floor, and an
        // explicit same-slot replacement still re-gates on the physical card
        // after its release ([`ActorState::spawn_settle_task`]).
        if whole {
            let Some(required) = floor else {
                self.step(job_id, SwapState::AdmitFail);
                let error = Self::invariant_error("the whole gate always carries its auto floor");
                self.log_refusal(job_id, &error, "gate");
                self.finish(job_id, Err(error), "invariant");
                return;
            };
            let holders = self.whole_machine_holders(job_id, job_card.as_deref());
            if free.0 < required || !holders.is_empty() {
                self.step(job_id, SwapState::AdmitFail);
                let mut facts = facts;
                if observed_free.is_some() {
                    // The unreleasable figures beside the named holders: the whole path may
                    // release nothing but the credited same-slot replacement,
                    // so everything else the card holds is unreleasable here
                    // (the reserve band is the operator's allowance for the
                    // driver baseline — see the variant doc). The whole posture
                    // credits and quotes the BOOKING only: the
                    // release projection rides the non-whole credit,
                    // never this account — the posture does not evict.
                    facts.unreleasable = Some(Gibibytes((occupied - victim_need).max(0.0)));
                    facts.used_gib = Some(Gibibytes(occupied));
                    facts.booked_total = Some(
                        job_card
                            .as_deref()
                            .map_or_else(|| self.ledger_sum(), |card| self.card_ledger_sum(card)),
                    );
                }
                let error = AdmissionError::WholeMachineBusy {
                    required: Gibibytes(required),
                    free,
                    reserve: Gibibytes(reserve),
                    facts: Box::new(facts),
                    blockers: holders,
                    wait_hint: self.wait_hint(job_id),
                };
                let error = self.card_admission_error(card_ref, error);
                self.log_refusal(job_id, &SchedulerError::Admission(error.clone()), "gate");
                self.finish(
                    job_id,
                    Err(SchedulerError::Admission(error)),
                    "admission refused",
                );
                return;
            }
        }
        // One truth now: `free` already is the physical reading, credited and
        // debited. `facts` carries the originals so a refusal can name which bound.
        let need_deficit = if greedy {
            0.0
        } else {
            (need.0 - free.0).max(0.0)
        };
        let floor_deficit = floor.map(|f| (f - free.0).max(0.0)).unwrap_or(0.0);
        let deficit = need_deficit.max(floor_deficit);
        // What `available` (free_at_admit + released, each credit counted once) must
        // reach before spawn. Comparing only `need` re-admits the bug this review
        // caught: greedy books a clamped-small need, so the re-check would skip the
        // very floor victims the planner queued. The stored figure is the planned
        // target alone: `free_at_admit` already carries the reserve band, and
        // [`ActorState::spawn_settle_task`] adds it to the physical re-gate, so both
        // halves of this decision judge the same guard band (DOCTRINE item 4).
        let gate_target = if greedy {
            floor.unwrap_or(0.0)
        } else {
            need.0.max(floor.unwrap_or(0.0))
        };
        if let Some(job) = self.jobs.get_mut(&job_id) {
            job.gate_target = Some(gate_target);
        }
        if deficit > 0.0 {
            // Try to cover the deficit with evictable cross-category
            // victims before refusing — cheapest sufficient set, hard filters.
            // A `whole` row that stands here has already passed the whole-
            // machine leg, so the planner provably has no candidate to find —
            // and must never be asked: the whole gate never evicts.
            let planned = if whole {
                VictimPlan::NoPlan(Vec::new(), Vec::new(), Vec::new())
            } else {
                // `Some` here is exactly a real witness reading (the
                // `ledger_only` route holds an `Err` sample): the sole-
                // resident planner credit is bounded by that reading and is
                // never invented in ledger-only mode.
                self.plan_victims(job_id, deficit, sample.as_ref().ok(), job_card.as_deref())
            };
            match planned {
                VictimPlan::Planned(victims) => {
                    let names: Vec<String> = victims.iter().map(|v| v.model.clone()).collect();
                    if let Some(job) = self.jobs.get_mut(&job_id) {
                        job.victims = victims;
                    }
                    tracing::info!(
                        %job_id,
                        victims = ?names,
                        deficit_gib = deficit,
                        "admission short: evicting victims"
                    );
                }
                VictimPlan::Invariant(reason) => {
                    self.step(job_id, SwapState::AdmitFail);
                    let error = Self::invariant_error(&reason);
                    self.log_refusal(job_id, &error, "planner");
                    self.finish(job_id, Err(error), "invariant");
                    return;
                }
                VictimPlan::NoPlan(considered, blockers, never_releasable_slots) => {
                    // Launch-floor guard: when NO release the harness
                    // may perform reaches the floor, refuse BEFORE any kill —
                    // "no releases allow for the VRAM floor - check foreign
                    // residents". Releasable = the same-slot victim (already
                    // credited in `free` at its projected release) plus every
                    // evictable candidate plus the projection of the release
                    // already in progress; blockers
                    // and foreign holders never count toward meeting a floor
                    // (the ownership principle, same arithmetic as `unreleasable`).
                    // The guard precedes the release-first arm: destroying the
                    // resident is an accepted cost only for a deficit a release
                    // could actually fix, never for a floor the card denies —
                    // and a floor the in-progress release cannot reach still
                    // refuses, it does not park.
                    let best_free = free.0
                        + considered.iter().map(|v| v.need_gib).sum::<f64>()
                        + releasing_credit;
                    let no_releases_reach =
                        floor.is_some_and(|f| f - self.cfg.witness_tolerance_gb > best_free);
                    // Release-then-resample (REVISABLE) for same-slot
                    // replacements. The victim's booked need can
                    // understate what it actually holds, and a swap that physically
                    // fits must not die on paper. The credited figure is the larger
                    // of the booking and the footprint this spawn's own fold
                    // witnessed, so a greedy resident that books far below its
                    // footprint reaches this arm on the projection instead of
                    // dying at the guard; the settle re-gate remains the physical
                    // truth. Destroy the victim — it was being replaced by request
                    // anyway — and let the settle window re-gate the load against
                    // the card as physically re-sampled. Cross-slot victims are NOT
                    // queued here: the planner found no sufficient set, and nothing
                    // beyond the already-doomed resident may be killed on a paper
                    // decision.
                    let Some((has_victim, release_first, has_slot)) = self
                        .jobs
                        .get(&job_id)
                        .map(|job| (job.victim.is_some(), job.release_first, job.slot.is_some()))
                    else {
                        invariant_guard!(
                            self,
                            job_id,
                            "the load row exists while covering a deficit"
                        )
                    };
                    // The blocker gate of the release park (operator ruling,
                    // release-only): a release
                    // wait clears only when every named blocker clears with the
                    // release. A non-releasing blocker - foreign, `min_turn`,
                    // matrix-refused - survives the release, so the row refuses
                    // with the named blocker instead of parking on a wait that
                    // ends in the same refusal. The booking park
                    // keeps no blocker gate (its wait source is the booking);
                    // that behavior is the rule, not an over-park. Matched through
                    // the shared reason predicate, never a model name.
                    let blockers_are_releasing =
                        blockers.iter().all(|b| b.is_release_in_progress());
                    // The release park: the
                    // in-progress release plus the in-flight bookings cover the
                    // whole deficit. `considered` MAY be non-empty here - the
                    // candidate is not needed when the release covers, and the
                    // park never plans or kills. `sum(considered)` never joins
                    // this coverage: if the candidate IS needed,
                    // the row refuses and the retry after the release plans it -
                    // a wait is never a deferred eviction.
                    let release_park = releasing_credit > 0.0
                        && deficit <= in_flight + releasing_credit
                        && !has_victim
                        && blockers_are_releasing
                        && !no_releases_reach
                        && has_slot;
                    // The booking park, rule unchanged: the deficit covered only by other
                    // loads' paper bookings, with no evictable candidate to
                    // blame. Named blockers are NOT the wait source here and do
                    // not gate this wait: the funnel re-gates the row the
                    // moment a booking terminalizes.
                    let booking_park = in_flight > 0.0
                        && deficit <= in_flight
                        && considered.is_empty()
                        && !has_victim
                        && !no_releases_reach
                        && has_slot;
                    // Same-slot pre-refuse (per the DECISIONS 2026-11-26 rows): a
                    // need no release can ever satisfy must refuse at the
                    // gate BEFORE any release, not after a settle timeout has
                    // already killed the resident. The settle target must sit
                    // inside `total - never_releasable` once the reserve band
                    // and the witness tolerance are counted; above that
                    // ceiling the settle window can never close, so the
                    // eviction would only buy a dead swap. Every other
                    // shortfall — a floor the guard above already shaped, a
                    // park (no victim, so disjoint here), and any target at
                    // or below the ceiling — keeps the release-then-resample
                    // posture unchanged. A row already release-first is AFTER
                    // its release; its re-gate refusal is the unchanged
                    // shortage/floor shape. A `whole` row never evicts and is
                    // never re-shaped here, and the bound counts only what a
                    // release provably cannot reclaim, so a feasible swap is
                    // never refused.
                    let never_releasable = self.never_releasable_holds(
                        job_id,
                        &never_releasable_slots,
                        sample.as_ref().ok(),
                        job_card.as_deref(),
                    );
                    let settle_unreachable = !no_releases_reach
                        && !whole
                        && has_victim
                        && !release_first
                        && observed_free.is_some()
                        && gate_target + reserve - self.cfg.witness_tolerance_gb
                            > total_gib - never_releasable;
                    if settle_unreachable {
                        self.step(job_id, SwapState::AdmitFail);
                        let mut facts = facts;
                        facts.unreleasable = Some(Gibibytes(never_releasable));
                        facts.used_gib = Some(Gibibytes(occupied));
                        facts.booked_total =
                            Some(job_card.as_deref().map_or_else(
                                || self.ledger_sum(),
                                |card| self.card_ledger_sum(card),
                            ));
                        let error = AdmissionError::SettleUnreachable {
                            need,
                            target: Gibibytes(gate_target),
                            ceiling: Gibibytes((total_gib - never_releasable).max(0.0)),
                            free,
                            reserve: Gibibytes(reserve),
                            facts: Box::new(facts),
                            blockers,
                        };
                        let error = self.card_admission_error(card_ref, error);
                        self.log_refusal(job_id, &SchedulerError::Admission(error.clone()), "gate");
                        self.finish(
                            job_id,
                            Err(SchedulerError::Admission(error)),
                            "admission refused",
                        );
                        return;
                    }
                    if !no_releases_reach && has_victim && !release_first {
                        if let Some(job) = self.jobs.get_mut(&job_id) {
                            job.release_first = true;
                        }
                        tracing::info!(
                            %job_id,
                            deficit_gib = deficit,
                            "admission short on the booked credit: releasing the same-slot victim first and re-gating on the physical card (release-first)"
                        );
                    } else if release_park || booking_park {
                        // The park rule: the deficit is
                        // covered ONLY by waitable sources - other loads' paper
                        // bookings and/or a release already in progress - with
                        // no same-slot victim (release-first keeps precedence)
                        // and no unreachable floor; the release park further
                        // requires every named blocker to be a releasing
                        // resident, while the booking park keeps its original
                        // rule. So the row waits for those sources and re-gates
                        // when one terminalizes, instead of dying `AdmitFail`
                        // while its memory is already on its way back.
                        // Foreign/unreleasable memory and a floor no release
                        // reaches still refuse: the guard legs above are the
                        // whole difference between waiting and refusing.
                        self.park_short_on_waitable_sources(
                            job_id,
                            deficit,
                            in_flight,
                            releasing_credit,
                            &releasing_models,
                        );
                        return;
                    } else {
                        self.step(job_id, SwapState::AdmitFail);
                        let reserve = Gibibytes(reserve);
                        // The refusal must name the
                        // memory no eviction can reclaim — the card minus the
                        // same-slot replacement, every evictable candidate, and
                        // the release already in progress: bytes
                        // leaving under command are not a dead end, and the
                        // projection is own-slot-skipped and occupied-clamped,
                        // so it cannot double-count the same-slot credit.
                        // What survives the three credits — foreign bytes,
                        // matrix-refused and `min_turn` holders, the driver
                        // baseline — is the figure itself; the named blockers
                        // ride beside it.
                        let mut facts = facts;
                        if observed_free.is_some() {
                            let releasable = victim_release
                                + considered.iter().map(|v| v.need_gib).sum::<f64>()
                                + releasing_credit;
                            facts.unreleasable = Some(Gibibytes((occupied - releasable).max(0.0)));
                            facts.used_gib = Some(Gibibytes(occupied));
                            facts.booked_total = Some(job_card.as_deref().map_or_else(
                                || self.ledger_sum(),
                                |card| self.card_ledger_sum(card),
                            ));
                        }
                        // An unreachable floor is always shaped as the floor
                        // refusal: the guard sentence is the actionable fact even
                        // when a (smaller) need deficit also bound.
                        // Decision-time facts ride the refusal as structured
                        // fields beside the named holders (the estimate is a
                        // rolling median of our own measured releases, never a
                        // promise — see [`ActorState::wait_hint`]).
                        let wait_hint = self.wait_hint(job_id);
                        let error = match (
                            (floor_deficit > 0.0 && floor_deficit >= need_deficit)
                                || no_releases_reach,
                            floor,
                        ) {
                            (true, Some(min_free)) => AdmissionError::BelowLaunchFloor {
                                min_free: Gibibytes(min_free),
                                // G13: the figure the gate actually compared.
                                free,
                                reserve,
                                facts: Box::new(facts),
                                victims_considered: considered,
                                blockers,
                                no_releases_reach,
                                wait_hint,
                            },
                            (true, None) => {
                                let error = Self::invariant_error(
                                    "a floor refusal must carry its configured floor",
                                );
                                self.log_refusal(job_id, &error, "gate");
                                self.finish(job_id, Err(error), "invariant");
                                return;
                            }
                            (false, _) => AdmissionError::Insufficient {
                                need,
                                // G13: the compared figure, never the flattering one.
                                free,
                                reserve,
                                facts: Box::new(facts),
                                victims_considered: considered,
                                blockers,
                                wait_hint,
                            },
                        };
                        let error = self.card_admission_error(card_ref, error);
                        self.log_refusal(job_id, &SchedulerError::Admission(error.clone()), "gate");
                        self.finish(
                            job_id,
                            Err(SchedulerError::Admission(error)),
                            "admission refused",
                        );
                        return;
                    }
                }
            }
        }
        // A greedy tenant books what it will actually grab — its nominal size if
        // that fits, else the room available *including* the victims this very
        // admit queued for release (their bytes are still counted as used but will
        // be gone before spawn). Never its offload-able nominal size (starves the
        // card) and never zero when it will hold real VRAM (under-books the gate).
        if greedy {
            let victim_cost: f64 = self
                .jobs
                .get(&job_id)
                .map(|job| job.victims.iter().map(|v| v.cost).sum())
                .unwrap_or(0.0);
            let planned_room = free.0 + victim_cost;
            let booked = declared
                .map_or(planned_room, |n| n.0.min(planned_room))
                .max(0.0);
            if let Some(job) = self.jobs.get_mut(&job_id) {
                job.need = Some(Gibibytes(booked));
            }
        }
        // Expert-offload RAM reclaim: the gate
        // said yes to a greedy load on an expert-offload engine, so the large
        // CPU residents go first — no RAM deficit is required, the rule is
        // the posture. A refusal above returned before this point; a load the
        // gate never saw is never planned.
        self.plan_expert_offload_reclaim(job_id);
        // The rung derivation and the release-or-spawn commit are the shared
        // admitted tail — the gate leg above only proved the numbers.
        if crate::observability::extended_logging() {
            // Decision-level evidence for rehearsal post-checks: the exact numbers
            // the gate compared on the pass path.
            let Some(job) = self.jobs.get(&job_id) else {
                self.log_invariant_missing_job(job_id, "admission decision log");
                return;
            };
            tracing::info!(
                %job_id,
                model = %job.model,
                cost = ?job.cost,
                need_gib = job.need.map(|n| n.0),
                floor_gib = floor,
                free_gib = free.0,
                observed_at_admit_gib = job.observed_at_admit,
                budget_gib = facts.budget.map(|budget| budget.0),
                booked_gib = self.in_flight_need(job_id),
                victim = ?job.victim.as_ref().map(|v| v.model.clone()),
                victim_need_gib = victim_need,
                victim_release_gib = victim_release,
                victims = ?job.victims.iter().map(|v| v.model.clone()).collect::<Vec<_>>(),
                gate_gib = gate_target,
                "admission decision (extended)"
            );
        }
        self.finish_admit_tail(job_id);
    }

    /// The per-card admission entry: resolves the target card from the model
    /// placement and the sampled cards, then runs the ordinary gate on that card.
    ///
    /// Explicit pinning refuses unknown, disabled, display-only, and unresolved
    /// cards by name. Auto placement selects one eligible card deterministically;
    /// it never aggregates free VRAM and never splits a load.
    pub(super) fn finish_admit_cards(
        &mut self,
        job_id: JobId,
        mut samples: BTreeMap<String, Result<crate::budget::MemorySample, String>>,
    ) {
        let Some((placement, model)) = self
            .jobs
            .get(&job_id)
            .map(|job| (job.gpu_placement.clone(), job.model.clone()))
        else {
            self.log_invariant_missing_job(job_id, "per-card admission decision");
            return;
        };
        let requested = placement.card_id().map(str::to_string);
        if let Some(requested_id) = requested {
            let requested_label = self.card_display_label(&requested_id);
            let Some(config) = self.cfg.gpu_card(&requested_id) else {
                self.refuse_placement(
                    job_id,
                    AdmissionError::CardPlacement {
                        card: requested_label,
                        reason: "unknown card: no configured `gpus[]` entry has this id"
                            .to_string(),
                    },
                );
                return;
            };
            let card_id = config.id.trim().to_string();
            let label = self.card_display_label(&card_id);
            if !config.enabled {
                self.refuse_placement(
                    job_id,
                    AdmissionError::CardPlacement {
                        card: label.clone(),
                        reason: "disabled card: `enabled` is false".to_string(),
                    },
                );
                return;
            }
            if !config.allow_inference {
                let reason = if config.role == CardRole::Display {
                    "display-only card: `allow_inference` is false".to_string()
                } else {
                    "`allow_inference` is false".to_string()
                };
                self.refuse_placement(
                    job_id,
                    AdmissionError::CardPlacement {
                        card: label.clone(),
                        reason,
                    },
                );
                return;
            }
            if self.witness.selected_gpu_card(&card_id).is_none() {
                let reason = self
                    .witness
                    .card_resolution_error(&card_id)
                    .unwrap_or_else(|| {
                        "the witness could not resolve this card; missing cards fail closed"
                            .to_string()
                    });
                self.refuse_placement(
                    job_id,
                    AdmissionError::CardPlacement {
                        card: label.clone(),
                        reason,
                    },
                );
                return;
            }
            let Some(selected) = self.witness.selected_gpu_card(&card_id) else {
                return;
            };
            self.record_card_resolved(&card_id, selected);
            if let Some(job) = self.jobs.get_mut(&job_id) {
                job.card_id = Some(card_id.clone());
            }
            let sample = samples
                .remove(&card_id)
                .unwrap_or_else(|| Err("no per-card sample was dispatched".to_string()));
            self.finish_admit(job_id, Some(sample), None);
            return;
        }
        let candidates = self.auto_candidate_ids();
        if candidates.is_empty() {
            self.refuse_placement(
                job_id,
                AdmissionError::NoCardFits {
                    reason: "no enabled card has `allow_inference: true`".to_string(),
                },
            );
            return;
        }
        let mut deficits = Vec::new();
        let mut eligible = Vec::new();
        let (need, greedy, gate) = self
            .jobs
            .get(&job_id)
            .map(|job| {
                (
                    job.need.unwrap_or_default().0,
                    job.cost == crate::model::CostClass::Greedy,
                    job.vram_gate,
                )
            })
            .unwrap_or((0.0, false, crate::model::VramGate::default()));
        let whole = matches!(gate, crate::model::VramGate::Whole);
        for card_id in &candidates {
            let label = self.card_display_label(card_id);
            let Some(config) = self.cfg.gpu_card(card_id) else {
                deficits.push(format!("card `{label}`: not configured"));
                continue;
            };
            let Some(result) = samples.get(card_id.as_str()) else {
                deficits.push(format!("card `{label}`: no sample"));
                continue;
            };
            let sample = match result {
                Ok(sample) => sample,
                Err(reason) => {
                    deficits.push(format!("card `{label}`: unavailable ({reason})"));
                    continue;
                }
            };
            if !sample.total_gib.is_finite()
                || !sample.used_gib.is_finite()
                || sample.total_gib <= 0.0
                || sample.used_gib < 0.0
            {
                deficits.push(format!("card `{label}`: unreadable witness reading"));
                continue;
            }
            let Some(selected) = self.witness.selected_gpu_card(card_id) else {
                let reason = self
                    .witness
                    .card_resolution_error(card_id)
                    .unwrap_or_else(|| "witness could not resolve the card".to_string());
                deficits.push(format!("card `{label}`: {reason}"));
                continue;
            };
            let reserve = self.cfg.card_reserve_gb(config);
            let victim_credit = self.card_victim_credit(job_id, card_id, sample.used_gib, whole);
            let in_flight = self.card_in_flight_need(card_id, job_id);
            let available =
                sample.total_gib - reserve - sample.used_gib + victim_credit - in_flight;
            let floor = match gate {
                crate::model::VramGate::Whole => Some(sample.total_gib - 2.0 * reserve),
                crate::model::VramGate::Floor(model_floor) => model_floor.or(if greedy {
                    Some(self.cfg.greedy_launch_min_free_gb)
                } else {
                    None
                }),
            };
            let required = if matches!(gate, crate::model::VramGate::Whole) || greedy {
                floor.unwrap_or(0.0)
            } else {
                need.max(floor.unwrap_or(0.0))
            };
            let holders = if whole {
                self.whole_machine_holders(job_id, Some(card_id))
            } else {
                Vec::new()
            };
            let fits_now = available.is_finite() && available >= required && holders.is_empty();
            // A non-whole row may fit after evicting same-card victims. Auto
            // placement must consider that room before declaring the card
            // ineligible; the chosen card's `finish_admit` plans the same
            // victims and releases them. A victim on another card supplies no
            // credit because the planner is restricted to this card_id.
            let evictable_room =
                if !fits_now && !whole && available.is_finite() && holders.is_empty() {
                    let deficit = (required - available).max(0.0);
                    deficit > 0.0
                        && matches!(
                            self.plan_victims(job_id, deficit, Some(sample), Some(card_id)),
                            VictimPlan::Planned(ref victims) if !victims.is_empty()
                        )
                } else {
                    false
                };
            if fits_now || evictable_room {
                let display = config.role == CardRole::Display
                    || selected.display_active == Some(true)
                    || selected.display_connected == Some(true);
                eligible.push(AutoCandidate {
                    card_id: card_id.clone(),
                    total: sample.total_gib,
                    uuid: selected.uuid.clone().unwrap_or_default(),
                    index: selected.index,
                    display,
                });
            } else if !holders.is_empty() {
                let names = holders
                    .iter()
                    .map(|holder| format!("{} ({})", holder.model, holder.reason))
                    .collect::<Vec<_>>()
                    .join(", ");
                deficits.push(format!("card `{label}`: whole-machine holders {names}"));
            } else {
                let deficit = (required - available).max(0.0);
                deficits.push(format!(
                    "card `{label}`: need {required:.1} GiB, available {available:.1} GiB, \
                     deficit {deficit:.1} GiB"
                ));
            }
        }
        let Some(chosen) = self.pick_auto_card(eligible) else {
            let mut reason = if deficits.is_empty() {
                "no enabled card met the placement gate".to_string()
            } else {
                deficits.join("; ")
            };
            if reason.is_empty() {
                reason = "no enabled card met the placement gate".to_string();
            }
            self.refuse_placement(job_id, AdmissionError::NoCardFits { reason });
            return;
        };
        let Some(selected) = self.witness.selected_gpu_card(&chosen) else {
            let reason = self
                .witness
                .card_resolution_error(&chosen)
                .unwrap_or_else(|| {
                    "the witness could not resolve this card; missing cards fail closed".to_string()
                });
            self.refuse_placement(
                job_id,
                AdmissionError::CardPlacement {
                    card: self.card_display_label(&chosen),
                    reason,
                },
            );
            return;
        };
        self.record_card_resolved(&chosen, selected);
        if let Some(mut entry) = self
            .catalog
            .iter()
            .find(|entry| entry.name == model)
            .cloned()
        {
            self.refresh_fit_on_admit_for(&mut entry, Some(&chosen));
            if let Ok(need) = Self::booking_need(&entry) {
                if let Some(job) = self.jobs.get_mut(&job_id) {
                    job.need = need;
                }
            }
        }
        if let Some(job) = self.jobs.get_mut(&job_id) {
            job.card_id = Some(chosen.clone());
        }
        let sample = samples
            .remove(&chosen)
            .unwrap_or_else(|| Err("no per-card sample was dispatched".to_string()));
        self.finish_admit(job_id, Some(sample), None);
    }

    /// The enabled cards that auto placement may consider.
    fn auto_candidate_ids(&self) -> Vec<String> {
        self.cfg
            .gpus
            .iter()
            .filter(|card| card.enabled && card.allow_inference)
            .map(|card| card.id.trim().to_string())
            .collect()
    }

    /// Same-slot credit for one target card with the same posture-specific
    /// figure `finish_admit` uses: a whole-machine row credits the booking,
    /// while every other posture credits the projected release. An occupant on
    /// another card supplies no credit to this card.
    fn card_victim_credit(&self, job_id: JobId, card_id: &str, occupied: f64, whole: bool) -> f64 {
        let Some(slot) = self.jobs.get(&job_id).and_then(|job| job.slot) else {
            return 0.0;
        };
        let Some(occupant) = self.slots.get(slot).and_then(|slot| slot.occupant.as_ref()) else {
            return 0.0;
        };
        if occupant.card_id.as_deref() != Some(card_id) || occupant.ram_need.is_some() {
            return 0.0;
        }
        if whole {
            occupant.need.0
        } else {
            occupant
                .need
                .0
                .max(occupant.live_measured_gb.unwrap_or(0.0))
                .min(occupied)
        }
    }

    /// Deterministic auto placement tie-break: configured-total match, no display
    /// output, largest total, then UUID and resolved index.
    fn pick_auto_card(&self, eligible: Vec<AutoCandidate>) -> Option<String> {
        let tolerance = self.cfg.witness_tolerance_gb;
        let configured = self.cfg.vram_total_gb;
        let mut best: Option<AutoCandidate> = None;
        for candidate in eligible {
            let replace = match &best {
                None => true,
                Some(current) => {
                    let pref = candidate_preference(&candidate, current, configured, tolerance);
                    pref == std::cmp::Ordering::Greater
                }
            };
            if replace {
                best = Some(candidate);
            }
        }
        best.map(|candidate| candidate.card_id)
    }

    /// Refuses one pool placement and terminalizes the load row with the named
    /// refusal.
    fn refuse_placement(&mut self, job_id: JobId, error: AdmissionError) {
        let error = SchedulerError::Admission(error);
        if self
            .jobs
            .get(&job_id)
            .is_some_and(|job| vocab::transition_allowed(job.state, SwapState::AdmitFail))
        {
            self.step(job_id, SwapState::AdmitFail);
        }
        self.log_refusal(job_id, &error, "placement");
        self.finish(job_id, Err(error), "placement refused");
    }

    /// The shared admitted tail of both ladders: the one rung derivation, at the
    /// single point where a gate has said yes, and the release-or-spawn commit.
    /// Refusal arms never reach here — each one already logs `admission refused`
    /// with its numbers through `log_refusal`, so the rung line names only the
    /// rung (B6: the decision quotes its rung, the numbers stay where they
    /// already live).
    fn finish_admit_tail(&mut self, job_id: JobId) {
        let Some((release_first, no_victims, no_reclaim, model, category)) =
            self.jobs.get(&job_id).map(|job| {
                (
                    job.release_first,
                    job.victims.is_empty(),
                    job.reclaim.victims.is_empty(),
                    job.model.clone(),
                    job.category,
                )
            })
        else {
            self.log_invariant_missing_job(job_id, "admission tail");
            return;
        };
        let path = if release_first {
            AdmissionPath::ReleaseFirst
        } else if no_victims && no_reclaim {
            AdmissionPath::FitsNow
        } else {
            AdmissionPath::Drain
        };
        if let Some(job) = self.jobs.get_mut(&job_id) {
            job.path = Some(path);
        }
        tracing::info!(
            %job_id,
            path = ?path,
            model = %model,
            category = ?category,
            "admission path"
        );
        // The adapter validates the launch before any eviction. If it refuses,
        // the resident model and every victim must survive unchanged.
        if let Err(error) = self.preflight_spec(job_id) {
            self.step(job_id, SwapState::AdmitFail);
            self.log_refusal(job_id, &error, "launch");
            self.finish(job_id, Err(error), "launch refused");
            return;
        }
        // The gate has decided yes and the launch is buildable: answer the async
        // load's early channel here, before any eviction or spawn can still fail.
        // A later failure rides the job row — the accepted caller already polls it.
        let verdict_waiters = self
            .jobs
            .get_mut(&job_id)
            .map(|job| std::mem::take(&mut job.verdict_waiters))
            .unwrap_or_default();
        for waiter in verdict_waiters {
            let _ = waiter.send(Ok(Reply::Accepted {
                job: job_id,
                model: model.clone(),
                category,
                queued: false,
            }));
        }
        if !self.step(job_id, SwapState::Quiesce) || !self.step(job_id, SwapState::Dispose) {
            return;
        }
        if self
            .jobs
            .get(&job_id)
            .is_some_and(|job| job.victim.is_none())
            && !self.dequeue_victim(job_id)
        {
            self.dequeue_reclaim_victim(job_id);
        }
        if self
            .jobs
            .get(&job_id)
            .is_some_and(|job| job.victim.is_some())
        {
            self.start_release_prefetch(job_id);
            if !self.spawn_kill_confirm(job_id) {
                self.finish(
                    job_id,
                    Err(Self::invariant_error("release task follows admission")),
                    "invariant",
                );
            }
        } else if !self.begin_spawn(job_id) {
            self.finish(
                job_id,
                Err(Self::invariant_error("begin spawn after admission")),
                "invariant",
            );
        }
    }

    /// The Admit decision of the RAM ladder. The
    /// host reading is the budget, with the card's arithmetic and the card's
    /// honesty rules: `ram_total - ram_reserve - observed ram_used`, credited
    /// once for the same-slot RAM resident this job is about to release and
    /// debited for what other loads have already committed to RAM. No launch
    /// floor and no VRAM deficit. A host-RAM shortage asks the same
    /// planner as the card leg, over Ram residents only (the RAM-planning
    /// ruling): the plan
    /// runs its victims through the unchanged release path. A GPU resident's
    /// host RAM rides the witness reading and never enters the releasable
    /// set — it is named as an uncontrolled blocker, the same posture as a
    /// foreign holder on the card. Any other named holder rides the refusal
    /// as a blocker and unattributable host RAM rides the `unreleasable`
    /// figure (the correct product outcome of DOCTRINE 3: a refusal that
    /// explains itself). A missing host reading refuses fail-closed, exactly
    /// as a dead card witness does (DOCTRINE 4): there is no ledger-only mode
    /// for RAM.
    fn finish_admit_ram(&mut self, job_id: JobId, ram: Option<crate::witness::RamSample>) {
        let Some(sample) =
            ram.filter(|s| s.total_gib.is_finite() && s.used_gib.is_finite() && s.total_gib > 0.0)
        else {
            self.step(job_id, SwapState::AdmitFail);
            let error = SchedulerError::Admission(AdmissionError::WitnessUnavailable {
                reason: "ram witness: no host reading to budget against".to_string(),
            });
            self.log_refusal(job_id, &error, "witness");
            self.finish(job_id, Err(error), "ram witness down");
            return;
        };
        // The card leg's negative-reading rule, mirrored here (DOCTRINE item 4):
        // a finite negative `used` would INFLATE the compared free instead of
        // shrinking it. Reachable at this decision point without any parser
        // defect: the host witness is an open set — `Arc<dyn RamWitness>` is
        // injected (its honesty rule is `None`, not a figure range), and even
        // the live reader computes `used` as a float subtraction
        // `total - available`, which a contradicting kernel figure turns
        // negative. So the decision point itself fails closed on it before any
        // arithmetic, never a silent clamp and never a flattering figure.
        if sample.used_gib < 0.0 {
            self.step(job_id, SwapState::AdmitFail);
            let error = SchedulerError::Admission(AdmissionError::WitnessUnavailable {
                reason: format!(
                    "unreadable ram witness reading: {} GiB used",
                    sample.used_gib
                ),
            });
            self.log_refusal(job_id, &error, "witness");
            self.finish(job_id, Err(error), "ram witness unreadable");
            return;
        }
        let Some((need, job_slot)) = self
            .jobs
            .get(&job_id)
            .map(|job| (job.ram_need.unwrap_or_default(), job.slot))
        else {
            self.log_invariant_missing_job(job_id, "ram admit decision");
            return;
        };
        let reserve = Gibibytes(self.cfg.ram_reserve_gb);
        // Defense in depth (the card leg's rule, mirrored): a NaN need would
        // make every comparison false and read as "fits".
        if need.0.is_nan() {
            self.step(job_id, SwapState::AdmitFail);
            let error = SchedulerError::Admission(AdmissionError::UnderSpecified);
            self.log_refusal(job_id, &error, "bad-size");
            self.finish(job_id, Err(error), "under-specified");
            return;
        }
        // The bytes this job is about to reclaim are still physically held at
        // sample time, so they are credited — once, through the RAM ledger
        // (a GPU resident's host RAM is never credited: it is not booked
        // anywhere, it rides the reading). What other loads have committed to
        // RAM but not yet installed is debited, or two concurrent loads spend
        // the same host GiB.
        let same_slot_credit = job_slot
            .and_then(|slot| self.slots.get(slot))
            .and_then(|slot| slot.occupant.as_ref())
            .and_then(|o| o.ram_need)
            .map_or(0.0, |n| n.0);
        let in_flight = self.ram_in_flight_need(job_id);
        let free = Gibibytes(
            sample.total_gib - self.cfg.ram_reserve_gb - sample.used_gib + same_slot_credit
                - in_flight,
        );
        if let Some(job) = self.jobs.get_mut(&job_id) {
            // G13 on both ladders, and the same pair the card drain re-check
            // reads between victim releases (events): the figures this gate
            // actually compared, never the flattering ones.
            job.free_at_admit = Some(free);
            job.observed_at_admit = Some(sample.total_gib - sample.used_gib);
        }
        self.set_timing(job_id, |t| &mut t.admit_ms);
        let gate_target = need.0;
        if let Some(job) = self.jobs.get_mut(&job_id) {
            job.gate_target = Some(gate_target);
        }
        if free.0 < need.0 {
            // The same victim planner as the card leg, over Ram residents
            // only: a host-RAM shortage evicts Ram
            // residents through the unchanged release path, never a GPU
            // resident — its host RAM rides the reading, uncontrolled.
            // The card sample never drives the RAM ladder: the planner
            // credit for a sole booked GPU resident is a CARD figure, and a
            // RAM deficit never spends one (`None` keeps every RAM figure
            // exactly the booking it was).
            match self.plan_victims(job_id, need.0 - free.0, None, None) {
                VictimPlan::Planned(victims) => {
                    let names: Vec<String> = victims.iter().map(|v| v.model.clone()).collect();
                    if let Some(job) = self.jobs.get_mut(&job_id) {
                        job.victims = victims;
                    }
                    tracing::info!(
                        %job_id,
                        victims = ?names,
                        deficit_gib = need.0 - free.0,
                        "ram admission short: evicting RAM victims"
                    );
                }
                VictimPlan::Invariant(reason) => {
                    self.step(job_id, SwapState::AdmitFail);
                    let error = Self::invariant_error(&reason);
                    self.log_refusal(job_id, &error, "planner");
                    self.finish(job_id, Err(error), "invariant");
                    return;
                }
                // The never-releasable slot list is the card pre-refuse's read;
                // the RAM ladder never bounds a ceiling with it (no settle
                // pre-refuse exists on this leg), so the arm drops it.
                VictimPlan::NoPlan(considered, blockers, _) => {
                    self.step(job_id, SwapState::AdmitFail);
                    // Mirrored on the RAM leg: the RAM no eviction can
                    // reclaim is the host reading minus the same-slot credit
                    // and every Ram candidate the planner considered.
                    // Blockers — GPU residents, matrix-refused and `min_turn`
                    // holders — never count as releasable (the ownership
                    // principle).
                    let releasable =
                        same_slot_credit + considered.iter().map(|v| v.need_gib).sum::<f64>();
                    let facts = BudgetFacts {
                        budget: Some(budget::free_gb(
                            Gibibytes(sample.total_gib),
                            reserve,
                            self.ram_ledger_sum(),
                        )),
                        observed_free: Some(Gibibytes(sample.total_gib - sample.used_gib)),
                        unreleasable: Some(Gibibytes((sample.used_gib - releasable).max(0.0))),
                        used_gib: Some(Gibibytes(sample.used_gib)),
                        booked_total: Some(self.ram_ledger_sum()),
                    };
                    let error = AdmissionError::InsufficientRam {
                        need,
                        // G13: the compared figure, never the flattering one.
                        free,
                        reserve,
                        facts: Box::new(facts),
                        victims_considered: considered,
                        blockers,
                        wait_hint: self.wait_hint(job_id),
                    };
                    self.log_refusal(job_id, &SchedulerError::Admission(error.clone()), "gate");
                    self.finish(
                        job_id,
                        Err(SchedulerError::Admission(error)),
                        "admission refused",
                    );
                    return;
                }
            }
        }
        if crate::observability::extended_logging() {
            let Some(job) = self.jobs.get(&job_id) else {
                self.log_invariant_missing_job(job_id, "ram admission decision log");
                return;
            };
            tracing::info!(
                %job_id,
                model = %job.model,
                resource = ?job.resource,
                ram_need_gib = job.ram_need.map(|n| n.0),
                ram_free_gib = free.0,
                ram_used_gib = sample.used_gib,
                ram_total_gib = sample.total_gib,
                reserve_gib = self.cfg.ram_reserve_gb,
                booked_gib = self.ram_in_flight_need(job_id),
                victim = ?job.victim.as_ref().map(|v| v.model.clone()),
                victims = ?job.victims.iter().map(|v| v.model.clone()).collect::<Vec<_>>(),
                gate_gib = gate_target,
                "admission decision (extended)"
            );
        }
        self.finish_admit_tail(job_id);
    }

    /// The card leg under its one-reading shape, for pins that drive the VRAM
    /// gate directly: a VRAM row never carries a host reading (the dispatcher
    /// in [`Self::start_queued_load`] sends it `None` RAM exactly like this),
    /// so this is the real dispatched shape, not a test stand-in.
    #[cfg(test)]
    pub(super) fn finish_admit_card(
        &mut self,
        job_id: JobId,
        sample: Result<crate::budget::MemorySample, String>,
    ) {
        self.finish_admit(job_id, Some(sample), None);
    }

    /// Park a gate-short load instead of refusing it (operator rulings):
    /// when the whole deficit is covered by
    /// waitable sources — other loads' paper bookings (`deficit <= in_flight`
    /// with no candidate, the booking-park rule) and/or a release already in
    /// progress (`deficit <= in_flight + releasing`, no candidate needed, the
    /// release-park extension) — with no same-slot victim and a reachable floor
    /// (a release wait also requires no named non-releasing blocker; the
    /// booking park has no blocker gate), the row returns to the
    /// parked shape the queue path already owns — state `Idle`, no slot claim,
    /// one queue place in `pending`, waiters still attached, no terminal row,
    /// no fault — and the terminal funnel ([`super::ActorState::finish`])
    /// re-gates it through the ordinary `start_pending` arm path the moment a
    /// booking leaves the gate or a release terminalizes.
    ///
    /// Never a credit of paper with physical bytes: a parked row books nothing
    /// (`SwapState::reserves_vram` excludes `Idle`, so it never enters anyone's
    /// `in_flight_need`), the in-progress release is a projection this row
    /// never books, every re-gate re-reads the live witness (DOCTRINE 4), and
    /// when the waitable sources are gone but the room is not there — the
    /// release failed unconfirmed, the booking died without freeing — the park
    /// guard fails and the ordinary named `AdmitFail` runs: the wait therefore
    /// cannot swallow a real refusal or spin forever.
    fn park_short_on_waitable_sources(
        &mut self,
        job_id: JobId,
        deficit: f64,
        in_flight: f64,
        releasing: f64,
        releasing_models: &[String],
    ) {
        let Some(slot) = self.jobs.get(&job_id).and_then(|job| job.slot) else {
            invariant_guard!(self, job_id, "the park arm checked the row has a slot")
        };
        let booked: Vec<String> = self
            .jobs
            .iter()
            .filter(|(id, job)| {
                **id != job_id
                    && job.kind == JobKind::Load
                    && !job.terminal
                    && job.ram_need.is_none()
                    && job.state.reserves_vram()
            })
            .map(|(_, job)| format!("{} ({:.1} GiB)", job.model, job.need.map_or(0.0, |n| n.0)))
            .collect();
        self.step(job_id, SwapState::Idle);
        if let Some(slot_state) = self.slots.get_mut(slot) {
            if slot_state.job == Some(job_id) {
                slot_state.job = None;
            }
        }
        // A row armed on a slot holds no queue place there by construction
        // (every arm path removes it first). A stale one would strand its
        // waiter silently, so it is answered exactly like the park path's
        // supersede answers a queued row.
        if let Some(older) = self.pending.get(&slot).copied() {
            if older != job_id {
                self.pending.remove(&slot);
                self.finish_queued_load(
                    older,
                    Err(SchedulerError::Cancelled(
                        "superseded by a newer load before it started".to_string(),
                    )),
                    "cancelled",
                );
            }
        }
        self.pending.insert(slot, job_id);
        let model = self
            .jobs
            .get(&job_id)
            .map(|job| job.model.clone())
            .unwrap_or_default();
        // A park is a decision point too: the async load learns it is queued
        // behind the in-flight bookings or the release in progress, while its row
        // keeps the queue place it can be polled on.
        if let Some(job) = self.jobs.get_mut(&job_id) {
            let category = job.category;
            for waiter in std::mem::take(&mut job.verdict_waiters) {
                let _ = waiter.send(Ok(Reply::Accepted {
                    job: job_id,
                    model: model.clone(),
                    category,
                    queued: true,
                }));
            }
        }
        let slot_index = self.slots.get(slot).map(|slot| slot.index).unwrap_or(slot);
        tracing::info!(
            %job_id,
            %model,
            slot = slot_index,
            deficit_gib = deficit,
            in_flight_gib = in_flight,
            in_flight_models = ?booked,
            releasing_gib = releasing,
            releasing_models = ?releasing_models,
            "admission short only on waitable sources (in-flight bookings, a release in progress): parking to wait for them and re-gate, not refusing"
        );
    }

    /// What this refusal honestly knows about waiting, computed at decision
    /// time beside the numbers the gate compared.
    ///
    /// The queue rule, defined once here: `queue_position` is the one-based
    /// place behind the loads already ahead of the refused request — every
    /// other non-terminal `Load` ledger row in the refused job's category,
    /// whether in flight or parked, plus this request itself. `None` when
    /// nothing is ahead: a refusal that got no queue place returns null,
    /// because the harness placed this request nowhere and quoting "position
    /// 1" would describe a queue that does not exist. Unload jobs are not
    /// loads and never count.
    ///
    /// `expected_release_s` is the ring's median release duration (seconds).
    /// `None` until the first driver-confirmed release: the estimate is then
    /// absent from the refusal, never invented from a default.
    pub(super) fn wait_hint(&self, refused: JobId) -> WaitHint {
        let Some(category) = self.jobs.get(&refused).map(|job| job.category) else {
            return WaitHint::default();
        };
        let ahead = self
            .jobs
            .iter()
            .filter(|(id, job)| {
                **id != refused
                    && job.kind == JobKind::Load
                    && !job.terminal
                    && job.category == category
            })
            .count();
        WaitHint {
            expected_release_s: self.release_samples.median_s(),
            queue_position: (ahead > 0).then(|| ahead as u32 + 1),
        }
    }

    /// Every holder that keeps a `whole` row from the machine: an occupant of
    /// a slot other than the load's own, and every other non-terminal load
    /// that has booked room (`SwapState::reserves_vram`). The request's own
    /// slot is deliberately not a holder there: an explicit same-slot load of
    /// a whole row IS a replacement of that occupant: replacing the named target of the request
    /// is the request itself, never an eviction to get room; its booked need
    /// is already credited in the compared figure). Each holder rides
    /// [`AdmissionError::WholeMachineBusy`] as a named blocker with the
    /// reason "whole machine requested"; a foreign resident the harness
    /// cannot name rides the `unreleasable` figure instead.
    fn whole_machine_holders(
        &self,
        job_id: JobId,
        card_id: Option<&str>,
    ) -> Vec<crate::budget::BlockerInfo> {
        let own_slot = self.jobs.get(&job_id).and_then(|job| job.slot);
        let mut holders = Vec::new();
        for (index, slot) in self.slots.iter().enumerate() {
            if Some(index) == own_slot {
                continue;
            }
            if let Some(occupant) = &slot.occupant {
                if occupant.ram_need.is_some() {
                    // A CPU-resident holder holds no card bytes: the
                    // whole-machine gate is a card posture (operator ruling),
                    // and a `whole` GPU request is never blocked
                    // by a host-RAM resident.
                    continue;
                }
                if card_id.is_some_and(|card| occupant.card_id.as_deref() != Some(card)) {
                    continue;
                }
                holders.push(crate::budget::BlockerInfo {
                    model: occupant.model.clone(),
                    category: slot.category.to_string(),
                    reason: "whole machine requested".to_string(),
                });
            }
        }
        for (id, job) in self.jobs.iter() {
            if *id == job_id
                || job.kind != JobKind::Load
                || job.terminal
                || job.ram_need.is_some()
                || !job.state.reserves_vram()
                || card_id.is_some_and(|card| job.card_id.as_deref() != Some(card))
            {
                continue;
            }
            holders.push(crate::budget::BlockerInfo {
                model: job.model.clone(),
                category: job.category.to_string(),
                reason: "whole machine requested".to_string(),
            });
        }
        holders
    }

    /// The planner, one code path for both ladders (operator ruling):
    /// it plans the resource the job row is short on, read
    /// from `Job::resource`. Among occupants evictable by this job's category
    /// in the planned resource, pick the cheapest sufficient set (exhaustive
    /// over the ≤9 slots; tie-break: fewer victims). Hard filters first — a
    /// non-evictable occupant becomes a named blocker, never a candidate, and
    /// so does a holder still inside its `min_turn` guard, and a
    /// resident a live job has already committed to release — that release is
    /// running and is never re-planned as a second victim. The resource
    /// filter is the first hard filter and is strict in both directions: a
    /// VRAM deficit never considers or blames a Ram resident (it holds no
    /// card bytes), and a RAM deficit never spends a GPU occupant — its host
    /// RAM rides the witness reading like a foreign holder on the card, so it
    /// is named as an uncontrolled blocker but never considered. The
    /// `evictable_by` matrix stays category-scoped and resource-agnostic.
    /// Release order: least-protected first, LRU within a category.
    ///
    /// When `card` carries a real witness reading and the planned resource is
    /// the card, a victim that is the only installed GPU resident on the card
    /// is planned at `max(book, its own live bytes)` — the sole-resident
    /// planner credit (per the DECISIONS 2026-11-26 rows): a live greedy resident
    /// often books far below what the card says it holds, and a swap that
    /// physically fits must not die on paper. The live figure never counts a
    /// foreign or unattributable byte; with more than one GPU resident, or
    /// with no card reading, every figure stays exactly the booking it was.
    /// The credit is a projection for the planner alone — the physical gate,
    /// the settle re-gate, and the in-flight debit are unchanged, and it
    /// never books a byte.
    fn plan_victims(
        &self,
        job_id: JobId,
        deficit: f64,
        card: Option<&crate::budget::MemorySample>,
        card_id: Option<&str>,
    ) -> VictimPlan {
        let Some((load_category, job_slot, planned)) = self
            .jobs
            .get(&job_id)
            .map(|job| (job.category, job.slot, job.resource))
        else {
            return VictimPlan::Invariant("the load row exists while planning victims".to_string());
        };
        // The sole-resident test, computed once: exactly one installed GPU
        // resident on the whole card (paper and in-flight rows never count —
        // they hold no measured bytes). Only then may the planner spend the
        // witness bound, and only on the card ladder with a real reading.
        let gpu_residents = self
            .slots
            .iter()
            .filter(|slot| slot.occupant.as_ref().is_some_and(|o| o.ram_need.is_none()))
            .filter(|slot| {
                card_id.is_none_or(|card| {
                    slot.occupant
                        .as_ref()
                        .is_some_and(|occupant| occupant.card_id.as_deref() == Some(card))
                })
            })
            .count();
        let sole_gpu_resident =
            card.is_some() && planned == crate::model::Resource::Gpu && gpu_residents == 1;
        // Every pid a harness slot owns — the resident list the foreign-byte
        // test subtracts. Occupants only: a paper booking has no process and
        // its bytes are not attributable, so they are never credited.
        let harness_pids: Vec<u32> = if sole_gpu_resident {
            self.slots
                .iter()
                .filter_map(|slot| slot.occupant.as_ref())
                .filter(|occupant| {
                    card_id.is_none_or(|card| occupant.card_id.as_deref() == Some(card))
                })
                .map(|occupant| occupant.ticket.pid)
                .collect()
        } else {
            Vec::new()
        };
        // The one resource this job is short on: a Ram row deficits its
        // `ram_need`, every other row the card. The filter below is derived
        // from the row, so the two arms of the gate can never ask the planner
        // for the other ladder's bytes.
        let evictable_by = |category: CategoryId| {
            self.cfg
                .categories
                .iter()
                .find(|cat| cat.id == category)
                .map(|cat| cat.evictable_by.clone())
                .unwrap_or_default()
        };
        let mut candidates: Vec<(usize, f64, usize)> = Vec::new();
        let mut considered = Vec::new();
        let mut blockers = Vec::new();
        // The slots whose occupant this decision can never release: the
        // `min_turn` and matrix refusals below — recorded by slot index, the
        // occupant's identity, never by model name — feed the pre-refuse
        // ceiling bound so a same-model occupant in another slot is never
        // mistaken for the refused one. A committed release (the
        // `RELEASE_IN_PROGRESS_REASON` blocker) is leaving under command and
        // never enters this list.
        let mut never_releasable_slots: Vec<usize> = Vec::new();
        for (index, slot) in self.slots.iter().enumerate() {
            if job_slot == Some(index) {
                continue; // the same-slot replacement is already accounted
            }
            let Some(occupant) = &slot.occupant else {
                continue;
            };
            if card_id.is_some_and(|card| occupant.card_id.as_deref() != Some(card)) {
                continue; // a victim on another card supplies no credit to this card
            }
            // The resource filter, first and strict (operator ruling):
            // a resident of the other resource never competes.
            // A CPU resident holds no VRAM — on the VRAM planner it is never
            // a candidate, never even "considered", and never a named
            // blocker. A GPU occupant on the RAM planner holds real but
            // uncontrolled host RAM — it rides the witness reading like a
            // foreign holder rides the card, so it is named as an
            // uncontrolled holder but never considered and never enters the
            // RAM releasable set.
            let holds_ram = occupant.ram_need.is_some();
            if holds_ram != (planned == crate::model::Resource::Ram) {
                if planned == crate::model::Resource::Ram {
                    blockers.push(crate::budget::BlockerInfo {
                        model: occupant.model.clone(),
                        category: slot.category.to_string(),
                        reason: "a GPU resident's RAM rides the host reading and is never under \
                                 the RAM gate's control"
                            .to_string(),
                    });
                }
                continue;
            }
            // A resident a live job has already committed to release is a
            // blocker, never a victim: its release is already running, a second
            // plan would
            // queue a double kill for one engine, and the park arm reads this
            // exact named blocker as the waitable fact. This covers the
            // operator-unload resident and any other resident another live job
            // committed to release (a cross-slot drain victim), so the
            // planner never re-plans a victim that is already being released.
            // (The pre-existing arm path — `start_queued_load` books the
            // same-slot occupant as the request's own victim regardless of a
            // committed release — predates and is out of this rule's scope;
            // the same-slot skip above covers that site.)
            if self.is_committed_release_target(&occupant.ticket) {
                blockers.push(crate::budget::BlockerInfo {
                    model: occupant.model.clone(),
                    category: slot.category.to_string(),
                    reason: crate::budget::RELEASE_IN_PROGRESS_REASON.to_string(),
                });
                continue;
            }
            // The figure this occupant frees in the planned resource: its RAM
            // booking on the RAM planner, its VRAM booking on the card one —
            // except for the sole installed GPU resident on a real reading,
            // which the planner credits at its own live bytes when the card
            // says it holds more than it booked (the ruled figure:
            // `max(booking, card holds minus other installed
            // bookings minus foreign/unattributable bytes)`, bounded by the
            // witness; under the sole test "other installed bookings" is the
            // empty sum, and the figure's own `max()` keeps the booking
            // when it is the larger figure).
            let figure = match (card, sole_gpu_resident) {
                (Some(sample), true) => Self::sole_resident_credit(
                    sample,
                    &harness_pids,
                    occupant,
                    occupant.ram_need.map_or(occupant.need.0, |need| need.0),
                ),
                _ => occupant.ram_need.map_or(occupant.need.0, |need| need.0),
            };
            let allowed_list = evictable_by(slot.category);
            if allowed_list.contains(&load_category) {
                // `min_turn` juggle guard: a holder
                // whose current turn is younger than the row's knob is a named
                // blocker, never a candidate, so an A-B-A-B ping-pong cannot
                // spend a measured 14-45 s swap on every hop. The knob is read
                // from the catalog at decision time, never copied onto the job
                // row: parked and superseded rows outlive their yaml edits, and
                // only the catalog entry is what the operator last wrote. A
                // name absent from the catalog has no evidence of a guard, so
                // it behaves exactly as `None` (absence of evidence is never
                // evidence of a guard). The turn clock is `Occupant::loaded_at`,
                // the install instant — read here, inside the actor, the only
                // place allowed to consult wall-clock state (no new state, no
                // arithmetic outside the actor).
                let guard = self
                    .catalog
                    .iter()
                    .find(|entry| entry.name == occupant.model)
                    .and_then(|entry| entry.min_turn_s);
                if let Some(min_turn) = guard {
                    let served = occupant.loaded_at.elapsed().as_secs();
                    if served < min_turn {
                        blockers.push(crate::budget::BlockerInfo {
                            model: occupant.model.clone(),
                            category: slot.category.to_string(),
                            reason: format!("served {served}s of its {min_turn}s min_turn guard"),
                        });
                        never_releasable_slots.push(index);
                        continue;
                    }
                }
                candidates.push((index, figure, allowed_list.len()));
                considered.push(crate::budget::VictimInfo {
                    model: occupant.model.clone(),
                    category: slot.category.to_string(),
                    need_gib: figure,
                });
            } else {
                let reason = if allowed_list.is_empty() {
                    format!("nothing may evict {}", slot.category)
                } else {
                    format!(
                        "only {} can evict {}",
                        allowed_list
                            .iter()
                            .map(|c| c.to_string())
                            .collect::<Vec<_>>()
                            .join(" and "),
                        slot.category
                    )
                };
                blockers.push(crate::budget::BlockerInfo {
                    model: occupant.model.clone(),
                    category: slot.category.to_string(),
                    reason,
                });
                never_releasable_slots.push(index);
            }
        }
        let n = candidates.len();
        if n == 0 {
            return VictimPlan::NoPlan(considered, blockers, never_releasable_slots);
        }
        // Exhaustive cheapest covering subset (n ≤ 9 slots → ≤512 masks).
        //
        // Ties break by disposability — how many categories may evict a victim — and
        // never by slot order. RP lists only WORK as an evictor while AUX lists WORK
        // and RP, so when two victims cost the same and either would do, the more
        // disposable category must be the one released. Comparing masks in iteration
        // order evicted RP, the costlier model to bring back, purely because its slot
        // index precedes AUX's — which contradicted the release ordering below (T6).
        let mut best: Option<u32> = None;
        let mut best_sum = f64::INFINITY;
        let mut best_count = usize::MAX;
        let mut best_disposability = usize::MIN;
        for mask in 1u32..(1 << n) {
            let (mut sum, mut count, mut disposability) = (0.0, 0, 0);
            for (bit, (_, cost, protection)) in candidates.iter().enumerate() {
                if mask & (1 << bit) != 0 {
                    sum += cost;
                    count += 1;
                    disposability += protection;
                }
            }
            if sum + 1e-9 >= deficit
                && (sum < best_sum
                    || (sum <= best_sum + 1e-9
                        && (count < best_count
                            || (count == best_count && disposability > best_disposability))))
            {
                best_sum = sum;
                best_count = count;
                best_disposability = disposability;
                best = Some(mask);
            }
        }
        let Some(mask) = best else {
            return VictimPlan::NoPlan(considered, blockers, never_releasable_slots);
        };
        // Release order: least-protected first (more categories may evict it),
        // LRU within the same protection level.
        let mut chosen: Vec<usize> = (0..n).filter(|bit| mask & (1 << bit) != 0).collect();
        chosen.sort_by(|&a, &b| {
            let (slot_a, slot_b) = (candidates[a].0, candidates[b].0);
            let prot = |index: usize| {
                self.slots
                    .get(index)
                    .map(|slot| evictable_by(slot.category).len())
                    .unwrap_or(0)
            };
            prot(slot_b).cmp(&prot(slot_a)).then_with(|| {
                let lru = |index: usize| {
                    self.slots
                        .get(index)
                        .and_then(|slot| slot.occupant.as_ref())
                        .map_or(Instant::now(), |o| o.loaded_at)
                };
                lru(slot_a).cmp(&lru(slot_b))
            })
        });
        let mut victims = Vec::with_capacity(chosen.len());
        for bit in chosen {
            let (index, freed, _) = candidates[bit];
            let Some(occupant) = self
                .slots
                .get(index)
                .and_then(|slot| slot.occupant.as_ref())
            else {
                return VictimPlan::Invariant("candidates come from live occupants".to_string());
            };
            victims.push(Victim {
                model: occupant.model.clone(),
                ticket: occupant.ticket.clone(),
                slot: index,
                evicted: true,
                cost: freed,
                card_id: occupant.card_id.clone(),
            });
        }
        VictimPlan::Planned(victims)
    }

    /// The sole-resident planner credit (per the DECISIONS 2026-11-26 rows): the
    /// only installed GPU resident on the card is planned at
    /// `max(booked, its own live bytes)`. The live figure is a projection
    /// bounded by the witness and it never counts a byte the reading cannot
    /// attribute to this resident: with per-process bytes it is the resident's
    /// own concrete figure (clamped by the card minus the concrete bytes of
    /// every pid no harness slot owns); with no per-process bytes — the WDDM
    /// degradation — only the resident's own witnessed fold is creditable,
    /// clamped by the reading. Nothing creditable at all means the figure is
    /// exactly the booking, and a paper or in-flight row is never here at all:
    /// this plans installed residents only. Never a booking, never a promise:
    /// the physical gate and the settle re-gate stay the truth this figure
    /// cannot overcommit through.
    fn sole_resident_credit(
        card: &crate::budget::MemorySample,
        harness_pids: &[u32],
        occupant: &super::Occupant,
        booked: f64,
    ) -> f64 {
        if !card.used_gib.is_finite() || card.used_gib < 0.0 {
            // A garbage reading credits nothing beyond the booking; the gate's
            // own fail-closed guard refuses the row this figure was for.
            return booked;
        }
        let concrete = card
            .own_gib(&[occupant.ticket.pid])
            .or(occupant.live_measured_gb)
            .unwrap_or(0.0);
        let foreign = if card.attribution == crate::budget::AttributionQuality::PerProcess {
            card.processes
                .iter()
                .filter(|(pid, used)| {
                    used.is_finite() && *used > 0.0 && !harness_pids.contains(pid)
                })
                .map(|(_, used)| *used)
                .sum::<f64>()
        } else {
            // No per-process reading: nothing here is attributable to a
            // foreign pid, and nothing foreign may be credited either — only
            // the resident's own fold rides the figure, never the raw `used`.
            0.0
        };
        let live = concrete.min((card.used_gib - foreign).max(0.0));
        booked.max(live).max(0.0)
    }

    /// The never-releasable lower bound for the same-slot pre-refuse ceiling
    /// (per the DECISIONS 2026-11-26 rows): the bytes no release this decision
    /// commands can return, proven conservatively. Holders are the exact
    /// occupants `plan_victims` refused — identified by slot index, the
    /// occupant's identity, never matched by model name: with the same model
    /// resident in two slots, a name join would count the other occupant's
    /// bytes (a live candidate's, or a committed release's, both reclaimable)
    /// and shrink the ceiling below a reading the settle window could pass —
    /// the exact wrong refusal the ruling sentence forbids. A holder's term
    /// is its own WITNESSED fold only: a booking is a projection, not a
    /// proven byte, and the sentence refuses only what "could never pass on
    /// ANY witness reading", which demands an under-claim (generous ceiling,
    /// fewer refusals); claiming un-witnessed booking excess into the bound
    /// would refuse a swap some witness reading could settle. A holder with
    /// no witnessed fold therefore contributes nothing — the accepted side of
    /// the fail-closed asymmetry: a truly permanent row whose holder carries
    /// no witnessed bytes keeps the wasted settle a release attempt buys,
    /// never a wrong pre-kill refusal. Plus the concrete per-process bytes
    /// the witness attributes to a pid no harness slot owns. A driver with no
    /// per-process bytes invents no foreign hold: the bound stays at its
    /// floor and a wrong release attempt stays the accepted residual (the
    /// DECISIONS 2026-11-26 row) — this figure refuses only what is provably
    /// unreachable, never a feasible swap.
    fn never_releasable_holds(
        &self,
        job_id: JobId,
        never_releasable_slots: &[usize],
        card: Option<&crate::budget::MemorySample>,
        card_id: Option<&str>,
    ) -> f64 {
        let occupied = card.map_or(0.0, |s| s.used_gib);
        let own_slot = self.jobs.get(&job_id).and_then(|job| job.slot);
        let mut holds = 0.0;
        let mut pids: Vec<u32> = Vec::new();
        for slot in &self.slots {
            if let Some(occupant) = &slot.occupant {
                if card_id.is_none_or(|card| occupant.card_id.as_deref() == Some(card)) {
                    pids.push(occupant.ticket.pid);
                }
            }
        }
        for &index in never_releasable_slots {
            let Some(occupant) = self
                .slots
                .get(index)
                .and_then(|slot| slot.occupant.as_ref())
            else {
                continue;
            };
            if occupant.ram_need.is_some() || Some(index) == own_slot {
                // A CPU resident holds no card bytes; the own-slot victim is
                // the release this decision commands, never a bound on it.
                // Defensive: the card planner records neither kind.
                continue;
            }
            if card_id.is_some_and(|card| occupant.card_id.as_deref() != Some(card)) {
                continue;
            }
            // Witnessed bytes only — the occupant's own fold is the single
            // figure the card proves for it; `min(occupied)` keeps even a
            // stale fold inside the reading's own ceiling.
            holds += occupant.live_measured_gb.unwrap_or(0.0).min(occupied);
        }
        if let Some(card) = card {
            if card.attribution == crate::budget::AttributionQuality::PerProcess {
                holds += card
                    .processes
                    .iter()
                    .filter(|(pid, used)| used.is_finite() && *used > 0.0 && !pids.contains(pid))
                    .map(|(_, used)| *used)
                    .sum::<f64>();
            }
        }
        holds.min(occupied.max(0.0))
    }

    /// Moves the next queued victim into the release slot; `false` when the queue
    /// is empty: victims are released one at a time.
    pub(super) fn dequeue_victim(&mut self, job_id: JobId) -> bool {
        let Some(job) = self.jobs.get_mut(&job_id) else {
            return false;
        };
        if job.victims.is_empty() {
            return false;
        }
        let next = job.victims.remove(0);
        job.victim = Some(next);
        true
    }

    /// Moves the next queued expert-offload reclaim victim into the release
    /// slot; `false` when the queue is empty.
    /// One at a time, like the deficit queue: every release runs the unchanged
    /// confirmed-release path, and the settle window still closes the drain
    /// before the spawn.
    pub(super) fn dequeue_reclaim_victim(&mut self, job_id: JobId) -> bool {
        let Some(job) = self.jobs.get_mut(&job_id) else {
            return false;
        };
        if job.reclaim.victims.is_empty() {
            return false;
        }
        let next = job.reclaim.victims.remove(0);
        job.victim = Some(next);
        true
    }

    /// Expert-offload RAM reclaim: on admission
    /// of a `cost: greedy` row on an engine carrying the `expert_offload`
    /// cell, queue every CPU-resident row whose booked host RAM is strictly
    /// greater than `expert_offload_evict_cpu_above_gb`, largest first, for
    /// drain through the unchanged victim release path. No host-RAM deficit
    /// is required and no host-RAM gate is created: a GPU row keeps the card
    /// gate it always had, and this rule only frees host RAM for the expert
    /// tier before the engine starts spilling to SSD.
    ///
    /// Filters, in order: `0` disables the whole rule; only the card ladder
    /// plans it (a RAM row is itself the CPU posture); `evictable_by` stays a
    /// hard category filter (a blocked row is *skipped with a reason*, never
    /// a failure — the ruling's "skip it rather than fail the load");
    /// `min_turn` stays a guard, and a young holder is skipped the same way.
    /// The same-slot occupant is never a reclaim victim: its release IS the
    /// replacement the request named. GPU residents hold no `ram_need`, so
    /// the resource filter drops them before any other question — they are
    /// never victims, never even named. `Victim::cost` stays `0.0`: a CPU
    /// release frees no card bytes, and the drain's gate re-check and the
    /// greedy booking must never see host GiB credited as VRAM.
    fn plan_expert_offload_reclaim(&mut self, job_id: JobId) {
        let threshold = self.cfg.expert_offload_evict_cpu_above_gb;
        let Some((greedy, card_ladder, expert, own_slot, load_category, release_first)) =
            self.jobs.get(&job_id).map(|job| {
                (
                    job.cost == crate::model::CostClass::Greedy,
                    job.resource == crate::model::Resource::Gpu,
                    crate::engine::policy::expert_offload_engine(&job.engine),
                    job.slot,
                    job.category,
                    job.release_first,
                )
            })
        else {
            self.log_invariant_missing_job(job_id, "expert reclaim plan");
            return;
        };
        // A release-first admission has not passed the gate yet — its spawn
        // is parked on the physical re-gate, and a kill made before that
        // verdict could destroy rows for a load that may still fail. Nothing
        // extra is evicted for a load the card has not honestly accepted.
        if threshold <= 0.0 || !greedy || !card_ladder || !expert || release_first {
            return;
        }
        let evictable_by = |category: CategoryId| {
            self.cfg
                .categories
                .iter()
                .find(|cat| cat.id == category)
                .map(|cat| cat.evictable_by.clone())
                .unwrap_or_default()
        };
        let mut candidates: Vec<(usize, f64, Victim)> = Vec::new();
        let mut skipped: Vec<(String, String)> = Vec::new();
        for (index, slot) in self.slots.iter().enumerate() {
            if own_slot == Some(index) {
                continue; // the same-slot replacement is the request, not a victim
            }
            let Some(occupant) = &slot.occupant else {
                continue;
            };
            // The resource filter, first and strict (the ruling's "GPU residents
            // are never victims"): only a CPU-resident row books host RAM.
            let Some(ram) = occupant.ram_need else {
                continue;
            };
            // STRICTLY greater than the threshold: a row at the threshold stays.
            if ram.0 <= threshold {
                continue;
            }
            let allowed_list = evictable_by(slot.category);
            if !allowed_list.contains(&load_category) {
                let reason = if allowed_list.is_empty() {
                    format!("nothing may evict {}", slot.category)
                } else {
                    format!(
                        "only {} can evict {}",
                        allowed_list
                            .iter()
                            .map(|c| c.to_string())
                            .collect::<Vec<_>>()
                            .join(" and "),
                        slot.category
                    )
                };
                skipped.push((occupant.model.clone(), reason));
                continue;
            }
            // `min_turn` stays a guard (the ruling: "min_turn ... still apply"),
            // and this drain is cross-category by construction. A holder inside
            // its guard is SKIPPED with the same reason the deficit planner
            // names, not a blocker that fails the load: host RAM is not a gate
            // here, so nothing waits on it. The knob is read from the catalog
            // at decision time, exactly as `plan_victims` reads it.
            let guard = self
                .catalog
                .iter()
                .find(|entry| entry.name == occupant.model)
                .and_then(|entry| entry.min_turn_s);
            if let Some(min_turn) = guard {
                let served = occupant.loaded_at.elapsed().as_secs();
                if served < min_turn {
                    skipped.push((
                        occupant.model.clone(),
                        format!("served {served}s of its {min_turn}s min_turn guard"),
                    ));
                    continue;
                }
            }
            candidates.push((
                index,
                ram.0,
                Victim {
                    model: occupant.model.clone(),
                    ticket: occupant.ticket.clone(),
                    slot: index,
                    evicted: true,
                    cost: 0.0,
                    card_id: occupant.card_id.clone(),
                },
            ));
        }
        // The ruling's sentence "the harness logs the decision and the
        // reclaimed total" holds for a decision that took nothing too: an
        // active rule that found no eligible victim still says so once,
        // naming the row and the threshold it compared. Largest booked
        // footprint first (the ruling's release order): the expert tier wants
        // the biggest host blocks, and draining them first returns the most
        // RAM before the engine starts spilling.
        candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
        let victims: Vec<Victim> = candidates.iter().map(|(_, _, v)| v.clone()).collect();
        let reclaimed = candidates.iter().map(|(_, figure, _)| *figure).sum::<f64>();
        let evicted: Vec<String> = victims.iter().map(|v| v.model.clone()).collect();
        let skipped_words: Vec<String> = skipped
            .iter()
            .map(|(model, reason)| format!("{model}: {reason}"))
            .collect();
        let model = self
            .jobs
            .get(&job_id)
            .map(|job| job.model.clone())
            .unwrap_or_default();
        if let Some(job) = self.jobs.get_mut(&job_id) {
            job.reclaim.victims = victims;
            job.reclaim.skipped = skipped;
            job.reclaim.gib = reclaimed;
        }
        tracing::info!(
            %job_id,
            model = %model,
            threshold_gib = threshold,
            evicted = ?evicted,
            reclaimed_gib = reclaimed,
            skipped = ?skipped_words,
            "expert-offload admit: host-RAM reclaim decision before the spawn"
        );
    }
}
