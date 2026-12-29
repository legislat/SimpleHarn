//! The NVML witness.
//!
//! NVML in-process is the primary source (no process spawn per sample, per-process
//! attribution where the driver offers it). When the NVML library or a sample fails,
//! the witness falls back to spawning `nvidia-smi` — logged once, and labelled as a
//! fallback by `source()`: the label follows the leg that served the **current**
//! figure, so a later NVML sample clears the fallback attribution again.
//! When neither answers, `sample()` errors and the
//! caller **refuses** rather than deciding on a stale guess or a bookkeeping fallback;
//! only `LedgerOnlyWitness` budgets from the ledger instead.

use crate::budget::{attribution_from_processes, parse_smi_sample, MemorySample, VramWitness};
use async_trait::async_trait;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long a sample stays fresh: status polls every 2 s must not spawn a process
/// storm in the smi fallback.
const SAMPLE_TTL: Duration = Duration::from_secs(2);
/// How long a *failed* sample is remembered. Without this the failure path had no
/// cache at all, so a wedged driver was re-spawned by every 250 ms settle poll and
/// every status refresh — while admission was busy refusing on each of those
/// failures (review, 2026-10-26).
const FAILURE_TTL: Duration = Duration::from_secs(1);
/// Timeout for one `nvidia-smi` invocation.
const SMI_TIMEOUT: Duration = Duration::from_secs(5);

/// How this witness names the card it samples.
enum SelectionMode {
    /// Sample the configured NVML index without inventory metadata.
    Manual { device_index: u32 },
    /// Select one card from inventory, with the legacy index as the fallback.
    Auto {
        configured_total_gb: f64,
        tolerance_gb: f64,
        fallback_device_index: u32,
    },
    /// Resolve one configured stable card ID from inventory and sample that card.
    Named { card_id: String },
}

/// A scripted or injected inventory probe for tests and alternative hosts.
type InventoryProbe = Arc<dyn Fn() -> Result<Vec<crate::gpu::GpuCard>, String> + Send + Sync>;

/// NVML-first witness with `nvidia-smi` fallback, a TTL cache for successes *and*
/// failures, and a refill lock so concurrent callers share one sampling round.
///
/// NVML init is **lazy**: the native `Nvml::init()` runs on the first sample, never
/// in [`NvmlWitness::new`]. That keeps boot AND the first status poll off the hook
/// in the normal case (init was on the main thread before the
/// first bind, the same pre-bind stall the A6 banner precedent in `main.rs` moved
/// off the critical path): `main` pays the init on the
/// blocking pool via [`NvmlWitness::prime`] at boot, so normally no first poll
/// pays it). The laziness is the honest worst case: a status poll arriving before
/// priming completes still pays the init on that worker thread — the stall is
/// MOVED off the async paths, not eliminated. The first unprimed sample pays the
/// init; concurrent callers share it on the `OnceLock`, and a failed init is
/// remembered, not retried — the `nvidia-smi` fallback arms exactly as when init
/// failed eagerly.
pub struct NvmlWitness {
    /// Manual index, or automatic selection with its configured total and
    /// tolerance. Automatic selection resolves once and caches the result.
    mode: SelectionMode,
    /// The resolved card, cached after the first selection question. Both legs
    /// read this card — the NVML leg by index, the `nvidia-smi` leg with
    /// `-i <index>`. An index no card answers makes every sample error; the
    /// witness never borrows another card's reading (DOCTRINE item 4).
    selection: OnceLock<crate::gpu::SelectedGpu>,
    /// Optional inventory injection for tests and hosts without NVML. Production
    /// uses the witness's own lazy NVML handle.
    inventory: Option<InventoryProbe>,
    nvml: OnceLock<Option<nvml_wrapper::Nvml>>,
    cache: Mutex<Option<(Instant, MemorySample)>>,
    failure: Mutex<Option<(Instant, String)>>,
    /// Held across a refill: the TTL check and the store straddle an `await`, so
    /// without this N concurrent misses each spawned their own `nvidia-smi` pair.
    refill: tokio::sync::Mutex<()>,
    /// Attribution of the figure currently served: true iff `nvidia-smi` produced
    /// it. Set by an smi sample and **cleared** by an NVML sample, so
    /// the label tracks the producing leg instead of latching on a first failure.
    fell_back: Mutex<bool>,
    /// Whether the fallback warning was already logged (the module doc's "logged
    /// once"). Kept apart from `fell_back` so clearing the attribution does not
    /// re-arm the warning.
    fallback_warned: AtomicBool,
}

impl NvmlWitness {
    /// Creates the manual-mode witness for the configured `device_index` without
    /// touching the driver: allocation-cheap and bind-safe. NVML init failure is
    /// not an error — the fallback arms, on the first [`VramWitness::sample`],
    /// never on the boot thread. The index is deliberately not checked here:
    /// device existence is driver state, and `new()` must stay boot-cheap; an
    /// index no card answers makes every sample error (fail closed) exactly like
    /// a dead driver, so a mistyped value refuses admission instead of wedging
    /// boot. There is no `Default` impl: a defaulted witness would silently sample
    /// GPU 0 on a machine whose config names another card.
    pub fn new(device_index: u32) -> Self {
        Self::with_mode(SelectionMode::Manual { device_index }, None)
    }

    /// Creates the automatic-mode witness with the configured total, tolerance,
    /// and legacy fallback index.
    ///
    /// The constructor never touches the driver. The first selection question or
    /// sample resolves the NVML inventory once and caches the selected card. When
    /// inventory cannot answer, the witness logs the fallback and uses
    /// `fallback_device_index`.
    pub fn new_auto(
        configured_total_gb: f64,
        tolerance_gb: f64,
        fallback_device_index: u32,
    ) -> Self {
        Self::with_mode(
            SelectionMode::Auto {
                configured_total_gb,
                tolerance_gb,
                fallback_device_index,
            },
            None,
        )
    }

    /// Creates an automatic-mode witness with an injected inventory probe.
    ///
    /// This seam lets tests exercise selection and fallback without a driver.
    /// Production uses [`Self::new_auto`], which reads NVML lazily.
    pub fn new_auto_with_inventory(
        configured_total_gb: f64,
        tolerance_gb: f64,
        fallback_device_index: u32,
        inventory: impl Fn() -> Result<Vec<crate::gpu::GpuCard>, String> + Send + Sync + 'static,
    ) -> Self {
        Self::with_mode(
            SelectionMode::Auto {
                configured_total_gb,
                tolerance_gb,
                fallback_device_index,
            },
            Some(Arc::new(inventory)),
        )
    }

    /// Creates a witness for one configured pool card ID.
    ///
    /// The ID is a GPU UUID or PCI bus ID. Inventory resolution is lazy and
    /// logged once. A missing card fails closed: every sample errors and engine
    /// pinning refuses the target.
    pub fn new_named(card_id: impl Into<String>) -> Self {
        Self::with_mode(
            SelectionMode::Named {
                card_id: card_id.into(),
            },
            None,
        )
    }

    fn with_mode(mode: SelectionMode, inventory: Option<InventoryProbe>) -> Self {
        NvmlWitness {
            mode,
            selection: OnceLock::new(),
            inventory,
            nvml: OnceLock::new(),
            cache: Mutex::new(None),
            failure: Mutex::new(None),
            refill: tokio::sync::Mutex::new(()),
            fell_back: Mutex::new(false),
            fallback_warned: AtomicBool::new(false),
        }
    }

