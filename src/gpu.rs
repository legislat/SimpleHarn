//! Stable GPU inventory metadata and the single-card selection rule.
//!
//! The harness stays single-card: the witness samples one card and the scheduler
//! pins engine children to it. Pooled admission, per-card ledgers, split models,
//! and a second-card UI are outside this module. The selection rule is pure so
//! the witness and tests share one decision without a driver.

use std::cmp::Ordering;
use std::collections::BTreeMap;

/// Stable metadata for one card reported by NVML.
#[derive(Debug, Clone, PartialEq)]
pub struct GpuCard {
    /// NVML device index.
    pub index: u32,
    /// GPU UUID, which stays stable across reboots.
    pub uuid: String,
    /// PCI bus ID, for example `0000:01:00.0`.
    pub pci_bus_id: String,
    /// Device name.
    pub name: String,
    /// Total VRAM in GiB.
    pub total_gib: f64,
    /// NVML display-active flag, or `None` when the driver cannot answer.
    pub display_active: Option<bool>,
    /// NVML display-connected flag, or `None` when the driver cannot answer.
    pub display_connected: Option<bool>,
}

/// The card selected for witness sampling and engine pinning.
///
/// `index` is always set. The other metadata stays `None` when the selection
/// came from a manual index or from the automatic mode's legacy fallback.
/// `fallback` marks the automatic mode's fallback to `device_index`.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectedGpu {
    /// NVML index of the selected card.
    pub index: u32,
    /// Stable GPU UUID when inventory answered.
    pub uuid: Option<String>,
    /// PCI bus ID when inventory answered.
    pub pci_bus_id: Option<String>,
    /// Device name when inventory answered.
    pub name: Option<String>,
    /// Total VRAM in GiB when inventory answered.
    pub total_gib: Option<f64>,
    /// Display-active flag when inventory answered.
    pub display_active: Option<bool>,
    /// Display-connected flag when inventory answered.
    pub display_connected: Option<bool>,
    /// True when automatic selection fell back to the legacy device index.
    pub fallback: bool,
}

impl SelectedGpu {
    /// Selects a card from inventory metadata.
    #[must_use]
    pub fn from_card(card: GpuCard) -> Self {
        SelectedGpu {
            index: card.index,
            uuid: Some(card.uuid),
            pci_bus_id: Some(card.pci_bus_id),
            name: Some(card.name),
            total_gib: Some(card.total_gib),
            display_active: card.display_active,
            display_connected: card.display_connected,
            fallback: false,
        }
    }

    /// Selects a card by its NVML index without inventory metadata.
    #[must_use]
    pub fn from_index(index: u32) -> Self {
        SelectedGpu {
            index,
            uuid: None,
            pci_bus_id: None,
            name: None,
            total_gib: None,
            display_active: None,
            display_connected: None,
            fallback: false,
        }
    }

    /// Selects the legacy fallback index when inventory cannot answer.
    #[must_use]
    pub fn fallback(index: u32) -> Self {
        SelectedGpu {
            fallback: true,
            ..SelectedGpu::from_index(index)
        }
    }
}

/// Placement action for a process engine row after the card is selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowPlacement {
    /// Hide every other card: set `CUDA_VISIBLE_DEVICES` to the selected card.
    PinViaEnv,
    /// Keep every card visible because the row declares the selected physical index.
    KeepVisible,
}

/// Returns the short operator-facing label for a card, matching the control
/// page: `GPU<index>-<model>` (for example `GPU1-RTX-5000-PRO`), or the stable
/// configured id when the card has no resolved inventory metadata.
///
/// The label is deliberately derived from NVML metadata rather than the raw
/// UUID so logs, refusals, and the UI name the same card the same way.
#[must_use]
pub(crate) fn card_label(card_id: &str, selected: Option<&SelectedGpu>) -> String {
    let Some(selected) = selected else {
        return card_id.to_string();
    };
    // Mock/test metadata sometimes uses the configured id as its name; do not
    // turn that into a synthetic `GPU0-GPU-a` badge.
    if selected.name.as_deref() == Some(card_id) {
        return card_id.to_string();
    }
    let Some(model) = selected.name.as_deref().and_then(short_card_model_name) else {
        return card_id.to_string();
    };
    format!("GPU{}-{}", selected.index, model)
}

