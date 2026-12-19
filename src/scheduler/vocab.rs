//! Scheduler vocabulary: commands, job ids, and the swap state machine graph.

use crate::config::CategoryId;
use serde::Serialize;

/// Identity of one swap job, observable at `GET /har/jobs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
pub struct JobId(pub u64);

impl std::fmt::Display for JobId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "job-{}", self.0)
    }
}

/// Commands into the scheduler actor. A dropped waiter (client disconnect)
/// drops the oneshot, never the in-flight work.
///
/// Register/unregister (externals display list) are v0-deferred.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Load `model` into `category`; same-slot policy is supersede, queue is FIFO
    /// otherwise.
    Swap { model: String, category: CategoryId },
    /// Kill the occupant of `model`'s slot (dead engine) and load it fresh —
    /// the crash-retry primitive: reap + reload in one command.
    /// `port` is the engine port the caller's forward refused to connect on:
    /// the identity of the corpse it witnessed. A `Restart` naming a
    /// port the slot no longer serves describes a crash a previous retry already
    /// recovered, and the actor must answer it against the live successor rather
    /// than reap it.
    Restart {
        model: String,
        category: CategoryId,
        port: u16,
    },
    /// Terminalize a resident the proxy witnessed dead: the forward
    /// refused a SECOND connection on `port` — after the `Restart` reload had
    /// already installed a successor — so nobody can reach that engine any
    /// more. The actor arms the standard confirmed-release path on the slot
    /// matching `model` + `category` + the occupant's own `port` and no live
    /// job: the corpse is reaped under its own ticket, the slot frees on the
    /// driver-confirmed release, and the owning load row terminalizes at the
    /// same commit point. A report naming a port the slot no longer
    /// serves, or a slot a live job owns, moves nothing: the successor and the
    /// in-flight job are not this death, and no other resident is ever
    /// touched. The reply reports what the command actually armed, like every
    /// unload-class command.
    ReportDeadEngine {
        model: String,
        category: CategoryId,
        port: u16,
    },
    /// Cooperative cancel: observed inside the current step, then cleanup completes
    /// (never a dropped task).
    Cancel { job: JobId },
    /// Unload every occupant of a category; a loading slot in it is cancelled
    /// first and unloaded when that cancel terminalizes (unload
    /// during load = cancel, cleanup completes — never cancel
    /// *or* unload, always both).
    Unload { category: CategoryId },
    /// Unload one model's slot; a loading swap for it is cancelled, and
    /// whatever the cancel leaves installed is unloaded after it.
    UnloadModel { model: String },
    /// Unload every occupied slot across all categories (the tray's
    /// Unload All); loading jobs are cancelled and their slots unloaded after them.
    UnloadAll,
    /// Re-scan `ModelConf` (hot reload).
    Reload,
    /// Apply one category's idle-unload threshold at runtime: the page's
    /// auto-unload control. The handler persists the value to the boot config
    /// first and sends this only after the bytes landed; the sweep honors it on
    /// the next tick. `seconds` 0 disables the category's idle unload.
    SetIdleTimeout { category: CategoryId, seconds: u64 },
}

/// Swap lifecycle states (the LOCKED graph).
///
/// `Dispose -> Spawn` is a *confirmation gate*, not a delay: the edge is legal only
/// once release is proven (G12); the spawn fires immediately on that event. A release
/// that cannot be proven inside `release_timeout_s` takes `Failed -> Reap` and refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum SwapState {
    /// No job on the slot.
    Idle,
    /// Budget gate against the card's own reading (as amended 2026-10-26).
    Admit,
    /// Admission refused; terminal until the slot returns to `Idle`.
    AdmitFail,
    /// Victims selected and being released, one at a time with re-settle.
    Quiesce,
    /// Waiting for release confirmation of the previous occupant (§0.3).
    Dispose,
    /// Engine process/container starting.
    Spawn,
    /// Readiness probing (`Ready | NotYet | Failed`).
    Ready,
    /// Installing the occupant into the slot table.
    Install,
    /// Occupant installed and serving; terminal-success for the job.
    Serving,
    /// Any step failed; cleanup pending. Every exit sets exactly one of
    /// {slot installed, last_error + reaped} — never neither.
    Failed,
    /// Killing what this job spawned; then `Idle`.
    Reap,
    /// Cancel observed; finish the current step, then `Reap`.
    CancelRequested,
}

impl SwapState {
    /// Whether a job parked here has GiB committed to it that the card cannot have
    /// accounted for yet — its engine is admitted but not installed. The admission
    /// gate debits exactly this set and the page's "booked" figure reports it, so the
    /// predicate lives once, next to the graph it describes (review, 2026-10-26: two
    /// copies of this list drifted within the same commit).
    #[must_use]
    pub fn reserves_vram(self) -> bool {
        matches!(
            self,
            Self::Admit | Self::Quiesce | Self::Dispose | Self::Spawn | Self::Ready | Self::Install
        )
    }
}