    /// Resolves the selected card once and caches it.
    ///
    /// Manual mode names the configured index without a driver call. Automatic
    /// mode reads inventory from the injected probe or the witness's lazy NVML
    /// handle. Inventory failure or an empty inventory logs one fallback warning
    /// and returns the legacy index.
    fn resolve_selection(&self) -> crate::gpu::SelectedGpu {
        self.selection
            .get_or_init(|| match &self.mode {
                SelectionMode::Manual { device_index } => {
                    crate::gpu::SelectedGpu::from_index(*device_index)
                }
                SelectionMode::Auto {
                    configured_total_gb,
                    tolerance_gb,
                    fallback_device_index,
                } => {
                    let inventory = match &self.inventory {
                        Some(probe) => probe(),
                        None => match self.nvml() {
                            Some(nvml) => crate::gpu::probe_nvml(nvml),
                            None => Err("NVML unavailable".to_string()),
                        },
                    };
                    match inventory {
                        Ok(cards) if !cards.is_empty() => {
                            let selected = crate::gpu::select_gpu(
                                &cards,
                                *configured_total_gb,
                                *tolerance_gb,
                                *fallback_device_index,
                            );
                            tracing::info!(
                                index = selected.index,
                                uuid = ?selected.uuid,
                                pci_bus_id = ?selected.pci_bus_id,
                                name = ?selected.name,
                                total_gib = ?selected.total_gib,
                                "single_auto selected a GPU card"
                            );
                            selected
                        }
                        Ok(_) => {
                            tracing::warn!(
                                fallback_index = *fallback_device_index,
                                "GPU inventory reported no cards; single_auto falls back to the \
                                 legacy device_index"
                            );
                            crate::gpu::SelectedGpu::fallback(*fallback_device_index)
                        }
                        Err(reason) => {
                            tracing::warn!(
                                fallback_index = *fallback_device_index,
                                reason = %reason,
                                "GPU inventory unavailable; single_auto falls back to the legacy \
                                 device_index"
                            );
                            crate::gpu::SelectedGpu::fallback(*fallback_device_index)
                        }
                    }
                }
                SelectionMode::Named { card_id } => {
                    let inventory = match &self.inventory {
                        Some(probe) => probe(),
                        None => match self.nvml() {
                            Some(nvml) => crate::gpu::probe_nvml(nvml),
                            None => Err("NVML unavailable".to_string()),
                        },
                    };
                    match inventory {
                        Ok(cards) => {
                            let wanted = card_id.trim();
                            if let Some(card) = cards.iter().find(|card| {
                                crate::config::card_ids_equal(&card.uuid, wanted)
                                    || crate::config::card_ids_equal(&card.pci_bus_id, wanted)
                            }) {
                                let selected = crate::gpu::SelectedGpu::from_card(card.clone());
                                tracing::info!(
                                    card_id = %card_id,
                                    index = selected.index,
                                    uuid = ?selected.uuid,
                                    pci_bus_id = ?selected.pci_bus_id,
                                    name = ?selected.name,
                                    total_gib = ?selected.total_gib,
                                    "pool card resolved from inventory"
                                );
                                selected
                            } else {
                                tracing::warn!(
                                    card_id = %card_id,
                                    "configured card id was not found in the GPU inventory; \
                                     the witness fails closed for this card"
                                );
                                crate::gpu::SelectedGpu::fallback(u32::MAX)
                            }
                        }
                        Err(reason) => {
                            tracing::warn!(
                                card_id = %card_id,
                                reason = %reason,
                                "GPU inventory unavailable; the configured pool card fails closed"
                            );
                            crate::gpu::SelectedGpu::fallback(u32::MAX)
                        }
                    }
                }
            })
            .clone()
    }

    /// The lazy `Nvml::init()`, paid once on first use. The match and the
    /// warn-on-error below are the former body of `new()` verbatim: whichever way
    /// init went, behaviour after the first sample is exactly what it was when init
    /// happened at construction.
    fn nvml(&self) -> Option<&nvml_wrapper::Nvml> {
        self.nvml
            .get_or_init(|| match nvml_wrapper::Nvml::init() {
                Ok(nvml) => Some(nvml),
                Err(error) => {
                    tracing::warn!(error = %error,
                        "NVML unavailable; the witness falls back to nvidia-smi (item 5)");
                    None
                }
            })
            .as_ref()
    }

    /// Runs the lazy `Nvml::init()` to completion, paying it off the async paths;
    /// safe to call from `spawn_blocking`. Concurrent
    /// `NvmlWitness::nvml` callers block until it lands — documented `OnceLock`
    /// behaviour. `main` spawns this at boot so the first `/har/status` normally
    /// finds the init already done; if a poll wins the race, laziness still applies
    /// unchanged.
    pub fn prime(&self) {
        let _ = self.nvml();
    }

    /// Whether the lazy NVML init has already run. Test-only observability for the
    /// laziness pin: false after [`NvmlWitness::new`], true after [`NvmlWitness::prime`]
    /// or after the first sample that reached the driver path.
    #[cfg(test)]
    fn nvml_initialized_for_test(&self) -> bool {
        self.nvml.get().is_some()
    }

    fn sample_nvml(&self) -> Result<MemorySample, String> {
        let selected = self.resolve_selection();
        let nvml = self.nvml().ok_or("nvml not initialized")?;
        let device_count = match nvml.device_count() {
            Ok(count) => count,
            Err(error) => return Err(format!("device_count: {error}")),
        };
        check_device_selection(selected.index, device_count)?;
        let device = nvml
            .device_by_index(selected.index)
            .map_err(|e| format!("device_by_index: {e}"))?;
        let info = device
            .memory_info()
            .map_err(|e| format!("memory_info: {e}"))?;
        let gib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0 * 1024.0);
        // Per-process figures: display (`attributed_gb`) and the measured footprint.
        // The budget reads totals, so these never subtract a second time.
        let mut processes = Vec::new();
        match device.running_compute_processes() {
            Ok(list) => {
                for process in list {
                    // `UsedGpuMemory` is WDDM-unavailable on some setups; only
                    // concrete byte counts attribute reliably.
                    let used = match process.used_gpu_memory {
                        nvml_wrapper::enums::device::UsedGpuMemory::Unavailable => 0,
                        nvml_wrapper::enums::device::UsedGpuMemory::Used(bytes) => bytes,
                    };
                    processes.push((process.pid, gib(used)));
                }
            }
            Err(error) => {
                // Not fatal: totals still gate. Only the per-process display is
                // lost, and that is reported as absence (`attributed_gb: null`).
                tracing::warn!(error = %error, "per-process VRAM figures unavailable");
            }
        }
        let attribution = attribution_from_processes(&processes);
        Ok(MemorySample {
            total_gib: gib(info.total),
            used_gib: gib(info.used),
            processes,
            attribution,
        })
    }

    async fn sample_smi(&self) -> Result<MemorySample, String> {
        let index = self.resolve_selection().index;
        let gpu = smi(&smi_gpu_query_args(index)).await?;
        let apps = smi(&smi_apps_query_args(index)).await.unwrap_or_default();
        if !self.fallback_warned.swap(true, Ordering::Relaxed) {
            tracing::warn!("witness serving from nvidia-smi fallback (NVML absent)");
        }
        parse_smi_sample(&gpu, &apps)
    }

    /// Cached success within its TTL, if any.
    fn fresh_sample(&self) -> Option<MemorySample> {
        let (at, sample) = self.cache.lock().expect("witness cache lock").clone()?;
        (at.elapsed() < SAMPLE_TTL).then_some(sample)
    }

    /// Cached failure within its TTL, if any — the reason a wedged driver is sampled
    /// once per second, not once per poll.
    fn fresh_failure(&self) -> Option<String> {
        let (at, reason) = self.failure.lock().expect("witness failure lock").clone()?;
        (at.elapsed() < FAILURE_TTL).then_some(reason)
    }

    /// Synchronous single sample for the first-start probe: cache check plus the
    /// NVML leg only — it never spawns `nvidia-smi`, so a wedged driver can block
    /// only the one blocking-pool thread the caller parked it on, and that caller
    /// caps its own wait (main's first-run budget). The async [`VramWitness::sample`]
    /// keeps the fallback; the probe degrades to documented defaults on `Err`.
    pub fn sample_boot(&self) -> Result<MemorySample, String> {
        if let Some(sample) = self.fresh_sample() {
            return Ok(sample);
        }
        let sample = self.sample_nvml()?;
        *self.cache.lock().expect("witness cache lock") = Some((Instant::now(), sample.clone()));
        Ok(sample)
    }
}