/// Reduces an NVML model name to the short uppercase badge component:
/// `NVIDIA GeForce RTX 5070 Ti` -> `RTX-5070-TI`,
/// `NVIDIA RTX PRO 5000 72GB Blackwell` -> `RTX-5000-PRO`.
///
/// The numeric model is placed before the variant tokens so every RTX card
/// follows one `RTX-<number>-<variant>` shape.
fn short_card_model_name(name: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for token in name.split_whitespace() {
        if parts.is_empty() && token.eq_ignore_ascii_case("NVIDIA") {
            continue;
        }
        if parts.is_empty() && token.eq_ignore_ascii_case("GeForce") {
            continue;
        }
        if is_capacity_token(token) {
            break;
        }
        parts.push(token);
    }
    if parts.is_empty() {
        return None;
    }
    let number = parts
        .iter()
        .position(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()));
    let Some(number) = number else {
        return Some(parts.join("-").to_ascii_uppercase());
    };
    if !parts.iter().any(|part| part.eq_ignore_ascii_case("RTX")) {
        return Some(parts.join("-").to_ascii_uppercase());
    }
    let mut ordered: Vec<&str> = Vec::with_capacity(parts.len());
    ordered.push("RTX");
    ordered.push(parts[number]);
    for (index, part) in parts.iter().enumerate() {
        if index == number || part.eq_ignore_ascii_case("RTX") {
            continue;
        }
        ordered.push(part);
    }
    Some(ordered.join("-").to_ascii_uppercase())
}

/// True for a VRAM-capacity token such as `72GB`; such tokens and anything
/// after them are not part of the short badge name.
fn is_capacity_token(token: &str) -> bool {
    let trimmed = token.trim_matches(|c: char| !c.is_ascii_alphanumeric());
    let lower = trimmed.to_ascii_lowercase();
    let Some(digits) = lower.strip_suffix("gb") else {
        return false;
    };
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

/// The CUDA device order that makes numeric CUDA indices follow the NVML PCI
/// bus order. The harness sets this on every pinned process child.
pub const CUDA_DEVICE_ORDER: &str = "PCI_BUS_ID";

/// Returns the value for `CUDA_VISIBLE_DEVICES`.
///
/// Unix passes `uuid_allowed = true`, so a reported UUID wins over the index.
/// Windows passes `false`, so the child receives the physical index.
#[must_use]
pub fn cuda_visible_devices_value(selected: &SelectedGpu, uuid_allowed: bool) -> String {
    if uuid_allowed {
        if let Some(uuid) = selected
            .uuid
            .as_deref()
            .map(str::trim)
            .filter(|uuid| !uuid.is_empty())
        {
            return uuid.to_string();
        }
    }
    selected.index.to_string()
}

/// Builds the harness-owned CUDA environment for a pinned process child.
///
/// The map carries `CUDA_VISIBLE_DEVICES` and `CUDA_DEVICE_ORDER=PCI_BUS_ID`.
/// The visibility value is the card UUID on Unix when inventory reports one,
/// otherwise the NVML index; Windows receives the index.
#[must_use]
pub fn cuda_pin_env(selected: &SelectedGpu) -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "CUDA_VISIBLE_DEVICES".to_string(),
            cuda_visible_devices_value(selected, cfg!(unix)),
        ),
        (
            "CUDA_DEVICE_ORDER".to_string(),
            CUDA_DEVICE_ORDER.to_string(),
        ),
    ])
}

/// Decides how a process engine row pins to the selected card.
///
/// A Strata or Xolotl row that declares a nonzero `strata_gpu` or `xolotl_gpu`
/// keeps all cards visible when its index equals `selected_index`. The harness
/// refuses the row by name when the index disagrees. A row with the key absent
/// or `0` uses the environment pin, so the selected card becomes visible index
/// `0` inside the child.
///
/// # Errors
///
/// Returns a refusal sentence naming the row key when a declared nonzero index
/// disagrees with `selected_index`.
pub fn row_placement(
    engine: &str,
    raw: &BTreeMap<String, String>,
    selected_index: u32,
) -> Result<RowPlacement, String> {
    let key = match engine {
        "strata" => "strata_gpu",
        "xolotl" => "xolotl_gpu",
        _ => return Ok(RowPlacement::PinViaEnv),
    };
    let Some(value) = raw.get(key) else {
        return Ok(RowPlacement::PinViaEnv);
    };
    let value = value.trim();
    if value.is_empty() {
        return Ok(RowPlacement::PinViaEnv);
    }
    let declared = value
        .parse::<u64>()
        .map_err(|_| format!("`{key}` must be a non-negative integer: {value}"))?;
    if declared == 0 {
        return Ok(RowPlacement::PinViaEnv);
    }
    if declared == u64::from(selected_index) {
        return Ok(RowPlacement::KeepVisible);
    }
    Err(format!(
        "`{key}` is {declared}, which disagrees with the selected GPU index \
         {selected_index}: the harness refuses the row rather than hiding cards or \
         moving the engine to another card"
    ))
}

