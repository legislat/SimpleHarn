//! Actor-side spawn lifecycle: the post-release settle window, the launch
//! preflight, the engine-port bind probe, the spawn, the readiness probe, the
//! ownership-scoped reap, and the bounded late-release watch. The state and the
//! actor loop stay owned by `mod.rs`.

use crate::engine::{EngineError, LaunchSpec, Probe, SpawnError};
use crate::model::ModelEntry;
use crate::ownership::{ResourceKind, SpawnTicket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::measured::MeasuredAnchor;
use super::{
    ActorMsg, ActorState, Event, JobId, SchedulerError, SwapState, Victim, PROBE_INTERVAL,
    RELEASE_POLL,
};

impl ActorState {
    /// §0.3 memory evidence: after a confirmed release, wait until the card has
    /// *physically* freed the gate target **plus the reserve guard band** — the same
    /// `vram_reserve_gb` the direct-admit gate subtracts (DOCTRINE item 4: the gate is
    /// `total - reserve - observed_used + credits`, and this window is the physical
    /// half of that same decision) — within the witness tolerance before the spawn
    /// fires. This is where a replacement load proves the card truly emptied (operator
    /// the stopper is observed VRAM, judged after release). The compare
    /// stays physical free against `max(need, launch floor) + vram_reserve_gb`
    /// with a one-sided tolerance: no ledger baseline is consulted — an
    /// unattributable desktop floor is not a leak — but the config guard band is, so a
    /// swap cannot reach the card state the no-release path refuses.
    ///
    /// A witness that dies mid-window fails **closed**, exactly as at admission: a
    /// confirmed release proves the port closed, never that the VRAM came back, and
    /// for a same-slot replacement this window is the only physical check the load
    /// ever gets. Only a deliberately silent (`ledger_only`) witness is waved
    /// through (review, 2026-10-26).
    ///
    /// A CPU-resident row takes the same shape over its own ladder — the host RAM
    /// witness and `ram_reserve_gb` — in [`Self::spawn_ram_settle_task`]; comparing
    /// it against a VRAM target would block a CPU load behind the very card the RAM
    /// ladder rules out.
    pub(super) fn spawn_settle_task(&mut self, job_id: JobId) -> bool {
        let Some(resource) = self.jobs.get(&job_id).map(|job| job.resource) else {
            self.log_invariant_missing_job(job_id, "settle task");
            return false;
        };
        if resource == crate::model::Resource::Ram {
            return self.spawn_ram_settle_task(job_id);
        }
        let tolerance = self.cfg.witness_tolerance_gb;
        let Some((gate, model, card_id)) = self.jobs.get(&job_id).map(|job| {
            (
                job.gate_target.unwrap_or(0.0),
                job.model.clone(),
                job.card_id.clone(),
            )
        }) else {
            self.log_invariant_missing_job(job_id, "card settle task");
            return false;
        };
        let reserve = card_id
            .as_deref()
            .map_or(self.cfg.vram_reserve_gb, |card| self.card_reserve_gb(card));
        // The figure the window actually compares: the planned gate plus the reserve
        // band the admit-time gate subtracted, so the swap path keeps the same guard
        // band as the no-release path.
        let required = gate + reserve;
        let deadline = Duration::from_secs(self.cfg.settle_timeout_s);
        let ledger_only = self.witness.ledger_only();
        let witness = Arc::clone(&self.witness);
        let tx = self.tx.clone();
        let handle = tokio::spawn(async move {
            let started = Instant::now();
            loop {
                match witness.sample_for_card(card_id.as_deref()).await {
                    Ok(sample) => {
                        // The admission gate's negative-reading rule rides this
                        // decision point too: `free_gib()` clamps its FLOOR, so
                        // a negative `used_gib` INFLATES the compared free past
                        // the card total and a garbage reading could settle the
                        // spawn green (the gate's own rationale applies verbatim
                        // — the witness is an open set, so the decision point
                        // itself fails closed). An unreadable reading holds the
                        // spawn exactly like a lost witness: wait, never a
                        // flattering figure.
                        if sample.used_gib < 0.0 {
                            tracing::warn!(
                                used_gib = sample.used_gib,
                                "unreadable witness reading during settle; holding the spawn until a sane reading answers"
                            );
                        } else if sample.freed_for(required, tolerance) {
                            let observed_free = sample.free_gib();
                            if crate::observability::extended_logging() {
                                tracing::info!(
                                    used_gib = sample.used_gib,
                                    total_gib = sample.total_gib,
                                    free_gib = observed_free,
                                    gate_gib = gate,
                                    reserve_gib = reserve,
                                    required_gib = required,
                                    "settle evidence (extended)"
                                );
                            }
                            let _ = tx.send(ActorMsg::Event {
                                job: job_id,
                                event: Event::Settled(Ok(())),
                            });
                            return;
                        }
                    }
                    Err(reason) => {
                        if ledger_only {
                            tracing::debug!(reason = %reason,
                                "no reading to settle against (ledger-only witness); proceeding");
                            let _ = tx.send(ActorMsg::Event {
                                job: job_id,
                                event: Event::Settled(Ok(())),
                            });
                            return;
                        }
                        tracing::warn!(reason = %reason,
                            "witness lost during settle; holding the spawn until it answers");
                    }
                }
                if started.elapsed() >= deadline {
                    let card_label = card_id.as_deref().map_or_else(String::new, |card| {
                        let label =
                            crate::gpu::card_label(card, witness.selected_gpu_card(card).as_ref());
                        format!("card `{label}`: ")
                    });
                    let numbers = match witness.sample_for_card(card_id.as_deref()).await {
                        Ok(sample) if sample.used_gib < 0.0 => {
                            // The timeout names the garbage it actually saw —
                            // never the inflated free the clamp would have
                            // printed (the fail-closed rule's other half: a
                            // refusal that misquotes its own figures is the
                            // same defect wearing a refusal's face).
                            tracing::warn!(
                                %job_id,
                                %model,
                                used_gib = sample.used_gib,
                                gate_gib = gate,
                                reserve_gib = reserve,
                                required_gib = required,
                                "settle timeout: the witness only ever answered garbage"
                            );
                            format!(
                                "{card_label}unreadable witness reading during settle: {} GiB used",
                                sample.used_gib
                            )
                        }
                        Ok(sample) => {
                            let observed_free = sample.free_gib();
                            // G13: the figures the window actually compared, reserve
                            // band named inside the required figure.
                            let msg = format!(
                                "{card_label}{:.1} GiB free after release, {:.1} GiB required incl. {:.1} GiB reserve (used {:.1} of {:.1})",
                                observed_free, required, reserve, sample.used_gib, sample.total_gib
                            );
                            // The load that never spawned must still be readable
                            // in the ring.
                            tracing::warn!(
                                %job_id,
                                %model,
                                used_gib = sample.used_gib,
                                total_gib = sample.total_gib,
                                free_gib = observed_free,
                                gate_gib = gate,
                                reserve_gib = reserve,
                                required_gib = required,
                                "settle timeout: the card never freed the required space"
                            );
                            msg
                        }
                        Err(reason) => {
                            tracing::warn!(%job_id, %model, reason = %reason, gate_gib = gate,
                                reserve_gib = reserve, required_gib = required,
                                "settle timeout: the witness never answered again");
                            format!("{card_label}witness lost during settle: {reason}")
                        }
                    };
                    let _ = tx.send(ActorMsg::Event {
                        job: job_id,
                        event: Event::Settled(Err(numbers)),
                    });
                    return;
                }
                tokio::time::sleep(PROBE_INTERVAL).await;
            }
        });
        self.attach_task(job_id, handle)
    }

    /// Memory evidence on the RAM ladder: after a **confirmed** Ram release,
    /// wait until the host witness
    /// has physically freed the RAM gate target **plus the `ram_reserve_gb` guard
    /// band** — the same physical half of the RAM admission decision the
    /// direct-admit leg judges — within the shared `witness_tolerance_gb`
    /// disagreement band and the existing `settle_timeout_s`, before the spawn
    /// fires. The release evidence (handle signaled + TCP refused + job-object
    /// reap, DOCTRINE 5) is this window's entry ticket, never its substitute:
    /// the drain reaches here only on a proven release, and a release nobody
    /// proven never spawns a settle at all (pinned by
    /// `a_ram_eviction_with_an_unconfirmed_release_installs_nothing_and_keeps_the_debit`).
    /// A silent host reading mid-window holds the spawn until it answers or the
    /// window expires — fail-closed, exactly as the card window above (there is
    /// no ledger-only mode for RAM). Windows returns physical pages at process
    /// exit, so the window is short in practice; the discipline is the point.
    fn spawn_ram_settle_task(&mut self, job_id: JobId) -> bool {
        let Some((gate, model)) = self
            .jobs
            .get(&job_id)
            .map(|job| (job.gate_target.unwrap_or(0.0), job.model.clone()))
        else {
            self.log_invariant_missing_job(job_id, "RAM settle task");
            return false;
        };
        let tolerance = self.cfg.witness_tolerance_gb;
        let reserve = self.cfg.ram_reserve_gb;
        // The figure the window actually compares: the planned RAM need plus the
        // reserve band the admit-time gate subtracted, so the swap path keeps the
        // same guard band as the no-release RAM path.
        let required = gate + reserve;
        let deadline = Duration::from_secs(self.cfg.settle_timeout_s);
        let ram_witness = Arc::clone(&self.ram_witness);
        let tx = self.tx.clone();
        let handle = tokio::spawn(async move {
            let started = Instant::now();
            loop {
                // The card window's negative-reading rule, mirrored: `free_gib()`
                // clamps its floor, so a negative host `used` inflates the
                // compared free and would settle the spawn green on garbage.
                // An unreadable host reading holds the spawn exactly like a
                // silent one — fail closed, wait, never a flattering figure.
                if let Some(sample) = ram_witness.sample().filter(|s| s.used_gib >= 0.0) {
                    if sample.freed_for(required, tolerance) {
                        if crate::observability::extended_logging() {
                            tracing::info!(
                                used_gib = sample.used_gib,
                                total_gib = sample.total_gib,
                                free_gib = sample.free_gib(),
                                gate_gib = gate,
                                reserve_gib = reserve,
                                required_gib = required,
                                "ram settle evidence (extended)"
                            );
                        }
                        let _ = tx.send(ActorMsg::Event {
                            job: job_id,
                            event: Event::Settled(Ok(())),
                        });
                        return;
                    }
                }
                if started.elapsed() >= deadline {
                    let numbers = match ram_witness.sample() {
                        Some(sample) if sample.used_gib < 0.0 => {
                            tracing::warn!(
                                %job_id,
                                %model,
                                used_gib = sample.used_gib,
                                gate_gib = gate,
                                reserve_gib = reserve,
                                required_gib = required,
                                "ram settle timeout: the host witness only ever answered garbage"
                            );
                            format!(
                                "unreadable ram witness reading during settle: {} GiB used",
                                sample.used_gib
                            )
                        }
                        Some(sample) => {
                            // G13: the figures the window actually compared, the
                            // reserve band named inside the required figure.
                            let msg = format!(
                                "{:.1} GiB RAM free after release, {:.1} GiB required incl. {:.1} GiB reserve (used {:.1} of {:.1})",
                                sample.free_gib(),
                                required,
                                reserve,
                                sample.used_gib,
                                sample.total_gib
                            );
                            tracing::warn!(
                                %job_id,
                                %model,
                                used_gib = sample.used_gib,
                                total_gib = sample.total_gib,
                                free_gib = sample.free_gib(),
                                gate_gib = gate,
                                reserve_gib = reserve,
                                required_gib = required,
                                "ram settle timeout: the host never freed the required space"
                            );
                            msg
                        }
                        None => {
                            tracing::warn!(%job_id, %model, gate_gib = gate,
                                reserve_gib = reserve, required_gib = required,
                                "ram settle timeout: the host witness never answered again");
                            "ram witness silent during settle: no host reading after release"
                                .to_string()
                        }
                    };
                    let _ = tx.send(ActorMsg::Event {
                        job: job_id,
                        event: Event::Settled(Err(numbers)),
                    });
                    return;
                }
                tokio::time::sleep(PROBE_INTERVAL).await;
            }
        });
        self.attach_task(job_id, handle)
    }

    /// The engine port the slot plan assigned to this job's slot.
    fn slot_engine_port(&self, job_id: JobId) -> u16 {
        self.jobs
            .get(&job_id)
            .and_then(|job| job.slot)
            .and_then(|slot| self.slots.get(slot))
            .map_or(0, |slot| slot.engine_port)
    }

    /// Read-only launch preparation for a live job: adapter lookup, catalog lookup,
    /// the slot's engine port, and the adapter's own validation of the entry.
    ///
    /// A pure function of state — it mutates nothing, kills nothing and spawns
    /// nothing — so the actor can settle every launch-time refusal
    /// while the resident model and the planned victims are still alive. `begin_spawn`
    /// calls the same helper, so the pre-eviction refusal and the spawn cannot drift.
    ///
    /// # Arguments
    ///
    /// * `job_id` - a live job that has passed admission, in `Admit` or later.
    ///
    /// # Returns
    ///
    /// The [`LaunchSpec`] to hand the runtime, with the slot's engine port embedded,
    /// and the [`ModelEntry`] it was built from — the pair, never the spec alone, so
    /// the spawn's `MeasuredAnchor` provably comes from the row the argv came from.
    ///
    /// # Errors
    ///
    /// * [`SchedulerError::Spawn`] - no adapter is registered for the job's engine, or
    ///   the model vanished from the catalog mid-job.
    /// * [`SchedulerError::Engine`] - the adapter refused the entry (`MissingField` for
    ///   a key it requires, `Rejected` for an illegal or absent value).
    pub(super) fn preflight_spec(
        &self,
        job_id: JobId,
    ) -> Result<(LaunchSpec, ModelEntry), SchedulerError> {
        let Some((engine, model)) = self
            .jobs
            .get(&job_id)
            .map(|job| (job.engine.clone(), job.model.clone()))
        else {
            self.log_invariant_missing_job(job_id, "launch preflight");
            return Err(Self::invariant_error("callers hold live job ids"));
        };
        // The adapter's platform list is a compiled-in property. A row whose
        // engine does not run on this host refuses here, before any eviction,
        // and names the platform; the scan warned about the same row earlier.
        if let Some(reason) = crate::engine::policy::engine_refusal_on_host(&engine) {
            return Err(SchedulerError::from(EngineError::Rejected {
                engine,
                model,
                reason,
            }));
        }
        let Some(adapter) = self.adapters.get(&engine).cloned() else {
            return Err(SchedulerError::Spawn(format!(
                "no adapter registered for engine `{engine}`"
            )));
        };
        let Some(entry) = self.catalog.iter().find(|m| m.name == model).cloned() else {
            return Err(SchedulerError::Spawn(format!(
                "model `{model}` vanished from the catalog mid-job"
            )));
        };
        let engine_port = self.slot_engine_port(job_id);
        let mut spec = adapter
            .spec(&entry, engine_port)
            .map_err(SchedulerError::from)?;
        self.pin_spec_to_selected_gpu(job_id, &mut spec, &entry)?;
        Ok((spec, entry))
    }

    /// Pins a launch spec to the selected card before the spawn.
    ///
    /// Process engines receive `CUDA_VISIBLE_DEVICES` in the declared launch
    /// environment. The value is the selected card UUID on Unix when inventory
    /// reported one, otherwise the NVML index; Windows receives the index. Every
    /// pinned process child also receives `CUDA_DEVICE_ORDER=PCI_BUS_ID`, so a
    /// numeric CUDA index follows the NVML PCI bus order. Existing adapter
    /// environment keys stay. A Strata or Xolotl row with a nonzero placement
    /// key that disagrees with the selected index refuses here by key name. A
    /// matching nonzero key keeps all cards visible and receives no visibility
    /// pin, but still receives the PCI bus device order.
    ///
    /// Maya's rendered config `gpu` selector is normalized to the pinned child's
    /// visible index `0` (`0` for a scalar, `[0]` for a list), and the argv
    /// `--config` placeholder is updated to the new content-addressed staged
    /// name. Absence and an already-zero selector keep their bytes unchanged.
    /// Malformed or unsupported selector shapes fail closed by naming
    /// `maya_config.gpu`.
    ///
    /// Ninfer uses its container device mapping: the rendered canonical script's
    /// `--gpus '"device=..."'` slot is rewritten to the selected physical index.
    /// A Ninfer launch without that slot, or without a rendered script, fails
    /// closed.
    ///
    /// A witness that names no card (for example the ledger-only test witness)
    /// leaves the spec unchanged.
    fn pin_spec_to_selected_gpu(
        &self,
        job_id: JobId,
        spec: &mut LaunchSpec,
        entry: &ModelEntry,
    ) -> Result<(), EngineError> {
        // A CPU-resident row runs on the host ladder and owns no card. It must
        // not require a pool target card just to launch a CPU-only engine.
        if entry.resource() == crate::model::Resource::Ram {
            return Ok(());
        }
        let selected = if self.pool_mode() {
            let Some(card_id) = self.jobs.get(&job_id).and_then(|job| job.card_id.clone()) else {
                return Err(EngineError::Rejected {
                    engine: entry.engine.clone(),
                    model: entry.name.clone(),
                    reason: "pool launch has no target card; the harness refuses to guess a \
                             device pin"
                        .to_string(),
                });
            };
            let Some(selected) = self.witness.selected_gpu_card(&card_id) else {
                return Err(EngineError::Rejected {
                    engine: entry.engine.clone(),
                    model: entry.name.clone(),
                    reason: format!(
                        "target card `{card_id}` could not be resolved by the witness; a missing \
                         card fails closed"
                    ),
                });
            };
            selected
        } else {
            let Some(selected) = self.witness.selected_gpu() else {
                return Ok(());
            };
            selected
        };
        if entry.engine == crate::ownership::NINFER_ENGINE {
            let Some(script) = spec.script.as_mut() else {
                return Err(EngineError::Rejected {
                    engine: entry.engine.clone(),
                    model: entry.name.clone(),
                    reason: "the ninfer launch carries no rendered canonical script: the harness \
                             cannot pin the container to the selected GPU"
                        .to_string(),
                });
            };
            *script = crate::engine::ninfer::pin_gpu_device_in_script(script, selected.index)
                .map_err(|reason| EngineError::Rejected {
                    engine: entry.engine.clone(),
                    model: entry.name.clone(),
                    reason,
                })?;
            return Ok(());
        }
        spec.env.insert(
            "CUDA_DEVICE_ORDER".to_string(),
            crate::gpu::CUDA_DEVICE_ORDER.to_string(),
        );
        match crate::gpu::row_placement(&entry.engine, &entry.raw, selected.index) {
            Ok(crate::gpu::RowPlacement::KeepVisible) => {}
            Ok(crate::gpu::RowPlacement::PinViaEnv) => {
                let value = crate::gpu::cuda_visible_devices_value(&selected, cfg!(unix));
                spec.env.insert("CUDA_VISIBLE_DEVICES".to_string(), value);
            }
            Err(reason) => {
                return Err(EngineError::Rejected {
                    engine: entry.engine.clone(),
                    model: entry.name.clone(),
                    reason,
                });
            }
        }
        if entry.engine == "maya" {
            self.pin_maya_rendered_profile(spec, entry)?;
        }
        Ok(())
    }

    /// Normalizes a Maya rendered profile's `gpu` selector and moves the argv
    /// placeholder to the new content address so staging verifies the rewritten
    /// bytes. A Maya launch without a rendered profile or a `--config` value
    /// fails closed by naming `maya_config.gpu`.
    fn pin_maya_rendered_profile(
        &self,
        spec: &mut LaunchSpec,
        entry: &ModelEntry,
    ) -> Result<(), EngineError> {
        let Some(profile) = spec.rendered_profile.as_ref() else {
            return Err(EngineError::Rejected {
                engine: entry.engine.clone(),
                model: entry.name.clone(),
                reason: "maya_config.gpu cannot be normalized: the Maya launch carries no \
                         rendered profile"
                    .to_string(),
            });
        };
        if profile.engine != "maya" {
            return Err(EngineError::Rejected {
                engine: entry.engine.clone(),
                model: entry.name.clone(),
                reason: format!(
                    "maya_config.gpu cannot be normalized: the rendered profile tag is `{}`",
                    profile.engine
                ),
            });
        }
        let normalized = match crate::engine::maya::normalize_pinned_gpu_selector(&profile.text) {
            Ok(Some(text)) => {
                if self.pool_mode() {
                    return Err(EngineError::Rejected {
                        engine: entry.engine.clone(),
                        model: entry.name.clone(),
                        reason: "maya_config.gpu selects a device while harness `gpu` placement \
                                 owns the card in pool mode; the harness refuses the conflict"
                            .to_string(),
                    });
                }
                text
            }
            Ok(None) => return Ok(()),
            Err(reason) => {
                return Err(EngineError::Rejected {
                    engine: entry.engine.clone(),
                    model: entry.name.clone(),
                    reason,
                });
            }
        };
        let placeholder = crate::process::staged_profile_name(&spec.log_name, &normalized);
        let Some(config_at) = spec.argv.iter().position(|arg| arg == "--config") else {
            return Err(EngineError::Rejected {
                engine: entry.engine.clone(),
                model: entry.name.clone(),
                reason: "maya_config.gpu cannot be normalized: the Maya argv has no --config \
                         slot"
                    .to_string(),
            });
        };
        let Some(config_value) = spec.argv.get_mut(config_at + 1) else {
            return Err(EngineError::Rejected {
                engine: entry.engine.clone(),
                model: entry.name.clone(),
                reason: "maya_config.gpu cannot be normalized: the Maya --config slot has no \
                         value"
                    .to_string(),
            });
        };
        *config_value = placeholder;
        if let Some(profile) = spec.rendered_profile.as_mut() {
            profile.text = normalized;
        }
        Ok(())
    }

    /// Re-poll window of the pre-spawn engine-port bind probe: an
    /// `AddrInUse` answer can be the tail of a release that confirmed only
    /// moments ago, and that clears within a few polls; every other bind
    /// refusal is final, because a reserved port range does not open inside
    /// a probe window.
    const PORT_PROBE_WINDOW: Duration = Duration::from_millis(250);
    const PORT_PROBE_POLL: Duration = Duration::from_millis(25);

    /// Bind-probe the slot's engine port on loopback before handing the spec
    /// to the runtime. A port that cannot be bound here cannot be bound by
    /// the engine either — when Windows reserves a port range for its
    /// container networking, every engine started against a covered port
    /// dies at its own bind with a bare exit code and the load fails as an
    /// opaque upstream error — so the refusal lands here, naming the port,
    /// instead of after a doomed process start.
    ///
    /// The probe binds and drops immediately: it carries no socket to the
    /// spawn, so it cannot race the engine it probes. The probe proves
    /// availability only up to its own drop: a foreign process can still
    /// claim the port between the drop and the engine's bind, so the
    /// engine's bind remains the final authority.
    async fn engine_port_bind_probe(port: u16) -> Result<(), String> {
        let addr = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, port));
        let started = Instant::now();
        loop {
            match tokio::net::TcpListener::bind(addr).await {
                Ok(listener) => {
                    drop(listener);
                    return Ok(());
                }
                Err(error)
                    if error.kind() == std::io::ErrorKind::AddrInUse
                        && started.elapsed() < Self::PORT_PROBE_WINDOW =>
                {
                    tokio::time::sleep(Self::PORT_PROBE_POLL).await;
                }
                Err(error) => {
                    return Err(format!(
                        "engine port {port} is not bindable: {error} (another listener \
                         holds it, or the port sits inside a reserved Windows excluded \
                         port range: check `netsh int ipv4 show excludedportrange \
                         protocol=tcp`)"
                    ));
                }
            }
        }
    }

    /// `Dispose -> Spawn` edge (G12): only called after release is confirmed, or when
    /// there was nothing to release. Before the runtime sees the spec, the slot's
    /// engine port is bind-probed ([`Self::engine_port_bind_probe`]) and an
    /// unusable port refuses the job with a spawn failure naming the port.
    pub(super) fn begin_spawn(&mut self, job_id: JobId) -> bool {
        if !self.step(job_id, SwapState::Spawn) {
            return false;
        }
        let engine_port = self.slot_engine_port(job_id);
        let spawn_error = |reason: String| Event::Spawned(Err(SpawnError::SpawnFailed { reason }));
        let (spec, entry) = match self.preflight_spec(job_id) {
            Ok(launch) => launch,
            Err(error) => {
                let reason = match &error {
                    SchedulerError::Spawn(reason) => reason.clone(),
                    other => other.to_string(),
                };
                self.on_event(job_id, spawn_error(reason));
                return true;
            }
        };
        // Refuse an unusable engine port before any process starts. The probe
        // never binds a protected port even for an instant: config validation
        // keeps the engine-port plan disjoint from that set, so this filter is
        // the second fence, not the only guarantee. A slot the plan never
        // assigned (port 0) has nothing to probe.
        let probe_port = (engine_port != 0 && !self.cfg.protected_ports.contains(&engine_port))
            .then_some(engine_port);
        let kind = match &spec.container {
            Some(name) => ResourceKind::Container { name: name.clone() },
            None => ResourceKind::ChildProcess,
        };
        let ticket = SpawnTicket {
            generation: self.next_gen,
            kind,
            pid: 0,
            port: engine_port,
        };
        self.next_gen += 1;
        let Some(job) = self.jobs.get_mut(&job_id) else {
            self.log_invariant_missing_job(job_id, "spawn provenance stamp");
            return false;
        };
        job.spawned = Some(ticket.clone());
        job.readiness = Some(spec.readiness.clone());
        job.container = spec.container.clone();
        // The measured anchor is taken from the same entry the launch came from,
        // in this actor turn: a later reload cannot move the spawn's basis.
        job.measured = Some(MeasuredAnchor::at_spawn(&entry));
        let tx = self.tx.clone();
        let runtime = Arc::clone(&self.runtime);
        let handle = tokio::spawn(async move {
            if let Some(port) = probe_port {
                if let Err(reason) = Self::engine_port_bind_probe(port).await {
                    tracing::warn!(
                        %job_id,
                        port,
                        "engine port refused by the pre-spawn bind probe: the spawn never ran"
                    );
                    let _ = tx.send(ActorMsg::Event {
                        job: job_id,
                        event: spawn_error(reason),
                    });
                    return;
                }
            }
            let _ = tx.send(ActorMsg::Event {
                job: job_id,
                event: Event::Spawned(runtime.spawn(&spec, ticket).await),
            });
        });
        self.attach_task(job_id, handle)
    }

    /// Readiness loop as a task; sends exactly one terminal event.
    pub(super) fn spawn_probe_task(&mut self, job_id: JobId, port: u16) -> bool {
        let Some((readiness, container, load_timeout_s)) = self.jobs.get(&job_id).map(|job| {
            (
                job.readiness.clone(),
                job.container.clone(),
                job.load_timeout_s.unwrap_or(self.cfg.load_timeout_s),
            )
        }) else {
            self.log_invariant_missing_job(job_id, "readiness task");
            return false;
        };
        let Some(readiness) = readiness else {
            tracing::error!(%job_id, "scheduler invariant violation: readiness is set when a spawn exists");
            return false;
        };
        let tx = self.tx.clone();
        let runtime = Arc::clone(&self.runtime);
        let deadline = Duration::from_secs(load_timeout_s);
        let handle = tokio::spawn(async move {
            let started = Instant::now();
            let mut discovered = None;
            let terminal = loop {
                match runtime.probe(port, &readiness).await {
                    Probe::Ready => {
                        // The upstream id is discovered, not asserted.
                        discovered = runtime.discover_model_id(port).await;
                        break Probe::Ready;
                    }
                    Probe::Failed { reason } => break Probe::Failed { reason },
                    Probe::NotYet { reason } => {
                        if started.elapsed() >= deadline {
                            break Probe::Failed {
                                reason: format!(
                                    "readiness deadline {deadline:?} exceeded; last: {reason}"
                                ),
                            };
                        }
                    }
                }
                tokio::time::sleep(PROBE_INTERVAL).await;
            };
            // Ruling 1(b): evidence-only annotation on a decided failure. A
            // container-backed spawn gets one look at `docker port`, because
            // "the container is up but published on another port" is precisely
            // what a port probe cannot see; the verdict is not touched — the
            // ready path never reaches here, and the annotation only ever
            // rides an already-Failed `reason`.
            let terminal = match terminal {
                Probe::Failed { reason } => {
                    let reason = match container.as_deref() {
                        Some(name) => match runtime.published_elsewhere(name, port).await {
                            Some(evidence) => format!("{reason}; {evidence}"),
                            None => reason,
                        },
                        None => reason,
                    };
                    Probe::Failed { reason }
                }
                ready => ready,
            };
            let _ = tx.send(ActorMsg::Event {
                job: job_id,
                event: Event::Probed(terminal, discovered),
            });
        });
        self.attach_task(job_id, handle)
    }

    /// Whether a reap error on one target should abort the whole reap.
    ///
    /// A stale ticket means the process this job meant is already gone — there is nothing
    /// left to reap for that target, and aborting here would strand the job's OTHER
    /// target, its own live engine (2026-10-27). Any other failure is real and
    /// must surface.
    pub(super) fn reap_should_continue(error: &SpawnError) -> bool {
        matches!(error, SpawnError::StaleTicket { .. })
    }

    /// Warm the incoming model's files into the OS cache while the release
    /// this job committed drains (config `prefetch_on_release`, off by
    /// default). Called at the one point where a load has committed its
    /// release target and the driver-confirmed wait is about to open — the
    /// reload that follows reads from cache instead of idling through a cold
    /// disk pass.
    ///
    /// Pure hint, by construction: the warm runs detached on the blocking
    /// pool (never on the actor or the reactor), its handle is never joined,
    /// and neither its success nor its failure sends anything back — the job
    /// cannot observe it. A panic inside the warm dies in its own blocking
    /// thread, which the discarded handle turns into nothing. The whole
    /// actor-side surface of this function is one config read, a catalog
    /// lookup, and an in-memory clone of the row keys (review B8R-01): every
    /// path stat runs on the detached task with the read, so a stalled or
    /// disconnected volume can park no actor turn. Nothing here touches
    /// slot, occupant, booking, or ledger state.
    pub(super) fn start_release_prefetch(&mut self, job_id: JobId) {
        if !self.cfg.prefetch_on_release {
            return;
        }
        let Some(entry) = self
            .jobs
            .get(&job_id)
            .and_then(|job| self.catalog.iter().find(|m| m.name == job.model))
        else {
            return; // the incoming model is not in the catalog: nothing to warm
        };
        let Some(spec) = crate::prefetch::RowWarmSpec::from_entry(entry) else {
            tracing::debug!(model = %entry.name, "prefetch: this engine opens no harness-named weight file");
            return;
        };
        if spec.named.is_empty() {
            tracing::debug!(model = %spec.model, "prefetch: the row names no weight file");
            return; // no key to stat: no work for a detached task either
        }
        let hook = crate::prefetch::warm_hook();
        tokio::task::spawn_blocking(move || {
            // Selection stats live here, on the blocking pool: the commit
            // turn above only cloned keys (review B8R-01).
            let targets = spec.targets();
            if targets.is_empty() {
                tracing::debug!(model = %spec.model, "prefetch: no warmable file for the incoming model");
                return;
            }
            let started = Instant::now();
            let outcome = match &hook {
                Some(hook) => hook(&spec.model, &targets),
                None => crate::prefetch::warm_files(&targets),
            };
            let took_ms = started.elapsed().as_millis() as u64;
            match outcome {
                Ok(bytes) => tracing::info!(
                    path = %spec.model,
                    files = targets.len(),
                    bytes,
                    took_ms,
                    "prefetch"
                ),
                Err(class) => tracing::warn!(
                    path = %spec.model,
                    files = targets.len(),
                    took_ms,
                    error = %class,
                    "prefetch failed"
                ),
            }
        });
    }

    /// Kill every process this job owns (its pending victim and its own spawn) and
    /// confirm release with evidence, inside `release_timeout_s` (G12).
    pub(super) fn spawn_kill_confirm(&mut self, job_id: JobId) -> bool {
        let Some(job) = self.jobs.get(&job_id) else {
            self.log_invariant_missing_job(job_id, "release task");
            return false;
        };
        let targets: Vec<Victim> = {
            let mut targets: Vec<Victim> = Vec::with_capacity(2);
            if let Some(victim) = job.victim.clone() {
                targets.push(victim);
            }
            if let Some(ticket) = job.spawned.clone() {
                if !targets.iter().any(|t| t.ticket == ticket) {
                    targets.push(Victim {
                        model: job.model.clone(),
                        ticket,
                        // Unused on this path: a job reaping its own spawn has its slot
                        // cleared by its own transition, not by the victim-slot check.
                        slot: job.slot.unwrap_or(0),
                        evicted: false,
                        cost: 0.0,
                        card_id: job.card_id.clone(),
                    });
                }
            }
            targets
        };
        if targets.is_empty() {
            tracing::warn!(
                %job_id,
                "nothing to reap: release phase with neither a victim nor a spawn"
            );
            return true;
        }
        // Accept-to-confirmed clock for the wait-estimate ring: stamped at the
        // accept of this reap (the moment the release was committed), elapsed
        // inside the task at the driver confirmation, so the actor itself never
        // touches wall clock for the sample (the median it quotes is measured,
        // not reconstructed).
        let accepted = Instant::now();
        let tx = self.tx.clone();
        let runtime = Arc::clone(&self.runtime);
        let timeout = Duration::from_secs(self.cfg.release_timeout_s);
        let handle = tokio::spawn(async move {
            let holder = targets
                .iter()
                .map(|t| t.model.clone())
                .collect::<Vec<_>>()
                .join("+");
            let outcome = match tokio::time::timeout(timeout, async {
                for target in &targets {
                    if let Err(error) = runtime.kill(&target.ticket).await {
                        if !Self::reap_should_continue(&error) {
                            return Err(error);
                        }
                        tracing::warn!(
                            port = target.ticket.port,
                            generation = target.ticket.generation,
                            model = %target.model,
                            "stale reap target: its process is already gone, reaping the rest"
                        );
                    }
                }
                for target in &targets {
                    loop {
                        match runtime.release_confirmed(&target.ticket).await {
                            Ok(true) => break,
                            Ok(false) => tokio::time::sleep(RELEASE_POLL).await,
                            Err(error) if Self::reap_should_continue(&error) => {
                                tracing::warn!(
                                    port = target.ticket.port,
                                    "stale reap target: nothing left to confirm"
                                );
                                break;
                            }
                            Err(error) => return Err(error),
                        }
                    }
                }
                Ok(())
            })
            .await
            {
                Ok(inner) => inner,
                Err(_) => Err(SpawnError::KillFailed {
                    holder,
                    reason: "release not confirmed within release_timeout_s".to_string(),
                }),
            };
            let _ = tx.send(ActorMsg::Event {
                job: job_id,
                event: Event::Released(match outcome {
                    Ok(()) => Ok(accepted.elapsed()),
                    Err(error) => Err(error),
                }),
            });
        });
        self.attach_task(job_id, handle)
    }

    /// Whether the late-release watch has spent its bound: exactly one
    /// `release_timeout_s` window measured from the watch start — the same budget the
    /// job's own reap already had. Pure so the bound is pinned by a unit test without
    /// wall-clock waits; the production window is never shortened for a test.
    pub(super) fn late_release_expired(elapsed: Duration, window: Duration) -> bool {
        elapsed >= window
    }

    /// Whether the late-release watch may name this ticket.
    ///
    /// The watch exists for the **uninstalled spawn**: an engine the scheduler no longer
    /// owns and can never reap again. Where the ticket *is* the slot's installed occupant
    /// — a cancel that reached `Serving` and whose own reap could not prove the death —
    /// G12 deliberately keeps that occupant installed, `/har/status` shows the model
    /// serving, and a later restart or swap re-owns the ticket; a watch there would warn
    /// about a runtime entry the operator is being told is serving, so it stays out and
    /// the installed occupant remains the record. An occupant carrying a DIFFERENT ticket
    /// (a restart's predecessor, a cross-category victim still in its own slot) does not
    /// blind the watch: that other engine is what the slot reports, not this orphan.
    ///
    /// Identity is `(port, generation)` — what the runtime table keys on, and exactly what
    /// [`ActorState::install`] copies out of `job.spawned`.
    pub(super) fn late_watch_names_an_orphan(
        installed: Option<&SpawnTicket>,
        ticket: &SpawnTicket,
    ) -> bool {
        !installed.is_some_and(|occupant| {
            occupant.port == ticket.port && occupant.generation == ticket.generation
        })
    }

    /// One bounded, ticket-scoped watch on
    /// a release the job terminalized without proving.
    ///
    /// A job that started an engine but never installed it and then lost its reap to the
    /// release deadline leaves the truth "the holder is still alive" (DOCTRINE 5)
    /// recorded nowhere the scheduler owns: the slot reads empty, the row is terminal,
    /// `apply_event` refuses late events for a terminal job, and no kill path can name
    /// the ticket again. The card's physical reading still protects admission, so the
    /// residue is one unaccounted harness-owned resident plus one misleading readiness
    /// failure on that port's next load. This watch is the notice, not the fix: it
    /// observes only. It never re-kills, never touches a successor, and never changes
    /// slot, occupant, job, or ledger state — every exit is a single `warn`.
    ///
    /// Exactly one watch per ticket follows from the funnel: `finish` terminalizes a job
    /// once and `apply_event` drops every later event, and a ticket belongs to one job.
    ///
    /// # Arguments
    ///
    /// * `job_id` — the job that is terminalizing on an unconfirmed release. Nothing is
    ///   watched when the job never spawned (it owes no release) and when its ticket is
    ///   the slot's installed occupant (see [`ActorState::late_watch_names_an_orphan`]).
    ///
    /// The task is deliberately NOT parked on `job.tasks`: `finish` aborts those on the
    /// very step that terminalizes the job, which is the instant this watch starts (the
    /// same reason as the failed-launch snapshot). Its bound is one `release_timeout_s` window
    /// polled at `RELEASE_POLL`, and a hard outer timeout of
    /// the same window plus one poll wraps the loop, so even a `release_confirmed`
    /// that never returns
    /// cannot hold the task past its bound: no unbounded task exists.
    pub(super) fn spawn_late_release_watch(&self, job_id: JobId) {
        let Some((ticket, model, installed)) = self.jobs.get(&job_id).and_then(|job| {
            let ticket = job.spawned.clone()?;
            let installed = job
                .slot
                .and_then(|slot| self.slots.get(slot))
                .and_then(|slot| slot.occupant.as_ref())
                .map(|occupant| occupant.ticket.clone());
            Some((ticket, job.model.clone(), installed))
        }) else {
            return;
        };
        if !Self::late_watch_names_an_orphan(installed.as_ref(), &ticket) {
            // This ticket is what the slot still reports as installed. The
            // occupant is the operator-visible record, the runtime entry must not be
            // talked about as gone while the page says serving, and the next restart or
            // swap owns this ticket again — so no watch, and no new warning either.
            return;
        }
        let runtime = Arc::clone(&self.runtime);
        let window = Duration::from_secs(self.cfg.release_timeout_s);
        tokio::spawn(async move {
            let started = tokio::time::Instant::now();
            // The inner loop is the ordinary path: it returns `Err(())` only when the
            // window is spent with nobody warned yet, and `Ok(())` when it already named
            // its own outcome. The outer timeout is the hard backstop for a
            // `release_confirmed` that never returns — the bound cannot be outlived from
            // inside the runtime call either. Both bound exits share one warning below,
            // so exactly one warn is ever emitted for the spent window.
            let spent = tokio::time::timeout(window + RELEASE_POLL, async {
                loop {
                    match runtime.release_confirmed(&ticket).await {
                        Ok(true) => {
                            // A state claim, never a causation claim. `Ok(true)`
                            // is also what the runtime answers for a port it never owned
                            // and for an entry already replaced, so this watch cannot
                            // credit itself with clearing anything.
                            tracing::warn!(
                                port = ticket.port,
                                generation = ticket.generation,
                                model = %model,
                                "late release evidence reads confirmed: no runtime entry for \
                                 this generation remains and no claim of ours stands on it"
                            );
                            return Ok(());
                        }
                        Ok(false) => {
                            if Self::late_release_expired(started.elapsed(), window) {
                                return Err(());
                            }
                            tokio::time::sleep(RELEASE_POLL).await;
                        }
                        Err(error) if Self::reap_should_continue(&error) => {
                            tracing::warn!(
                                port = ticket.port,
                                generation = ticket.generation,
                                model = %model,
                                error = %error,
                                "late release watch stopped: this ticket was superseded, and \
                                 the engine now on that port is not this watch's to touch"
                            );
                            return Ok(());
                        }
                        Err(error) => {
                            tracing::warn!(
                                port = ticket.port,
                                generation = ticket.generation,
                                model = %model,
                                error = %error,
                                "late release watch stopped: release evidence could not be read"
                            );
                            return Ok(());
                        }
                    }
                }
            })
            .await;
            if matches!(spent, Err(_) | Ok(Err(()))) {
                tracing::warn!(
                    port = ticket.port,
                    generation = ticket.generation,
                    model = %model,
                    "release still unconfirmed after one more release_timeout_s: the harness \
                     owns a resident nobody can reap; the next load on this port or the boot \
                     reclaim must reap it"
                );
            }
        });
    }
}