#[async_trait]
impl VramWitness for NvmlWitness {
    fn source(&self) -> String {
        // Naming the source is the point: a fallback reading must never be
        // displayed as an in-process NVML one. The label follows
        // the leg that served the current figure — `sample()` re-derives the
        // latch on every successful sample.
        source_label(
            self.nvml.get().is_none_or(Option::is_none),
            *self.fell_back.lock().expect("witness lock"),
        )
        .to_string()
    }

    fn selected_gpu(&self) -> Option<crate::gpu::SelectedGpu> {
        Some(self.resolve_selection())
    }

    async fn sample(&self) -> Result<MemorySample, String> {
        if let Some(sample) = self.fresh_sample() {
            return Ok(sample);
        }
        if let Some(reason) = self.fresh_failure() {
            return Err(reason);
        }
        // One caller refills; the others block here and then read its result instead
        // of each spawning their own `nvidia-smi` pair.
        let _refill = self.refill.lock().await;
        if let Some(sample) = self.fresh_sample() {
            return Ok(sample);
        }
        if let Some(reason) = self.fresh_failure() {
            return Err(reason);
        }
        let (result, served_by) = match self.sample_nvml() {
            Ok(sample) => (Ok(sample), ServingSource::Nvml),
            Err(reason) => {
                tracing::debug!(reason = %reason, "nvml sample failed; trying nvidia-smi");
                (self.sample_smi().await, ServingSource::Smi)
            }
        };
        match result {
            Ok(sample) => {
                *self.cache.lock().expect("witness cache lock") =
                    Some((Instant::now(), sample.clone()));
                *self.failure.lock().expect("witness failure lock") = None;
                // Attribute the figure now served to its producing leg.
                // An NVML success clears a stale fallback latch, so the label
                // never claims "nvidia-smi (fallback)" for an NVML figure. The
                // fail-closed error arm below is untouched: no figure, no label.
                let mut latch = self.fell_back.lock().expect("witness lock");
                *latch = next_fell_back(*latch, served_by);
                Ok(sample)
            }
            Err(reason) => {
                *self.failure.lock().expect("witness failure lock") =
                    Some((Instant::now(), reason.clone()));
                Err(reason)
            }
        }
    }
}

/// Pool-mode witness: one named NVML witness per configured card.
///
/// `sample()` refuses because aggregate free VRAM is never an admission budget.
/// `sample_card(id)` reads the named card through NVML or the `nvidia-smi`
/// fallback at that card's resolved physical index. A configured ID that the
/// inventory does not resolve fails closed.
pub struct NvmlPoolWitness {
    cards: BTreeMap<String, Arc<NvmlWitness>>,
    /// Per-configured-ID resolution results, cached once. Missing cards and
    /// duplicate physical-card aliases fail closed for their own entries only.
    resolved: OnceLock<BTreeMap<String, Result<crate::gpu::SelectedGpu, String>>>,
}

impl NvmlPoolWitness {
    /// Builds the production pool witness from the config's enabled card IDs.
    ///
    /// Disabled cards stay out of the witness map, so a disabled alias cannot
    /// resolve as a duplicate of an enabled physical card. Production calls this
    /// constructor; tests use it to pin the enabled-only wiring.
    #[must_use]
    pub fn from_config(config: &crate::config::AppConfig) -> Self {
        Self::new(config.pool_enabled_card_ids())
    }

    /// Builds one named witness per configured card ID. No driver call happens
    /// here; each card resolves lazily on first use.
    pub fn new(card_ids: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let cards = card_ids
            .into_iter()
            .map(|card_id| {
                let card_id = card_id.into();
                (card_id.clone(), Arc::new(NvmlWitness::new_named(card_id)))
            })
            .collect();
        Self {
            cards,
            resolved: OnceLock::new(),
        }
    }

    /// Builds a pool witness with an injected inventory probe.
    ///
    /// This seam lets tests exercise duplicate-ID and missing-card resolution
    /// without a driver. Production uses [`Self::new`] and resolves NVML lazily.
    pub fn new_with_inventory(
        card_ids: impl IntoIterator<Item = impl Into<String>>,
        inventory: impl Fn() -> Result<Vec<crate::gpu::GpuCard>, String> + Send + Sync + 'static,
    ) -> Self {
        let probe: InventoryProbe = Arc::new(inventory);
        let cards = card_ids
            .into_iter()
            .map(|card_id| {
                let card_id = card_id.into();
                (
                    card_id.clone(),
                    Arc::new(NvmlWitness::with_mode(
                        SelectionMode::Named { card_id },
                        Some(Arc::clone(&probe)),
                    )),
                )
            })
            .collect();
        Self {
            cards,
            resolved: OnceLock::new(),
        }
    }

    /// Resolves every configured card ID to one physical card once.
    ///
    /// Each configured ID carries its own result. A missing or unresolved card
    /// fails closed for that entry only, so healthy cards stay usable. Two
    /// configured IDs that resolve to the same NVML index or UUID refuse those
    /// alias entries and name both configured IDs; healthy unrelated cards keep
    /// their resolved entries.
    #[must_use]
    pub fn resolve_card_map(&self) -> BTreeMap<String, Result<crate::gpu::SelectedGpu, String>> {
        self.resolved_cards().clone()
    }

    fn resolved_cards(&self) -> &BTreeMap<String, Result<crate::gpu::SelectedGpu, String>> {
        self.resolved
            .get_or_init(|| self.resolve_card_map_uncached())
    }

    fn resolve_card_map_uncached(
        &self,
    ) -> BTreeMap<String, Result<crate::gpu::SelectedGpu, String>> {
        let mut resolved: BTreeMap<String, Result<crate::gpu::SelectedGpu, String>> =
            BTreeMap::new();
        let mut ok_cards: Vec<(String, crate::gpu::SelectedGpu)> = Vec::new();
        for (card_id, witness) in &self.cards {
            match witness.selected_gpu() {
                Some(selected) if !selected.fallback => {
                    resolved.insert(card_id.clone(), Ok(selected.clone()));
                    ok_cards.push((card_id.clone(), selected));
                }
                Some(_) => {
                    resolved.insert(
                        card_id.clone(),
                        Err(format!(
                            "configured card `{card_id}` is not present in the GPU inventory; \
                             this card fails closed"
                        )),
                    );
                }
                None => {
                    resolved.insert(
                        card_id.clone(),
                        Err(format!(
                            "configured card `{card_id}` did not resolve; this card fails closed"
                        )),
                    );
                }
            }
        }
        let mut by_index: BTreeMap<u32, Vec<String>> = BTreeMap::new();
        let mut by_uuid: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (card_id, selected) in &ok_cards {
            by_index
                .entry(selected.index)
                .or_default()
                .push(card_id.clone());
            if let Some(uuid) = selected
                .uuid
                .as_deref()
                .map(str::trim)
                .filter(|uuid| !uuid.is_empty())
            {
                by_uuid
                    .entry(uuid.to_string())
                    .or_default()
                    .push(card_id.clone());
            }
        }
        let names = |ids: &[String]| match ids {
            [a, b] => format!("`{a}` and `{b}`"),
            _ => ids
                .iter()
                .map(|id| format!("`{id}`"))
                .collect::<Vec<_>>()
                .join(", "),
        };
        for (index, ids) in &by_index {
            if ids.len() > 1 {
                let message = format!(
                    "configured card IDs {} resolve to the same physical GPU card \
                     (NVML index {index}); the pool refuses duplicate card bindings",
                    names(ids)
                );
                for card_id in ids {
                    resolved.insert(card_id.clone(), Err(message.clone()));
                }
            }
        }
        for (uuid, ids) in &by_uuid {
            if ids.len() > 1 && ids.iter().all(|id| matches!(resolved.get(id), Some(Ok(_)))) {
                let message = format!(
                    "configured card IDs {} resolve to the same GPU UUID `{uuid}`; \
                     the pool refuses duplicate card bindings",
                    names(ids)
                );
                for card_id in ids {
                    resolved.insert(card_id.clone(), Err(message.clone()));
                }
            }
        }
        resolved
    }