/// Whether a card's total matches the configured total within tolerance.
fn total_matches(card: &GpuCard, configured_total_gb: f64, tolerance_gb: f64) -> bool {
    card.total_gib.is_finite() && (card.total_gib - configured_total_gb).abs() <= tolerance_gb
}

/// Whether a card reports no active display and no connected display.
///
/// A `None` flag is unknown and does not disqualify the card. An explicit
/// `true` on either flag disqualifies it.
fn display_is_free(card: &GpuCard) -> bool {
    card.display_active != Some(true) && card.display_connected != Some(true)
}

/// Orders two cards from least preferred to most preferred.
fn preference(a: &GpuCard, b: &GpuCard, configured_total_gb: f64, tolerance_gb: f64) -> Ordering {
    let a_matches = total_matches(a, configured_total_gb, tolerance_gb);
    let b_matches = total_matches(b, configured_total_gb, tolerance_gb);
    match (a_matches, b_matches) {
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    let a_free = display_is_free(a);
    let b_free = display_is_free(b);
    match (a_free, b_free) {
        (true, false) => return Ordering::Greater,
        (false, true) => return Ordering::Less,
        _ => {}
    }
    match a.total_gib.partial_cmp(&b.total_gib) {
        Some(Ordering::Greater) => return Ordering::Greater,
        Some(Ordering::Less) => return Ordering::Less,
        _ => {}
    }
    // A smaller UUID wins the stable tie-break.
    match a.uuid.cmp(&b.uuid) {
        Ordering::Less => return Ordering::Greater,
        Ordering::Greater => return Ordering::Less,
        Ordering::Equal => {}
    }
    // A smaller index wins when UUIDs compare equal.
    b.index.cmp(&a.index)
}

/// Selects one card with the deterministic single-card rule.
///
/// The rule prefers a card whose total matches `configured_total_gb` within
/// `tolerance_gb`. It then prefers a card with no active display and no
/// connected display. It then takes the largest card. A stable tie-break uses
/// the UUID, then the NVML index.
///
/// When `cards` is empty, the function returns `fallback_index` with
/// `SelectedGpu::fallback` set, so the caller can report the fallback.
#[must_use]
pub fn select_gpu(
    cards: &[GpuCard],
    configured_total_gb: f64,
    tolerance_gb: f64,
    fallback_index: u32,
) -> SelectedGpu {
    cards
        .iter()
        .max_by(|a, b| preference(a, b, configured_total_gb, tolerance_gb))
        .map_or_else(
            || SelectedGpu::fallback(fallback_index),
            |card| SelectedGpu::from_card(card.clone()),
        )
}

/// Reads the card inventory through an initialized NVML handle.
///
/// # Errors
///
/// Returns a sentence naming the failed NVML call when the device count cannot
/// answer. A card whose device handle or memory total cannot be read is skipped.
/// Missing UUID, name, PCI bus ID, and display metadata degrade to empty or
/// `None` metadata instead of rejecting the whole inventory.
pub fn probe_nvml(nvml: &nvml_wrapper::Nvml) -> Result<Vec<GpuCard>, String> {
    probe_inventory(nvml)
}

/// Per-card NVML inventory source used by the probe.
///
/// Production implements this for [`nvml_wrapper::Nvml`]. A fake source lets
/// tests exercise the same device-count and handle-acquisition seam the
/// production probe uses, including a failing handle on one card.
trait InventorySource {
    /// Number of devices the source reports.
    fn device_count(&self) -> Result<u32, nvml_wrapper::error::NvmlError>;

    /// Reads one card's metadata and required memory total.
    fn card_readout(&self, index: u32) -> Result<CardReadout, nvml_wrapper::error::NvmlError>;
}

impl InventorySource for nvml_wrapper::Nvml {
    fn device_count(&self) -> Result<u32, nvml_wrapper::error::NvmlError> {
        nvml_wrapper::Nvml::device_count(self)
    }

    fn card_readout(&self, index: u32) -> Result<CardReadout, nvml_wrapper::error::NvmlError> {
        let device = nvml_wrapper::Nvml::device_by_index(self, index)?;
        Ok(CardReadout {
            name: device.name(),
            uuid: device.uuid(),
            pci_bus_id: device.pci_info().map(|info| info.bus_id),
            total_bytes: device.memory_info().map(|info| info.total),
            display_active: device.is_display_active().ok(),
            display_connected: device.is_display_connected().ok(),
        })
    }
}

/// Consumes an inventory source into cards.
///
/// A per-index handle error skips that card; a readout whose memory total is
/// missing is also skipped; descriptive metadata errors degrade to empty text.
/// The source is injected so the production acquisition seam is testable
/// without a driver.
fn probe_inventory<S: InventorySource>(source: &S) -> Result<Vec<GpuCard>, String> {
    let count = source
        .device_count()
        .map_err(|error| format!("NVML device_count: {error}"))?;
    let mut readouts = Vec::with_capacity(count as usize);
    for index in 0..count {
        let readout = match source.card_readout(index) {
            Ok(readout) => {
                if readout.total_bytes.is_err() {
                    tracing::debug!(index, "skipping NVML card whose memory total is unreadable");
                }
                Ok(readout)
            }
            Err(error) => {
                tracing::debug!(
                    index,
                    error = %error,
                    "skipping NVML card whose device handle is unreadable"
                );
                Err(error)
            }
        };
        readouts.push((index, readout));
    }
    Ok(collect_probe_cards(readouts))
}

/// The per-card NVML readout before the required-total filter.
struct CardReadout {
    name: Result<String, nvml_wrapper::error::NvmlError>,
    uuid: Result<String, nvml_wrapper::error::NvmlError>,
    pci_bus_id: Result<String, nvml_wrapper::error::NvmlError>,
    total_bytes: Result<u64, nvml_wrapper::error::NvmlError>,
    display_active: Option<bool>,
    display_connected: Option<bool>,
}

/// Assembles one card from its readout. A missing memory total skips the card;
/// missing descriptive metadata becomes empty text.
fn card_from_readout(index: u32, readout: CardReadout) -> Option<GpuCard> {
    let total_bytes = readout.total_bytes.ok()?;
    Some(GpuCard {
        index,
        uuid: readout.uuid.unwrap_or_default(),
        pci_bus_id: readout.pci_bus_id.unwrap_or_default(),
        name: readout.name.unwrap_or_default(),
        total_gib: total_bytes as f64 / (1024.0 * 1024.0 * 1024.0),
        display_active: readout.display_active,
        display_connected: readout.display_connected,
    })
}

/// Collects cards from per-index NVML readouts.
///
/// A per-index device-handle error skips that card. A readout whose memory
/// total is missing is also skipped; descriptive metadata errors degrade to
/// empty text through [`card_from_readout`]. The helper is pure so the skip
/// branches are testable without a driver.
fn collect_probe_cards<I>(readouts: I) -> Vec<GpuCard>
where
    I: IntoIterator<Item = (u32, Result<CardReadout, nvml_wrapper::error::NvmlError>)>,
{
    readouts
        .into_iter()
        .filter_map(|(index, readout)| card_from_readout(index, readout.ok()?))
        .collect()
}

/// Initializes NVML and reads the full card inventory.
///
/// # Errors
///
/// Returns a sentence naming the failed NVML call when initialization or
/// inventory cannot answer.
pub fn probe_nvml_inventory() -> Result<Vec<GpuCard>, String> {
    let nvml = nvml_wrapper::Nvml::init().map_err(|error| format!("NVML init: {error}"))?;
    probe_nvml(&nvml)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(
        index: u32,
        uuid: &str,
        total_gib: f64,
        display_active: Option<bool>,
        display_connected: Option<bool>,
    ) -> GpuCard {
        GpuCard {
            index,
            uuid: uuid.to_string(),
            pci_bus_id: format!("0000:{index:02x}:00.0"),
            name: "test-card".to_string(),
            total_gib,
            display_active,
            display_connected,
        }
    }

    /// The configured total wins before display state, largest size, UUID, and
    /// vector order. The matching card is smaller, has an active display, and
    /// has the worse UUID, so dropping the total preference selects the other
    /// card.
    #[test]
    fn selection_prefers_the_configured_total_match() {
        let cards = vec![
            card(0, "GPU-z", 60.0, Some(true), Some(true)),
            card(1, "GPU-a", 72.0, Some(false), Some(false)),
        ];
        let selected = select_gpu(&cards, 60.0, 2.0, 9);
        assert_eq!(
            selected.index, 0,
            "the configured total match wins over display, largest, UUID, and vector order"
        );
        assert_eq!(selected.uuid.as_deref(), Some("GPU-z"));
        assert!(!selected.fallback);
    }

    /// When totals match equally, the card with no active display wins. The
    /// display-active card has the better UUID, smaller index, and later vector
    /// position, so dropping the display preference picks it.
    #[test]
    fn selection_prefers_a_card_with_no_display() {
        let cards = vec![
            card(1, "GPU-z", 24.0, Some(false), Some(false)),
            card(0, "GPU-a", 24.0, Some(true), Some(false)),
        ];
        let selected = select_gpu(&cards, 99.0, 2.0, 9);
        assert_eq!(selected.index, 1, "the inactive display card wins");
        assert_eq!(selected.uuid.as_deref(), Some("GPU-z"));
    }

    /// A connected display flag also disqualifies a card. The connected card
    /// has the better UUID, smaller index, and later vector position, so
    /// dropping the connected-display preference picks it.
    #[test]
    fn selection_prefers_a_card_with_no_connected_display() {
        let cards = vec![
            card(1, "GPU-z", 24.0, Some(false), Some(false)),
            card(0, "GPU-a", 24.0, Some(false), Some(true)),
        ];
        let selected = select_gpu(&cards, 99.0, 2.0, 9);
        assert_eq!(selected.index, 1, "the unconnected display card wins");
        assert_eq!(selected.uuid.as_deref(), Some("GPU-z"));
    }

    /// When no card matches the configured total and display state ties, the
    /// largest card wins. The smaller card has the better UUID, smaller index,
    /// and later vector position, so dropping the largest-card preference picks
    /// it.
    #[test]
    fn selection_falls_back_to_the_largest_card() {
        let cards = vec![
            card(1, "GPU-z", 24.0, Some(false), Some(false)),
            card(0, "GPU-a", 12.0, Some(false), Some(false)),
        ];
        let selected = select_gpu(&cards, 99.0, 2.0, 9);
        assert_eq!(selected.index, 1, "the largest card wins");
        assert_eq!(selected.total_gib, Some(24.0));
        assert_eq!(selected.uuid.as_deref(), Some("GPU-z"));
    }

    /// A stable tie-break uses the UUID first and then the NVML index. The UUID
    /// winner has the worse index and earlier vector position; the index winner
    /// is ordered `[index 0, index 1]` with equal UUIDs.
    #[test]
    fn selection_ties_break_on_uuid_then_index() {
        let uuid_tie = vec![
            card(1, "GPU-a", 24.0, Some(false), Some(false)),
            card(0, "GPU-b", 24.0, Some(false), Some(false)),
        ];
        let selected = select_gpu(&uuid_tie, 99.0, 2.0, 9);
        assert_eq!(
            selected.index, 1,
            "the smaller UUID wins over the smaller index"
        );
        assert_eq!(
            selected.uuid.as_deref(),
            Some("GPU-a"),
            "the smaller UUID wins"
        );

        let index_tie = vec![
            card(0, "GPU-a", 24.0, Some(false), Some(false)),
            card(1, "GPU-a", 24.0, Some(false), Some(false)),
        ];
        let selected = select_gpu(&index_tie, 99.0, 2.0, 9);
        assert_eq!(
            selected.index, 0,
            "the smaller index wins when UUIDs compare equal"
        );
    }

    /// An empty inventory returns the legacy index and marks the fallback.
    #[test]
    fn selection_falls_back_when_inventory_is_empty() {
        let selected = select_gpu(&[], 72.0, 2.0, 4);
        assert_eq!(selected.index, 4, "the legacy device index is the fallback");
        assert!(selected.fallback, "the fallback is reportable");
        assert!(selected.uuid.is_none());
        assert!(selected.total_gib.is_none());
    }

    /// The CUDA visibility value uses a UUID on Unix when inventory has one.
    /// Windows always receives the physical index.
    #[test]
    fn cuda_visibility_prefers_uuid_only_when_allowed() {
        let selected = SelectedGpu::from_card(card(1, "GPU-1234", 72.0, Some(false), Some(false)));
        assert_eq!(
            cuda_visible_devices_value(&selected, true),
            "GPU-1234",
            "Unix keeps the stable UUID"
        );
        assert_eq!(
            cuda_visible_devices_value(&selected, false),
            "1",
            "Windows receives the physical index"
        );
        let index_only = SelectedGpu::from_index(2);
        assert_eq!(
            cuda_visible_devices_value(&index_only, true),
            "2",
            "a missing UUID falls back to the index"
        );
        let blank_uuid = SelectedGpu {
            uuid: Some("   ".to_string()),
            ..SelectedGpu::from_index(3)
        };
        assert_eq!(cuda_visible_devices_value(&blank_uuid, true), "3");
    }

    /// The harness-owned CUDA environment carries both the visibility value and
    /// the PCI bus order. Falsifier: drop the order entry and a numeric pin can
    /// select a different card than the witness sampled.
    #[test]
    fn cuda_pin_env_carries_the_visibility_and_pci_bus_order() {
        let selected = SelectedGpu::from_card(card(1, "GPU-1234", 72.0, Some(false), Some(false)));
        let env = cuda_pin_env(&selected);
        let expected_visible = if cfg!(unix) { "GPU-1234" } else { "1" };
        assert_eq!(
            env.get("CUDA_VISIBLE_DEVICES").map(String::as_str),
            Some(expected_visible)
        );
        assert_eq!(
            env.get("CUDA_DEVICE_ORDER").map(String::as_str),
            Some(CUDA_DEVICE_ORDER)
        );
        assert_eq!(CUDA_DEVICE_ORDER, "PCI_BUS_ID");
    }

    /// Partial NVML card metadata is best-effort: a missing memory total skips
    /// the card, while missing UUID/name/PCI metadata degrades to empty text.
    /// Falsifier: restore `?` on any descriptive field or memory total and this
    /// pin fails.
    #[test]
    fn card_readout_requires_total_and_degrades_descriptive_metadata() {
        let skipped = card_from_readout(
            0,
            CardReadout {
                name: Ok("skipped".to_string()),
                uuid: Ok("GPU-skip".to_string()),
                pci_bus_id: Ok("0000:01:00.0".to_string()),
                total_bytes: Err(nvml_wrapper::error::NvmlError::NotSupported),
                display_active: Some(false),
                display_connected: Some(false),
            },
        );
        assert!(
            skipped.is_none(),
            "a card whose memory total cannot be read must be skipped"
        );

        let degraded = card_from_readout(
            1,
            CardReadout {
                name: Err(nvml_wrapper::error::NvmlError::NotSupported),
                uuid: Err(nvml_wrapper::error::NvmlError::NotSupported),
                pci_bus_id: Err(nvml_wrapper::error::NvmlError::NotSupported),
                total_bytes: Ok(72 * 1024 * 1024 * 1024),
                display_active: Some(false),
                display_connected: None,
            },
        )
        .expect("degraded descriptive metadata still yields a card");
        assert_eq!(degraded.index, 1);
        assert_eq!(degraded.total_gib, 72.0);
        assert_eq!(degraded.name, "");
        assert_eq!(degraded.uuid, "");
        assert_eq!(degraded.pci_bus_id, "");
        assert_eq!(degraded.display_active, Some(false));
        assert_eq!(degraded.display_connected, None);
    }

    /// The probe collection skips a card whose device handle fails and a card
    /// whose memory total fails, while keeping a healthy card for selection.
    /// Falsifier: remove the handle-error skip or make the error fatal and the
    /// healthy card disappears or the assertion fails.
    #[test]
    fn probe_readout_collection_skips_device_handle_errors_and_keeps_valid_cards() {
        let readouts = vec![
            (0, Err(nvml_wrapper::error::NvmlError::NotSupported)),
            (
                1,
                Ok(CardReadout {
                    name: Err(nvml_wrapper::error::NvmlError::NotSupported),
                    uuid: Ok("GPU-healthy".to_string()),
                    pci_bus_id: Err(nvml_wrapper::error::NvmlError::NotSupported),
                    total_bytes: Ok(72 * 1024 * 1024 * 1024),
                    display_active: Some(false),
                    display_connected: Some(false),
                }),
            ),
            (
                2,
                Ok(CardReadout {
                    name: Ok("memory-error".to_string()),
                    uuid: Ok("GPU-memory-error".to_string()),
                    pci_bus_id: Ok("0000:03:00.0".to_string()),
                    total_bytes: Err(nvml_wrapper::error::NvmlError::NotSupported),
                    display_active: Some(false),
                    display_connected: Some(false),
                }),
            ),
        ];
        let cards = collect_probe_cards(readouts);
        assert_eq!(
            cards.len(),
            1,
            "the handle-error card and memory-error card are skipped, while the healthy card remains"
        );
        assert_eq!(cards[0].index, 1);
        assert_eq!(cards[0].uuid, "GPU-healthy");
        assert_eq!(cards[0].name, "");
        assert_eq!(cards[0].pci_bus_id, "");
        assert_eq!(cards[0].total_gib, 72.0);
        let selected = select_gpu(&cards, 72.0, 2.0, 9);
        assert_eq!(selected.index, 1, "selection keeps the healthy card");
        assert!(
            !selected.fallback,
            "a skipped sibling card does not trigger the legacy fallback"
        );
    }

    /// The production probe consumes an inventory source through the same
    /// device-count and handle-acquisition seam. Card 0 fails handle
    /// acquisition, card 2 fails memory-total read, and card 1 stays healthy.
    /// Falsifier: propagate the handle error or drop the skip and this test
    /// fails because card 1 is lost or selection falls back.
    #[test]
    fn probe_inventory_source_skips_handle_errors_and_keeps_valid_cards() {
        enum FakeCard {
            HandleError,
            Healthy,
            MemoryError,
        }
        struct FakeInventory {
            count: u32,
            cards: Vec<FakeCard>,
        }
        impl InventorySource for FakeInventory {
            fn device_count(&self) -> Result<u32, nvml_wrapper::error::NvmlError> {
                Ok(self.count)
            }

            fn card_readout(
                &self,
                index: u32,
            ) -> Result<CardReadout, nvml_wrapper::error::NvmlError> {
                match self.cards.get(index as usize) {
                    Some(FakeCard::HandleError) => {
                        Err(nvml_wrapper::error::NvmlError::NotSupported)
                    }
                    Some(FakeCard::Healthy) => Ok(CardReadout {
                        name: Err(nvml_wrapper::error::NvmlError::NotSupported),
                        uuid: Ok("GPU-healthy".to_string()),
                        pci_bus_id: Err(nvml_wrapper::error::NvmlError::NotSupported),
                        total_bytes: Ok(72 * 1024 * 1024 * 1024),
                        display_active: Some(false),
                        display_connected: Some(false),
                    }),
                    Some(FakeCard::MemoryError) => Ok(CardReadout {
                        name: Ok("memory-error".to_string()),
                        uuid: Ok("GPU-memory-error".to_string()),
                        pci_bus_id: Ok("0000:03:00.0".to_string()),
                        total_bytes: Err(nvml_wrapper::error::NvmlError::NotSupported),
                        display_active: Some(false),
                        display_connected: Some(false),
                    }),
                    None => Err(nvml_wrapper::error::NvmlError::InvalidArg),
                }
            }
        }

        let source = FakeInventory {
            count: 3,
            cards: vec![
                FakeCard::HandleError,
                FakeCard::Healthy,
                FakeCard::MemoryError,
            ],
        };
        let cards = probe_inventory(&source).expect("the fake inventory answers");
        assert_eq!(
            cards.len(),
            1,
            "card 0 handle error and card 2 memory error skip; card 1 remains"
        );
        assert_eq!(cards[0].index, 1);
        assert_eq!(cards[0].uuid, "GPU-healthy");
        assert_eq!(cards[0].name, "");
        assert_eq!(cards[0].pci_bus_id, "");
        assert_eq!(cards[0].total_gib, 72.0);
        assert!(
            cards.iter().all(|card| card.index == 1),
            "the failing handle card is skipped"
        );
        let selected = select_gpu(&cards, 72.0, 2.0, 9);
        assert_eq!(selected.index, 1, "selection keeps the healthy card");
        assert!(
            !selected.fallback,
            "a skipped sibling card does not trigger the legacy fallback"
        );
    }

    /// Row placement keeps the environment pin for absent or zero keys, keeps
    /// all cards visible for a matching nonzero index, and refuses a mismatch
    /// by key name.
    #[test]
    fn row_placement_pins_zero_and_refuses_a_disagreeing_nonzero_index() {
        let absent = BTreeMap::new();
        assert_eq!(
            row_placement("strata", &absent, 1).expect("absent key uses the env pin"),
            RowPlacement::PinViaEnv
        );
        let zero = BTreeMap::from([("strata_gpu".to_string(), "0".to_string())]);
        assert_eq!(
            row_placement("strata", &zero, 1).expect("zero uses the env pin"),
            RowPlacement::PinViaEnv
        );
        let matching = BTreeMap::from([("strata_gpu".to_string(), "1".to_string())]);
        assert_eq!(
            row_placement("strata", &matching, 1).expect("matching nonzero keeps cards visible"),
            RowPlacement::KeepVisible
        );
        let disagreeing = BTreeMap::from([("strata_gpu".to_string(), "2".to_string())]);
        let reason = row_placement("strata", &disagreeing, 1)
            .expect_err("a disagreeing nonzero index refuses by name");
        assert!(reason.contains("strata_gpu"), "{reason}");
        assert!(reason.contains("selected GPU index 1"), "{reason}");

        let xolotl = BTreeMap::from([("xolotl_gpu".to_string(), "3".to_string())]);
        let reason = row_placement("xolotl", &xolotl, 1)
            .expect_err("a disagreeing xolotl_gpu refuses by name");
        assert!(reason.contains("xolotl_gpu"), "{reason}");
        let matching_xolotl = BTreeMap::from([("xolotl_gpu".to_string(), "1".to_string())]);
        assert_eq!(
            row_placement("xolotl", &matching_xolotl, 1)
                .expect("matching nonzero xolotl index keeps cards visible"),
            RowPlacement::KeepVisible
        );
        assert_eq!(
            row_placement("mock", &disagreeing, 1).expect("other engines always use the env pin"),
            RowPlacement::PinViaEnv
        );
    }

    /// The operator-facing card label names the model and NVML index, matching
    /// the control page; an unresolved or id-shaped mock falls back to the id.
    #[test]
    fn card_labels_use_index_and_short_model_name() {
        let pro = SelectedGpu::from_card(GpuCard {
            index: 1,
            uuid: "GPU-pro".to_string(),
            pci_bus_id: "00000000:03:00.0".to_string(),
            name: "NVIDIA RTX PRO 5000 72GB Blackwell".to_string(),
            total_gib: 72.0,
            display_active: Some(false),
            display_connected: Some(false),
        });
        assert_eq!(card_label("GPU-pro", Some(&pro)), "GPU1-RTX-5000-PRO");

        let display = SelectedGpu::from_card(GpuCard {
            index: 0,
            uuid: "GPU-display".to_string(),
            pci_bus_id: "00000000:01:00.0".to_string(),
            name: "NVIDIA GeForce RTX 5070 Ti".to_string(),
            total_gib: 16.0,
            display_active: Some(true),
            display_connected: Some(true),
        });
        assert_eq!(
            card_label("GPU-display", Some(&display)),
            "GPU0-RTX-5070-TI"
        );

        assert_eq!(card_label("GPU-missing", None), "GPU-missing");
        let mock = SelectedGpu::from_card(GpuCard {
            index: 0,
            uuid: "GPU-a".to_string(),
            pci_bus_id: "0000:01:00.0".to_string(),
            name: "GPU-a".to_string(),
            total_gib: 16.0,
            display_active: Some(false),
            display_connected: Some(false),
        });
        assert_eq!(card_label("GPU-a", Some(&mock)), "GPU-a");
    }
}