/// Whether the `from -> to` edge exists in the swap lifecycle graph.
///
/// Rules encoded:
/// - the happy path `Idle -> Admit -> Quiesce -> Dispose -> Spawn -> Ready -> Install
///   -> Serving` with no skips (a swap may never jump straight to `Spawn` — that is
///   how double spawns happened);
/// - every working step may fail into `Failed` (the exit funnel);
/// - any non-idle state may observe `CancelRequested`, and cancel always ends in
///   `Reap`, never in `Spawn`;
/// - `AdmitFail`, `Failed`, and `Reap` return the slot to `Idle`;
/// - the gate may also park instead of refusing (operator rulings): a
///   load short only on waitable sources —
///   another load's paper booking and/or a release already in progress —
///   returns `Admit -> Idle` as a parked row (it lives in `pending`, books
///   nothing, answers nothing) and re-enters through the ordinary
///   `Idle -> Admit` edge when a booking clears or a release terminalizes.
///   The blocker gate — every named blocker must be a releasing resident —
///   is release-park only; the booking park keeps its original rule. The
///   card ladder only: RAM park behaviour is deferred, so the RAM gate
///   keeps refusing.
pub fn transition_allowed(from: SwapState, to: SwapState) -> bool {
    use SwapState::*;
    let happy_or_fail = matches!(
        (from, to),
        (Idle, Admit)
            | (Admit, Quiesce)
            | (Admit, AdmitFail)
            | (AdmitFail, Idle)
            // Gate-short park (operator rulings): a
            // deficit covered only by waitable sources — in-flight bookings
            // (the booking-park rule) and/or a release already in progress,
            // where the release park additionally requires every named blocker
            // to be a releasing resident — waits in `pending` instead of
            // terminalizing; the row never spawned and owes no reap, so the
            // return to `Idle` needs no `Reap` leg (same shape as a queued
            // row). The card ladder only; RAM parking is deferred.
            | (Admit, Idle)
            | (Quiesce, Dispose)
            | (Quiesce, Failed)
            | (Dispose, Spawn)
            | (Dispose, Failed)
            | (Spawn, Ready)
            | (Spawn, Failed)
            | (Ready, Install)
            | (Ready, Failed)
            | (Install, Serving)
            | (Install, Failed)
            | (Failed, Reap)
            | (Reap, Idle)
            | (CancelRequested, Reap)
            // Unload jobs (unload amendment): a deliberate unload ends with its
            // release confirmed in Dispose and teardown complete in Reap — the one
            // edge the swap graph shares with unload.
            | (Dispose, Reap)
    );
    let cancel =
        to == CancelRequested && !matches!(from, Idle | CancelRequested | Reap | AdmitFail);
    happy_or_fail || cancel
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_path_walks_every_edge_in_order() {
        use SwapState::*;
        let path = [
            Idle, Admit, Quiesce, Dispose, Spawn, Ready, Install, Serving,
        ];
        for pair in path.windows(2) {
            assert!(
                transition_allowed(pair[0], pair[1]),
                "edge {:?} -> {:?} must be legal",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn no_skip_to_spawn_or_serving() {
        use SwapState::*;
        // Skipping quiesce/dispose is how double spawns happened.
        assert!(!transition_allowed(Idle, Spawn));
        assert!(!transition_allowed(Admit, Spawn));
        assert!(!transition_allowed(Idle, Serving));
        assert!(!transition_allowed(Ready, Serving));
    }

    #[test]
    fn every_working_step_may_fail_into_the_funnel() {
        use SwapState::*;
        // Admission refuses have their own terminal (AdmitFail), not Failed.
        assert!(transition_allowed(Admit, AdmitFail));
        for from in [Quiesce, Dispose, Spawn, Ready, Install] {
            assert!(
                transition_allowed(from, Failed),
                "{from:?} -> Failed must be legal"
            );
            assert!(transition_allowed(Failed, Reap));
            assert!(transition_allowed(Reap, Idle));
        }
    }

    #[test]
    fn cancel_is_observable_from_any_active_state_and_never_spawns() {
        use SwapState::*;
        for from in [Admit, Quiesce, Dispose, Spawn, Ready, Install, Serving] {
            assert!(
                transition_allowed(from, CancelRequested),
                "{from:?} cancel must be legal"
            );
        }
        assert!(!transition_allowed(Idle, CancelRequested));
        assert!(!transition_allowed(CancelRequested, Spawn));
        assert!(transition_allowed(CancelRequested, Reap));
    }

    #[test]
    fn admission_refusal_is_a_terminal_of_its_own() {
        use SwapState::*;
        assert!(transition_allowed(Admit, AdmitFail));
        assert!(transition_allowed(AdmitFail, Idle));
        assert!(!transition_allowed(AdmitFail, Spawn));
    }

    #[test]
    fn job_ids_display_stably() {
        assert_eq!(JobId(7).to_string(), "job-7");
    }

    #[test]
    fn unload_completes_dispose_to_reap_to_idle() {
        use SwapState::*;
        assert!(transition_allowed(Dispose, Reap));
        assert!(transition_allowed(Reap, Idle));
    }
}