    /// Resolves every configured card and pays the lazy NVML init off the boot
    /// path. Missing cards stay fail-closed on later samples.
    pub fn prime(&self) {
        for witness in self.cards.values() {
            witness.prime();
        }
        for (card_id, result) in self.resolved_cards() {
            if let Err(error) = result {
                tracing::warn!(
                    card_id = %card_id,
                    error = %error,
                    "configured pool card resolution refused"
                );
            }
        }
    }

    /// Configured card IDs in stable order.
    #[must_use]
    pub fn card_ids(&self) -> Vec<String> {
        self.cards.keys().cloned().collect()
    }

    /// Finds the configured ID and witness by exact ID or normalized PCI fields.
    fn configured_card(&self, card_id: &str) -> Option<(&String, &Arc<NvmlWitness>)> {
        self.cards
            .iter()
            .find(|(key, _)| crate::config::card_ids_equal(key, card_id))
    }

    /// Synchronous boot probe for the first configured card. It runs the
    /// NVML-only leg and never spawns `nvidia-smi`.
    pub fn sample_boot(&self) -> Result<MemorySample, String> {
        let resolved = self.resolved_cards();
        let mut first_error = None;
        for (card_id, witness) in &self.cards {
            match resolved.get(card_id) {
                Some(Ok(_)) => return witness.sample_boot(),
                Some(Err(error)) if first_error.is_none() => {
                    first_error = Some(error.clone());
                }
                Some(Err(_)) => {}
                None => {}
            }
        }
        Err(first_error.unwrap_or_else(|| "pool witness has no configured cards".to_string()))
    }
}

#[async_trait]
impl VramWitness for NvmlPoolWitness {
    fn source(&self) -> String {
        if self
            .cards
            .values()
            .any(|witness| witness.source() != "NVML")
        {
            "nvidia-smi (fallback)".to_string()
        } else {
            "NVML".to_string()
        }
    }

    fn selected_gpu(&self) -> Option<crate::gpu::SelectedGpu> {
        None
    }

    async fn sample(&self) -> Result<MemorySample, String> {
        Err(
            "pool witness samples named cards only; aggregate free VRAM is not admission truth"
                .to_string(),
        )
    }

    async fn sample_card(&self, card_id: &str) -> Result<MemorySample, String> {
        let Some((configured_id, witness)) = self.configured_card(card_id) else {
            return Err(format!(
                "configured card `{card_id}` has no witness; the pool refuses unknown cards"
            ));
        };
        match self.resolved_cards().get(configured_id) {
            Some(Ok(_)) => witness.sample().await,
            Some(Err(error)) => Err(error.clone()),
            None => Err(format!(
                "configured card `{card_id}` has no resolution result; the pool fails closed"
            )),
        }
    }

    fn selected_gpu_card(&self, card_id: &str) -> Option<crate::gpu::SelectedGpu> {
        let (configured_id, _) = self.configured_card(card_id)?;
        match self.resolved_cards().get(configured_id) {
            Some(Ok(selected)) => Some(selected.clone()),
            _ => None,
        }
    }

    fn card_source(&self, card_id: &str) -> String {
        let Some((configured_id, witness)) = self.configured_card(card_id) else {
            return "unavailable".to_string();
        };
        if !matches!(self.resolved_cards().get(configured_id), Some(Ok(_))) {
            return "unavailable".to_string();
        }
        witness.source()
    }

    fn card_resolution_error(&self, card_id: &str) -> Option<String> {
        let (configured_id, _) = self.configured_card(card_id)?;
        match self.resolved_cards().get(configured_id) {
            Some(Err(error)) => Some(error.clone()),
            _ => None,
        }
    }
}

/// Which leg produced a served figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServingSource {
    Nvml,
    Smi,
}

/// Fallback-label state machine for one served figure, pure: the
/// latch reflects the leg that produced the **current** figure, not the worst
/// leg ever seen. The old code OR'd into the latch and never cleared it
/// (`fell_back || smi`), so one transient per-call NVML failure mislabelled
/// every later NVML figure as a fallback for the life of the process.
/// `fell_back` is the previous state — deliberately unused: an NVML sample
/// clears whatever the latch held.
fn next_fell_back(fell_back: bool, served_by: ServingSource) -> bool {
    let _ = fell_back;
    matches!(served_by, ServingSource::Smi)
}

/// The `source()` label for the figure currently served: a fallback
/// whenever NVML never answered or the last figure came from `nvidia-smi`.
fn source_label(nvml_unavailable: bool, fell_back: bool) -> &'static str {
    if nvml_unavailable || fell_back {
        "nvidia-smi (fallback)"
    } else {
        "NVML"
    }
}

/// The NVML leg's bounds rule: the configured index must name a device the
/// driver actually reports. An out-of-range index fails closed — the sample
/// errors and admission refuses — instead of borrowing another card's reading
/// (DOCTRINE item 4). Pure so a test pins the rule without a driver.
fn check_device_selection(index: u32, device_count: u32) -> Result<(), String> {
    if device_count == 0 {
        return Err("nvml reports no devices".to_string());
    }
    if index >= device_count {
        return Err(format!(
            "device_index {index} is out of range: nvml reports {device_count} device(s); \
             the witness refuses rather than sampling another device"
        ));
    }
    Ok(())
}

/// The full argument list of the GPU-memory fallback query, scoped to `index`
/// with `-i`: the fallback must read the same card the NVML leg would have
/// read. For an index with no device, `nvidia-smi -i` exits non-zero, so the
/// fallback fails closed exactly as the NVML leg does instead of silently
/// reading GPU 0. Pure so a test pins the args without a driver.
fn smi_gpu_query_args(index: u32) -> Vec<String> {
    vec![
        String::from("-i"),
        index.to_string(),
        String::from("--query-gpu=memory.total,memory.used"),
        String::from("--format=csv,noheader,nounits"),
    ]
}

/// The same `-i` scoping for the compute-apps query: the per-process
/// attribution belongs to the budgeted card, not to every card in the box.
fn smi_apps_query_args(index: u32) -> Vec<String> {
    vec![
        String::from("-i"),
        index.to_string(),
        String::from("--query-compute-apps=pid,used_memory"),
        String::from("--format=csv,noheader,nounits"),
    ]
}

/// Runs `nvidia-smi` with `args` and returns stdout (blocking task + timeout).
async fn smi(args: &[String]) -> Result<String, String> {
    tokio::time::timeout(SMI_TIMEOUT, async {
        let output = tokio::process::Command::new("nvidia-smi")
            .args(args)
            // A timed-out `nvidia-smi` would otherwise be dropped and keep running:
            // a wedged driver then accumulates stuck children (review, 2026-10-26).
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| format!("spawn nvidia-smi: {e}"))?;
        if !output.status.success() {
            return Err(format!("nvidia-smi exited {}", output.status));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    })
    .await
    .map_err(|_| "nvidia-smi timed out".to_string())?
}

/// Host RAM numbers: the header bar (A1, the v3.3 `GlobalMemoryStatusEx`
/// source) and the RAM admission gate's witness: RAM is its own resource ladder —
/// a CPU-resident row budgets against these numbers, never against the card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RamSample {
    /// Installed physical memory in GiB.
    pub total_gib: f64,
    /// In-use physical memory in GiB (total minus available).
    pub used_gib: f64,
}

impl RamSample {
    /// Physical free host memory, never negative.
    #[must_use]
    pub fn free_gib(&self) -> f64 {
        (self.total_gib - self.used_gib).max(0.0)
    }

    /// Whether the host has physically freed to `target_gib` of free RAM, within
    /// `tolerance_gib` — the RAM twin of
    /// [`crate::budget::MemorySample::freed_for`] (§0.3: the settle window is
    /// only legal after a proven release). Windows returns physical pages at
    /// process exit, so the window is short in practice; the discipline (a
    /// witness reading after the release proves the bytes, never the release
    /// ticket alone) stays.
    #[must_use]
    pub fn freed_for(&self, target_gib: f64, tolerance_gib: f64) -> bool {
        self.free_gib() + tolerance_gib >= target_gib
    }
}

/// The RAM counterpart of [`crate::budget::VramWitness`]: the host-memory
/// truth a CPU-resident admission is judged against. A `None` sample refuses
/// the load fail-closed, exactly as a dead card witness does (DOCTRINE 4) —
/// there is no ledger-only mode for RAM: an unattributable ledger would be a
/// guess at what the host already holds.
///
/// Sync by design: one `GlobalMemoryStatusEx` call per `sample()`, no cache
/// and no TTL — a syscall cannot spawn the process storm the card witness's
/// `nvidia-smi` fallback needed a cache against.
pub trait RamWitness: Send + Sync {
    /// Reads the host's RAM once. `None` = no honest number exists.
    fn sample(&self) -> Option<RamSample>;
}

/// The live witness: one `GlobalMemoryStatusEx` syscall per sample, no cache
/// (see [`RamWitness`]); bytes reach the caller already converted to GiB by
/// [`ram_sample`], so no MiB/bytes figure ever crosses into the gate.
pub struct GlobalRamWitness;

impl RamWitness for GlobalRamWitness {
    fn sample(&self) -> Option<RamSample> {
        ram_sample()
    }
}

/// Samples host RAM; `None` when the sample is nonsense (zero total), so the
/// page omits the bar rather than lying. Windows reads `GlobalMemoryStatusEx`;
/// Linux reads `/proc/meminfo`.
#[cfg(windows)]
#[must_use]
pub fn ram_sample() -> Option<RamSample> {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let status = unsafe {
        let mut status = MEMORYSTATUSEX {
            dwLength: u32::try_from(std::mem::size_of::<MEMORYSTATUSEX>())
                .expect("invariant: MEMORYSTATUSEX fits u32"),
            ..Default::default()
        };
        // Safety: the struct is initialized with its own size, as the API requires.
        GlobalMemoryStatusEx(&mut status).ok()?;
        status
    };
    let gib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    let total_gib = gib(status.ullTotalPhys);
    if total_gib <= 0.0 {
        return None;
    }
    Some(RamSample {
        total_gib,
        used_gib: total_gib - gib(status.ullAvailPhys),
    })
}

/// Linux: `MemTotal` and `MemAvailable` from `/proc/meminfo`.
#[cfg(unix)]
#[must_use]
pub fn ram_sample() -> Option<RamSample> {
    let (total, available) = crate::platform::host_ram_bytes()?;
    let gib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    let total_gib = gib(total);
    if total_gib <= 0.0 {
        return None;
    }
    Some(RamSample {
        total_gib,
        used_gib: total_gib - gib(available),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ram_sample_reports_plausible_numbers() {
        let sample = ram_sample().expect("GlobalMemoryStatusEx works on Windows");
        assert!(sample.total_gib > 0.0, "total: {}", sample.total_gib);
        assert!(
            sample.used_gib >= 0.0 && sample.used_gib <= sample.total_gib,
            "used {} vs total {}",
            sample.used_gib,
            sample.total_gib
        );
    }

    /// The witness-boundary conversion pin (bytes→GiB lives ONLY in
    /// `ram_sample`): the gate's trait object answers with the same GiB
    /// struct shape as the free function, so no MiB or raw-bytes figure can
    /// reach an admission comparison. Falsifier: a `RamWitness` impl that
    /// quoted MiB (or bytes) would leave the GiB-scale band below.
    /// The volatile `used_gib` fields are deliberately NOT compared across
    /// two reads: a busy card drifts kilobytes between consecutive
    /// `GlobalMemoryStatusEx` calls (flaky FAIL 2026-11-05, 3/4 red on a
    /// 95 GiB box), and the unit claim needs only the stable `total_gib`
    /// equality plus the scale band on each reader.
    #[test]
    fn the_ram_witness_answers_in_gib_like_the_free_function() {
        let live = GlobalRamWitness
            .sample()
            .expect("GlobalMemoryStatusEx works on Windows");
        let direct = ram_sample().expect("same call, same truth");
        assert_eq!(
            live.total_gib, direct.total_gib,
            "one kernel figure, GiB both sides"
        );
        for (name, sample) in [("trait", &live), ("free fn", &direct)] {
            assert!(
                sample.total_gib > 0.5 && sample.total_gib < 1_000_000.0,
                "GiB-scale total from {name}, got {}",
                sample.total_gib
            );
            assert!(
                sample.used_gib >= 0.0 && sample.used_gib <= sample.total_gib,
                "GiB-scale used from {name}, got {} of {}",
                sample.used_gib,
                sample.total_gib
            );
        }
    }

    /// The RAM settle compare (the `MemorySample::freed_for` twin):
    /// free is clamped at zero, the tolerance band is one-sided, and reaching
    /// the target exactly passes. Falsifier: clamp-free the free side and the
    /// nonsense reading passes; drop the tolerance and the exact-minus-band
    /// reading refuses.
    #[test]
    fn the_ram_freed_for_compare_is_the_clamped_one_sided_band() {
        let sample = |total: f64, used: f64| RamSample {
            total_gib: total,
            used_gib: used,
        };
        assert!(
            sample(64.0, 36.0).freed_for(28.0, 2.0),
            "free 28.0 meets the 28.0 target exactly"
        );
        assert!(
            sample(64.0, 38.0).freed_for(28.0, 2.0),
            "free 26.0 sits inside the one-sided 2.0 tolerance band"
        );
        assert!(
            !sample(64.0, 38.1).freed_for(28.0, 2.0),
            "below free 26.0 the band is spent and the settle keeps waiting"
        );
        assert!(
            !sample(64.0, 70.0).freed_for(5.0, 2.0),
            "a nonsense used-over-total reading clamps free to zero, not to a fake -6.0"
        );
        assert!(
            sample(64.0, 70.0).freed_for(1.0, 2.0),
            "at the clamped floor only the tolerance band can carry the target"
        );
        assert!(
            sample(64.0, 70.0).free_gib() == 0.0,
            "the clamp is the accessor's own rule"
        );
    }

    #[test]
    fn new_leaves_nvml_uninitialised() {
        // Construction must never touch the driver — a dying NVML
        // may not wedge boot before `/har/status` exists. Deterministic on every
        // machine, driver present or not: the OnceLock stays untouched by `new()`.
        let witness = NvmlWitness::new(0);
        assert!(
            !witness.nvml_initialized_for_test(),
            "the witness constructor must not run Nvml::init()"
        );
    }

    /// Manual mode names the configured index without touching NVML. The
    /// selected card has no inventory metadata, so the scheduler falls back to
    /// the index for the environment pin. Falsifier: make `selected_gpu` probe
    /// the driver or ignore the configured index and this pin fails.
    #[test]
    fn manual_selected_gpu_names_the_configured_index_without_a_driver() {
        let witness = NvmlWitness::new(3);
        let selected = witness
            .selected_gpu()
            .expect("manual NVML witness names its configured card");
        assert_eq!(selected.index, 3);
        assert!(selected.uuid.is_none());
        assert!(!selected.fallback);
        assert!(
            !witness.nvml_initialized_for_test(),
            "manual selection must stay bind-cheap and lazy"
        );
        assert_eq!(witness.selected_gpu().expect("cached selection").index, 3);
    }

    /// Automatic mode resolves inventory lazily and caches the chosen card.
    /// The fake inventory proves the selection rule reaches the witness without
    /// a driver. Falsifier: resolve on construction or on every call and the
    /// call count or the NVML-init assert fails.
    #[test]
    fn auto_selected_gpu_uses_inventory_and_caches_the_card() {
        use std::sync::atomic::AtomicUsize;

        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let cards = vec![
            crate::gpu::GpuCard {
                index: 0,
                uuid: "GPU-display".to_string(),
                pci_bus_id: "0000:01:00.0".to_string(),
                name: "display card".to_string(),
                total_gib: 12.0,
                display_active: Some(true),
                display_connected: Some(true),
            },
            crate::gpu::GpuCard {
                index: 1,
                uuid: "GPU-compute".to_string(),
                pci_bus_id: "0000:02:00.0".to_string(),
                name: "compute card".to_string(),
                total_gib: 72.0,
                display_active: Some(false),
                display_connected: Some(false),
            },
        ];
        let witness = NvmlWitness::new_auto_with_inventory(72.0, 2.0, 0, move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(cards.clone())
        });
        assert!(
            !witness.nvml_initialized_for_test(),
            "auto constructor must not touch NVML"
        );
        let selected = witness
            .selected_gpu()
            .expect("auto NVML witness names its selected card");
        assert_eq!(selected.index, 1);
        assert_eq!(selected.uuid.as_deref(), Some("GPU-compute"));
        assert_eq!(selected.pci_bus_id.as_deref(), Some("0000:02:00.0"));
        assert_eq!(selected.total_gib, Some(72.0));
        assert!(!selected.fallback);
        assert_eq!(
            witness.selected_gpu().expect("cached selection"),
            selected,
            "the second question returns the cached card"
        );
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "selection resolves once"
        );
        assert!(
            !witness.nvml_initialized_for_test(),
            "injected inventory never initializes NVML"
        );
    }

    /// Automatic mode falls back to the legacy index when inventory cannot
    /// answer, reports the fallback, and logs it once. Falsifier: panic or sample
    /// GPU 0 on an inventory failure, or resolve on every call and the call count
    /// fails.
    #[test]
    fn auto_selection_falls_back_to_the_legacy_index_when_inventory_fails() {
        use std::sync::atomic::AtomicUsize;

        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let witness = NvmlWitness::new_auto_with_inventory(72.0, 2.0, 4, move || {
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err("scripted inventory outage".to_string())
        });
        let selected = witness
            .selected_gpu()
            .expect("fallback still names the legacy index");
        assert_eq!(selected.index, 4);
        assert!(selected.uuid.is_none());
        assert!(selected.fallback);
        assert_eq!(witness.selected_gpu().expect("cached fallback").index, 4);
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "the fallback resolves once"
        );
        assert!(
            !witness.nvml_initialized_for_test(),
            "injected inventory never initializes NVML"
        );
    }

    #[test]
    fn prime_initialises_without_sample() {
        // `prime()` runs the lazy init to completion with no
        // sample. Deterministic on every machine shape: an init that fails stores the
        // remembered `None`, so `nvml_initialized_for_test()` is true either way and
        // the source stays on the fallback — driver-less boxes pass too.
        let witness = NvmlWitness::new(0);
        witness.prime();
        assert!(
            witness.nvml_initialized_for_test(),
            "prime() must run Nvml::init() to completion"
        );
        if witness.nvml.get().expect("init ran").is_none() {
            assert_eq!(witness.source(), "nvidia-smi (fallback)");
        }
    }

    #[tokio::test]
    async fn first_sample_pays_the_nvml_init() {
        // The other half of the laziness pin: `sample()` still reaches the driver
        // exactly as before — both machine shapes are asserted explicitly, so
        // neither can pass vacuously.
        let witness = NvmlWitness::new(0);
        let _ = witness.sample().await;
        if witness.nvml_initialized_for_test() {
            match witness.nvml.get().expect("init ran") {
                // The driver answered the init: the sample path ran NVML-first.
                Some(_) => {}
                // Init ran and failed: the witness fell back, and the source
                // label must never claim NVML in that case.
                None => {
                    assert_eq!(witness.source(), "nvidia-smi (fallback)");
                }
            }
        } else {
            panic!("sample() must pay the lazy Nvml::init() on every machine shape");
        }
    }

    #[tokio::test]
    async fn source_labels_nvml_and_the_fallback_apart() {
        // A fallback reading must never be displayed as an in-process NVML one,
        // so the two cases cannot collapse into one label. With the init lazy, the
        // distinction only exists after the first sample — that is when it is pinned.
        let witness = NvmlWitness::new(0);
        let _ = witness.sample().await;
        let initialized = witness.nvml.get().is_some_and(|slot| slot.is_some());
        let expected = if initialized {
            "NVML"
        } else {
            "nvidia-smi (fallback)"
        };
        assert_eq!(witness.source(), expected);
        *witness.fell_back.lock().expect("witness lock") = true;
        assert_eq!(witness.source(), "nvidia-smi (fallback)");
    }

    /// Regression: the old latch was sticky (`fell_back || smi`, never
    /// cleared), so after one transient per-call NVML failure — init stays `Some`,
    /// only `device_count`/`memory_info` hiccup — every later figure actually
    /// served from NVML was labelled "nvidia-smi (fallback)" for the life of the
    /// process. The update is the producing leg alone: the sticky form returns
    /// `true` on the second leg, the fix returns `false`. The NVML call itself is
    /// not injectable, so the state machine is pinned as the pure helper
    /// [`next_fell_back`]; [`VramWitness::sample`] routes the real path through it.
    #[test]
    fn fallback_latch_follows_the_producing_leg() {
        assert!(
            next_fell_back(false, ServingSource::Smi),
            "a fallback sample is labelled a fallback"
        );
        assert!(
            !next_fell_back(true, ServingSource::Nvml),
            "an NVML sample must clear the fallback attribution (sticky latch kept claiming fallback)"
        );
        assert!(
            next_fell_back(false, ServingSource::Smi),
            "a later fallback labels as a fallback again"
        );
    }

    /// The label decision for the figure currently served: NVML only while the
    /// driver answered AND the last figure came from it; fail-closed labelling
    /// keeps everything a fallback while NVML never answered, latch or not.
    #[test]
    fn source_label_names_the_current_figure_s_producer() {
        assert_eq!(source_label(false, false), "NVML");
        assert_eq!(source_label(false, true), "nvidia-smi (fallback)");
        assert_eq!(source_label(true, false), "nvidia-smi (fallback)");
        assert_eq!(source_label(true, true), "nvidia-smi (fallback)");
    }

    /// The bounds rule that makes an out-of-range `device_index` fail closed:
    /// the witness samples only a device the driver reports. Pre-change the
    /// code hardcoded device 0 and had no index to bound, so this helper did
    /// not exist and the falsifier does not compile against the old code.
    #[test]
    fn device_selection_refuses_an_index_the_driver_does_not_report() {
        assert!(check_device_selection(0, 1).is_ok(), "GPU 0 on one card");
        assert!(check_device_selection(1, 2).is_ok(), "GPU 1 on two cards");
        assert!(
            check_device_selection(0, 0).is_err(),
            "a box with no card has no GPU 0 to borrow"
        );
        let reason = check_device_selection(1, 1).expect_err("one card has no GPU 1");
        assert!(reason.contains("device_index 1"), "{reason}");
        let reason = check_device_selection(u32::MAX, 1).expect_err("no box has that card");
        assert!(reason.contains("out of range"), "{reason}");
    }

    /// The smi fallback must read the configured card, not GPU 0: both query
    /// argument lists carry `-i <index>` ahead of the query flag, with the
    /// index rendered from the configured value. Pure pin, no driver needed.
    /// Pre-change the args carried no `-i` at all, so the fallback always
    /// read GPU 0 whatever the config said.
    #[test]
    fn the_smi_fallback_args_carry_the_device_index() {
        for (name, args) in [
            ("gpu query", smi_gpu_query_args(1)),
            ("apps query", smi_apps_query_args(1)),
        ] {
            assert_eq!(args[0], "-i", "{name} must scope the device");
            assert_eq!(args[1], "1", "{name} must scope the configured index");
            assert_eq!(
                args[args.len() - 1],
                "--format=csv,noheader,nounits",
                "{name} keeps the csv contract"
            );
        }
        assert!(
            smi_gpu_query_args(3)[2].starts_with("--query-gpu="),
            "the gpu query keeps its shape"
        );
        assert!(
            smi_apps_query_args(3)[2].starts_with("--query-compute-apps="),
            "the apps query keeps its shape"
        );
        assert_eq!(
            smi_gpu_query_args(3)[1],
            "3",
            "the selector renders the configured value, not a constant"
        );
    }

    /// Fail closed on an index no card answers: a live `sample()` must return
    /// `Err` and never a GPU-0 reading. This falsifier fails on pre-change
    /// code because the pre-change `NvmlWitness` had no device index at all
    /// (it hardcoded GPU 0): the call below did not exist, and the equivalent
    /// old call returned a real GPU-0 reading on a machine with a driver.
    /// Driver-less shapes still hold: there the NVML leg and the smi spawn
    /// each fail for their own reason, so `Err` is the verdict on every
    /// machine, and an `Err` carries no figure to misattribute.
    #[tokio::test]
    async fn an_out_of_range_device_index_refuses_instead_of_sampling_gpu_zero() {
        let witness = NvmlWitness::new(u32::MAX);
        let outcome = witness.sample().await;
        assert!(
            outcome.is_err(),
            "no card answers index u32::MAX, got {outcome:?}"
        );
        assert!(
            witness.sample_boot().is_err(),
            "the boot probe must refuse the same index, not probe GPU 0"
        );
    }

    /// A named pool witness resolves its configured UUID/PCI card from inventory
    /// and never borrows another card. Falsifier: fall back to index 0 or ignore
    /// the configured ID and the selected-card asserts fail.
    #[test]
    fn named_witness_resolves_the_configured_card_from_inventory() {
        let cards = vec![
            crate::gpu::GpuCard {
                index: 0,
                uuid: "GPU-display".to_string(),
                pci_bus_id: "0000:01:00.0".to_string(),
                name: "display".to_string(),
                total_gib: 16.0,
                display_active: Some(true),
                display_connected: Some(true),
            },
            crate::gpu::GpuCard {
                index: 1,
                uuid: "GPU-compute".to_string(),
                pci_bus_id: "0000:02:00.0".to_string(),
                name: "compute".to_string(),
                total_gib: 72.0,
                display_active: Some(false),
                display_connected: Some(false),
            },
        ];
        let cards_for_compute = cards.clone();
        let witness = NvmlWitness::with_mode(
            SelectionMode::Named {
                card_id: "GPU-compute".to_string(),
            },
            Some(Arc::new(move || Ok(cards_for_compute.clone()))),
        );
        let selected = witness.selected_gpu().expect("named witness answers");
        assert_eq!(selected.index, 1);
        assert_eq!(selected.uuid.as_deref(), Some("GPU-compute"));
        assert_eq!(selected.pci_bus_id.as_deref(), Some("0000:02:00.0"));
        assert_eq!(selected.total_gib, Some(72.0));
        assert!(!selected.fallback);

        let cards_for_pci = cards.clone();
        let by_pci = NvmlWitness::with_mode(
            SelectionMode::Named {
                card_id: "0000:01:00.0".to_string(),
            },
            Some(Arc::new(move || Ok(cards_for_pci.clone()))),
        );
        let selected = by_pci.selected_gpu().expect("PCI id resolves");
        assert_eq!(selected.index, 0);
        assert_eq!(selected.uuid.as_deref(), Some("GPU-display"));
    }

    /// NVML reports the full 8-hex PCI domain; both 8-hex and 4-hex spellings
    /// resolve the inventory card by numeric fields. Falsifier: exact string
    /// comparison rejects the 4-hex alias or fails to resolve the NVML form.
    #[test]
    fn named_witness_resolves_eight_hex_pci_bus_id_and_its_four_hex_alias() {
        let cards = vec![crate::gpu::GpuCard {
            index: 0,
            uuid: "GPU-pci".to_string(),
            pci_bus_id: "00000000:01:00.0".to_string(),
            name: "pci-card".to_string(),
            total_gib: 16.0,
            display_active: Some(false),
            display_connected: Some(false),
        }];
        for wanted in ["00000000:01:00.0", "0000:01:00.0"] {
            let cards = cards.clone();
            let witness = NvmlWitness::with_mode(
                SelectionMode::Named {
                    card_id: wanted.to_string(),
                },
                Some(Arc::new(move || Ok(cards.clone()))),
            );
            let selected = witness.selected_gpu().expect("PCI lookup answers");
            assert_eq!(selected.index, 0, "{wanted}");
            assert_eq!(selected.uuid.as_deref(), Some("GPU-pci"), "{wanted}");
            assert_eq!(
                selected.pci_bus_id.as_deref(),
                Some("00000000:01:00.0"),
                "{wanted}"
            );
            assert!(!selected.fallback, "{wanted}");
        }
    }

    /// A configured card missing from inventory fails closed instead of falling
    /// back to GPU 0. Falsifier: fall back to the legacy index and this assert
    /// sees a usable card.
    #[test]
    fn named_witness_missing_card_fails_closed() {
        let cards = vec![crate::gpu::GpuCard {
            index: 0,
            uuid: "GPU-present".to_string(),
            pci_bus_id: "0000:01:00.0".to_string(),
            name: "present".to_string(),
            total_gib: 16.0,
            display_active: None,
            display_connected: None,
        }];
        let witness = NvmlWitness::with_mode(
            SelectionMode::Named {
                card_id: "GPU-missing".to_string(),
            },
            Some(Arc::new(move || Ok(cards.clone()))),
        );
        let selected = witness.selected_gpu().expect("selection still answers");
        assert!(selected.fallback, "a missing card is marked unresolved");
        assert_eq!(selected.index, u32::MAX, "no other card is borrowed");
        assert!(selected.uuid.is_none());
    }

    /// The pool witness refuses an aggregate sample and names no single card.
    /// Falsifier: return a summed free figure and this assert fails.
    #[test]
    fn pool_witness_refuses_an_aggregate_sample() {
        let witness = NvmlPoolWitness::new(["GPU-a", "GPU-b"]);
        assert_eq!(witness.card_ids(), vec!["GPU-a", "GPU-b"]);
        assert!(witness.selected_gpu().is_none());
        let outcome = tokio::runtime::Runtime::new()
            .expect("test runtime")
            .block_on(witness.sample());
        assert!(
            outcome.is_err(),
            "the pool witness never returns aggregate free VRAM"
        );
    }

    /// Seed one card witness's short-lived cache with a fake reading so the
    /// pool's healthy-card sample leg runs without a driver.
    fn seed_pool_card_sample(pool: &NvmlPoolWitness, card_id: &str, used_gib: f64) {
        let witness = pool.cards.get(card_id).expect("configured witness");
        *witness.cache.lock().expect("witness cache lock") = Some((
            Instant::now(),
            MemorySample {
                total_gib: 72.0,
                used_gib,
                processes: Vec::new(),
                attribution: crate::budget::AttributionQuality::Unavailable,
            },
        ));
    }

    /// A missing configured card fails closed for that entry only; the healthy
    /// card stays sampleable and selectable. Falsifier: make the missing card
    /// poison the whole pool map and the healthy sample/selection asserts fail.
    #[test]
    fn pool_witness_missing_card_fails_closed_per_card_and_healthy_card_samples() {
        let inventory_cards = vec![crate::gpu::GpuCard {
            index: 1,
            uuid: "GPU-healthy".to_string(),
            pci_bus_id: "00000000:02:00.0".to_string(),
            name: "healthy-card".to_string(),
            total_gib: 72.0,
            display_active: Some(false),
            display_connected: Some(false),
        }];
        let witness =
            NvmlPoolWitness::new_with_inventory(["GPU-missing", "GPU-healthy"], move || {
                Ok(inventory_cards.clone())
            });
        let map = witness.resolve_card_map();
        let missing = map
            .get("GPU-missing")
            .expect("missing card has an entry")
            .as_ref()
            .expect_err("the missing card fails closed");
        assert!(missing.contains("`GPU-missing`"), "{missing}");
        assert!(missing.contains("fails closed"), "{missing}");
        let healthy = map
            .get("GPU-healthy")
            .expect("healthy card has an entry")
            .as_ref()
            .expect("the healthy card resolves");
        assert_eq!(healthy.index, 1);
        assert!(witness.selected_gpu_card("GPU-missing").is_none());
        assert!(witness.selected_gpu_card("GPU-healthy").is_some());
        assert_eq!(witness.card_source("GPU-missing"), "unavailable");
        assert_ne!(witness.card_source("GPU-healthy"), "unavailable");
        assert!(
            witness
                .card_resolution_error("GPU-missing")
                .is_some_and(|reason| reason.contains("GPU-missing")),
            "the missing card exposes its per-card error"
        );
        assert!(witness.card_resolution_error("GPU-healthy").is_none());
        seed_pool_card_sample(&witness, "GPU-healthy", 10.0);
        let runtime = tokio::runtime::Runtime::new().expect("test runtime");
        let sample = runtime
            .block_on(witness.sample_card("GPU-healthy"))
            .expect("the healthy card still samples");
        assert_eq!(sample.total_gib, 72.0);
        assert_eq!(sample.used_gib, 10.0);
        let missing_sample = runtime
            .block_on(witness.sample_card("GPU-missing"))
            .expect_err("the missing card samples fail closed");
        assert!(missing_sample.contains("`GPU-missing`"), "{missing_sample}");
    }

    /// Two configured aliases for one physical card refuse those alias entries
    /// and name both configured IDs; a healthy unrelated third card still
    /// resolves and samples. Falsifier: poison the whole pool map and the
    /// healthy card's sample/selection asserts fail.
    #[test]
    fn pool_witness_duplicate_alias_pair_refuses_aliases_and_keeps_healthy_third_card() {
        let inventory_cards = vec![
            crate::gpu::GpuCard {
                index: 0,
                uuid: "GPU-x".to_string(),
                pci_bus_id: "00000000:01:00.0".to_string(),
                name: "shared-card".to_string(),
                total_gib: 16.0,
                display_active: Some(false),
                display_connected: Some(false),
            },
            crate::gpu::GpuCard {
                index: 1,
                uuid: "GPU-healthy".to_string(),
                pci_bus_id: "00000000:02:00.0".to_string(),
                name: "healthy-card".to_string(),
                total_gib: 72.0,
                display_active: Some(false),
                display_connected: Some(false),
            },
        ];
        let witness = NvmlPoolWitness::new_with_inventory(
            ["GPU-x", "0000:01:00.0", "GPU-healthy"],
            move || Ok(inventory_cards.clone()),
        );
        let map = witness.resolve_card_map();
        for alias in ["GPU-x", "0000:01:00.0"] {
            let error = map
                .get(alias)
                .expect("alias has an entry")
                .as_ref()
                .expect_err("the duplicate alias refuses");
            assert!(error.contains("`GPU-x`"), "{error}");
            assert!(error.contains("`0000:01:00.0`"), "{error}");
            assert!(error.contains("duplicate"), "{error}");
            assert!(error.contains("NVML index 0"), "{error}");
            assert!(
                witness
                    .card_resolution_error(alias)
                    .is_some_and(|reason| reason.contains("GPU-x")),
                "the alias exposes the duplicate error"
            );
        }
        let healthy = map
            .get("GPU-healthy")
            .expect("healthy card has an entry")
            .as_ref()
            .expect("the healthy third card resolves");
        assert_eq!(healthy.index, 1);
        assert!(witness.selected_gpu_card("GPU-x").is_none());
        assert!(witness.selected_gpu_card("0000:01:00.0").is_none());
        assert!(witness.selected_gpu_card("GPU-healthy").is_some());
        assert!(witness.card_resolution_error("GPU-healthy").is_none());
        seed_pool_card_sample(&witness, "GPU-healthy", 11.0);
        let runtime = tokio::runtime::Runtime::new().expect("test runtime");
        assert_eq!(
            runtime
                .block_on(witness.sample_card("GPU-healthy"))
                .expect("the healthy third card still samples")
                .used_gib,
            11.0
        );
        let alias_error = runtime
            .block_on(witness.sample_card("GPU-x"))
            .expect_err("sampling a duplicate alias fails closed");
        assert!(alias_error.contains("`GPU-x`"), "{alias_error}");
        assert!(alias_error.contains("`0000:01:00.0`"), "{alias_error}");
    }

    /// The production pool-witness constructor excludes a disabled alias. The
    /// enabled card stays resolvable, so the disabled alias cannot become a
    /// duplicate of the enabled physical card. Falsifier: regress the production
    /// constructor to raw configured IDs and the disabled alias enters the map
    /// and poisons the enabled card.
    #[test]
    fn pool_witness_map_excludes_disabled_card_ids() {
        let cfg = crate::config::AppConfig {
            gpu_mode: crate::config::GpuMode::Pool,
            gpus: vec![
                crate::config::GpuCardConfig {
                    id: "GPU-a".to_string(),
                    role: crate::config::CardRole::Compute,
                    reserve_gb: None,
                    allow_inference: true,
                    enabled: true,
                },
                crate::config::GpuCardConfig {
                    id: "GPU-b".to_string(),
                    role: crate::config::CardRole::Compute,
                    reserve_gb: None,
                    allow_inference: true,
                    enabled: true,
                },
                crate::config::GpuCardConfig {
                    // Disabled alias of the enabled GPU-a physical card.
                    id: "00000000:01:00.0".to_string(),
                    role: crate::config::CardRole::Compute,
                    reserve_gb: None,
                    allow_inference: true,
                    enabled: false,
                },
            ],
            ..crate::config::AppConfig::default()
        };
        assert!(cfg.validate().is_empty(), "{:?}", cfg.validate());
        let production = NvmlPoolWitness::from_config(&cfg);
        assert_eq!(
            production.card_ids(),
            vec!["GPU-a", "GPU-b"],
            "the production constructor must exclude the disabled alias"
        );
        assert!(
            !production
                .card_ids()
                .contains(&"00000000:01:00.0".to_string()),
            "the disabled alias is not part of the witness map"
        );
        // Resolve the production-filtered IDs against a fake inventory: the
        // enabled GPU-a card must stay healthy even though the disabled alias
        // names the same physical card.
        let filtered_ids = production.card_ids();
        let inventory_cards = vec![
            crate::gpu::GpuCard {
                index: 0,
                uuid: "GPU-a".to_string(),
                pci_bus_id: "00000000:01:00.0".to_string(),
                name: "a".to_string(),
                total_gib: 16.0,
                display_active: Some(false),
                display_connected: Some(false),
            },
            crate::gpu::GpuCard {
                index: 1,
                uuid: "GPU-b".to_string(),
                pci_bus_id: "00000000:02:00.0".to_string(),
                name: "b".to_string(),
                total_gib: 72.0,
                display_active: Some(false),
                display_connected: Some(false),
            },
        ];
        let witness =
            NvmlPoolWitness::new_with_inventory(filtered_ids, move || Ok(inventory_cards.clone()));
        let map = witness.resolve_card_map();
        let resolved_a = map
            .get("GPU-a")
            .expect("enabled card has an entry")
            .as_ref()
            .expect("enabled card stays resolvable with the disabled alias excluded");
        assert_eq!(resolved_a.index, 0);
        assert!(map.get("GPU-b").is_some_and(|result| result.is_ok()));
        assert!(!map.contains_key("00000000:01:00.0"));
        assert!(witness.selected_gpu_card("GPU-a").is_some());
        assert!(witness.selected_gpu_card("00000000:01:00.0").is_none());
        let runtime = tokio::runtime::Runtime::new().expect("test runtime");
        assert!(
            runtime
                .block_on(witness.sample_card("00000000:01:00.0"))
                .is_err(),
            "a disabled card is not part of the witness map"
        );
    }
}
