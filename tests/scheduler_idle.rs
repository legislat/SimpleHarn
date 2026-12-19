//! Idle-timeout tests: a category with `idle_timeout_s > 0`
//! unloads unused occupants on the actor's sweep; 0 disables; the in-flight-job
//! guard keeps the sweep off swapping slots; and WORK's never-idle default holds.

mod mock_runtime;
mod port_plan;

use mock_runtime::MockRuntime;
use port_plan::reserve_engine_plan;
use simpleharn::budget::LedgerOnlyWitness;
use simpleharn::config::{AppConfig, CategoryId};
use simpleharn::engine::mock::MockAdapter;
use simpleharn::engine::{EngineAdapter, EngineRuntime};
use simpleharn::scheduler::{JobKind, Scheduler, SchedulerHandle};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn harness(mut config: AppConfig) -> SchedulerHandle {
    reserve_engine_plan(&mut config);
    let runtime = MockRuntime::new();
    let mut adapters: BTreeMap<String, Arc<dyn EngineAdapter>> = BTreeMap::new();
    adapters.insert("mock".to_string(), Arc::new(MockAdapter));
    // The suite used to register ONLY the instant adapter, so no
    // test here could ever have a job in flight — the sweep's `slot.job.is_none()`
    // guard was untested anywhere. `mock-slow` gives a 2.5 s readiness window to
    // collide with the 2 s tick.
    adapters.insert("mock-slow".to_string(), Arc::new(MockAdapter));
    let dir = simpleharn::testutil::temp_dir("idle");
    for (name, category, engine) in [
        ("idle-me", CategoryId::Rp, "mock"),
        ("stayer", CategoryId::Work, "mock"),
        ("slow-me", CategoryId::Rp, "mock-slow"),
    ] {
        std::fs::write(
            dir.join(format!("{name}.yaml")),
            format!("name: {name}\nengine: {engine}\ncategory: {category}\nvram_gb: 4\n"),
        )
        .expect("model yaml");
    }
    Scheduler::start(
        config,
        dir,
        adapters,
        Arc::new(runtime) as Arc<dyn EngineRuntime>,
        Arc::new(LedgerOnlyWitness),
    )
}

fn config(rp_idle_s: u64) -> AppConfig {
    // Generous readiness deadline: this suite runs in parallel with every other
    // test binary; a 5 s probe deadline flakes under load (flake policy: widen,
    // never game).
    let mut cfg = AppConfig {
        load_timeout_s: 30,
        ..AppConfig::default()
    };
    cfg.category_mut(CategoryId::Rp)
        .expect("default config has RP")
        .idle_timeout_s = rp_idle_s;
    cfg
}

async fn wait_until(
    handle: &SchedulerHandle,
    secs: u64,
    cond: impl Fn(&simpleharn::scheduler::SchedulerStatus) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        let status = handle.status().await.expect("actor alive");
        if cond(&status) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "condition not met within {secs}s; last status: {status:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn idle_category_unloads_after_the_threshold() {
    // The WORK `stayer` fixture existed but no test loaded it, so
    // the documented "WORK never idles out" guarantee (and WORK's `0`
    // default) had no test anywhere — it is a DEFAULT, not a rule: nothing
    // validates WORK's timeout, so the behavioural proof is here. The sweep must
    // take only the opted-in RP occupant and leave the actively-listed WORK model
    // installed while RP empties.
    let handle = harness(config(1)); // RP idles out after 1 s; WORK stays at 0
    handle
        .swap("stayer", CategoryId::Work)
        .await
        .expect("WORK loads");
    handle.swap("idle-me", CategoryId::Rp).await.expect("loads");
    wait_until(&handle, 8, |status| {
        status
            .slots
            .iter()
            .filter(|slot| slot.category == CategoryId::Rp)
            .all(|slot| slot.model.is_none())
    })
    .await;
    let status = handle.status().await.expect("actor alive");
    let unload_job = status
        .jobs
        .iter()
        .find(|job| job.outcome.as_deref() == Some("idle timeout"))
        .expect("idle unload recorded");
    assert_eq!(unload_job.model, "idle-me");
    assert_eq!(
        unload_job.kind,
        JobKind::Unload,
        "the sweep records an unload row"
    );
    assert_eq!(
        status
            .slots
            .iter()
            .find(|slot| slot.category == CategoryId::Work)
            .and_then(|slot| slot.model.as_deref()),
        Some("stayer"),
        "WORK never idles out: the sweep took only the category that opted in"
    );
    assert!(
        !status
            .jobs
            .iter()
            .any(|job| job.model == "stayer" && job.kind == JobKind::Unload),
        "the WORK occupant was never even queued for an idle unload"
    );
}

#[tokio::test]
async fn zero_threshold_disables_the_sweep() {
    let handle = harness(config(0)); // RP never idles
    handle.swap("idle-me", CategoryId::Rp).await.expect("loads");
    // Well past two sweep ticks: the occupant must still be there.
    tokio::time::sleep(Duration::from_secs(5)).await;
    let status = handle.status().await.expect("actor alive");
    assert!(
        status
            .slots
            .iter()
            .any(|slot| slot.model.as_deref() == Some("idle-me")),
        "idle_timeout_s = 0 must disable the sweep"
    );
}

#[tokio::test]
async fn activity_resets_the_idle_clock() {
    let handle = harness(config(3)); // RP idles after 3 s of silence
    handle.swap("idle-me", CategoryId::Rp).await.expect("loads");
    // Keep touching through the would-be idle window; the occupant must survive.
    for _ in 0..4 {
        handle.touch("idle-me");
        tokio::time::sleep(Duration::from_millis(1200)).await;
    }
    let status = handle.status().await.expect("actor alive");
    assert!(
        status
            .slots
            .iter()
            .any(|slot| slot.model.as_deref() == Some("idle-me")),
        "activity must reset the idle clock"
    );
}

#[tokio::test]
async fn all_four_categories_boot_with_the_never_idle_default() {
    // The canary half: "WORK never idles out" is a DEFAULT, not a
    // validated rule — grep `src/` and nothing pins any category's `idle_timeout_s`
    // to 0. Flip a default (WORK to 600, say) and the operator's actively-used
    // model silently unloads mid-session with an otherwise-green suite; this row
    // fails on the spot, naming the drifted category.
    let cfg = AppConfig::default();
    assert_eq!(cfg.categories.len(), 4, "the four shipped categories");
    for cat in &cfg.categories {
        assert_eq!(
            cat.idle_timeout_s, 0,
            "category {} boots never-idle; a nonzero default would silently unload \
             the operator's active models (the behavioural pin for WORK is \
             idle_category_unloads_after_the_threshold)",
            cat.id
        );
    }
}

#[tokio::test]
async fn a_runtime_threshold_change_applies_without_a_restart() {
    // The page's per-category auto-unload control sends a landed threshold to
    // the live actor. A category that boots never-idle must idle out after the
    // operator turns it on, and an operator turn-off must stop the sweep again —
    // both on the very next tick, with no reload and no restart.
    let handle = harness(config(0)); // RP boots never-idle
    handle.swap("idle-me", CategoryId::Rp).await.expect("loads");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let status = handle.status().await.expect("actor alive");
    assert!(
        status
            .slots
            .iter()
            .any(|slot| slot.category == CategoryId::Rp && slot.model.as_deref() == Some("idle-me")),
        "a 0 threshold must stay quiet past every sweep tick"
    );

    handle
        .set_idle_timeout(CategoryId::Rp, 1)
        .await
        .expect("the actor applies a runtime threshold");
    wait_until(&handle, 10, |status| {
        status
            .slots
            .iter()
            .filter(|slot| slot.category == CategoryId::Rp)
            .all(|slot| slot.model.is_none())
            && status.jobs.iter().any(|job| {
                job.kind == JobKind::Unload
                    && job.model == "idle-me"
                    && job.outcome.as_deref() == Some("idle timeout")
            })
    })
    .await;

    // Turn it back off: a fresh occupant must survive the same idle window.
    handle
        .set_idle_timeout(CategoryId::Rp, 0)
        .await
        .expect("the actor accepts 0");
    handle
        .swap("idle-me", CategoryId::Rp)
        .await
        .expect("reloads");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let status = handle.status().await.expect("actor alive");
    assert!(
        status
            .slots
            .iter()
            .any(|slot| slot.category == CategoryId::Rp && slot.model.as_deref() == Some("idle-me")),
        "a runtime 0 threshold must stop the sweep without a restart"
    );
}

#[tokio::test]
async fn an_in_flight_request_keeps_the_occupant_past_the_threshold() {
    // The page's timed unload counts idleness, not time since request start: a
    // lease open across the threshold keeps the occupant, and the lease's end
    // restarts the clock, so the model then unloads after a fresh threshold.
    let handle = harness(config(1)); // RP idles after 1 s
    handle.swap("idle-me", CategoryId::Rp).await.expect("loads");
    let lease = handle.request_lease("idle-me");
    tokio::time::sleep(Duration::from_secs(3)).await;
    let status = handle.status().await.expect("actor alive");
    assert!(
        status.slots.iter().any(|slot| {
            slot.category == CategoryId::Rp && slot.model.as_deref() == Some("idle-me")
        }),
        "a live request is activity: the sweep may not unload mid-request"
    );
    assert!(
        !status
            .jobs
            .iter()
            .any(|job| job.kind == JobKind::Unload && job.model == "idle-me"),
        "no unload may arm while the lease is open: {:?}",
        status.jobs
    );
    drop(lease);
    wait_until(&handle, 10, |status| {
        status
            .slots
            .iter()
            .filter(|slot| slot.category == CategoryId::Rp)
            .all(|slot| slot.model.is_none())
    })
    .await;
}

#[tokio::test]
async fn a_slot_with_a_job_in_flight_survives_the_idle_sweep() {
    // The sweep's `slot.job.is_none()` filter is what stops a 2 s
    // tick from starting an unload on a slot mid-Spawn/Ready/Install. Nothing in
    // the repo combined a nonzero `idle_timeout_s` with an in-flight job (this file
    // registered only instant engines, so it never could). Here RP idles at 1 s and
    // a 2.5 s-readiness load straddles the tick: the occupant AND its job must
    // survive every tick that lands mid-swap, then idle out normally after it is
    // serving and untouched. An inverted filter unloads the slot under the live
    // swap — the load never completes, or completes onto a slot the sweep cleared —
    // and one of the two assertions below trips.
    let handle = harness(config(1)); // RP idles after 1 s of silence
    let client = handle.clone();
    let loading = tokio::spawn(async move { client.swap("slow-me", CategoryId::Rp).await });

    // The load must actually be in flight when a sweep tick fires: assert the
    // premise instead of hoping the timing works.
    wait_until(&handle, 5, |status| {
        status
            .slots
            .iter()
            .any(|slot| slot.category == CategoryId::Rp && slot.loading_job.is_some())
    })
    .await;
    // Hold the premise across the first tick (IDLE_TICK is 2 s; the readiness
    // window is 2.5 s): poll while the job is still in flight and demand the
    // occupant not appear AND the job not disappear.
    let premise_deadline = Instant::now() + Duration::from_millis(2_300);
    while Instant::now() < premise_deadline {
        let status = handle.status().await.expect("actor alive");
        let rp = status
            .slots
            .iter()
            .find(|slot| slot.category == CategoryId::Rp)
            .expect("RP slot");
        assert!(
            rp.loading_job.is_some(),
            "the sweep must not cancel or unload the in-flight swap: {rp:?}"
        );
        assert!(
            rp.model.is_none(),
            "the sweep must not install or replace anything mid-swap: {rp:?}"
        );
        assert!(
            !status
                .jobs
                .iter()
                .any(|j| j.kind == JobKind::Unload && j.model == "slow-me"),
            "no unload row may exist for a slot with a live job: {:?}",
            status.jobs
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // The load then completes on its own…
    let reply = tokio::time::timeout(Duration::from_secs(15), loading)
        .await
        .expect("the load must answer")
        .expect("no panic");
    assert!(
        reply.is_ok(),
        "the swapped-under-way load still completes: {reply:?}"
    );
    let status = handle.status().await.expect("actor alive");
    assert_eq!(
        status
            .slots
            .iter()
            .find(|slot| slot.category == CategoryId::Rp)
            .and_then(|slot| slot.model.as_deref()),
        Some("slow-me"),
        "the occupant survived the mid-swap ticks"
    );

    // …and only THEN ages out under the 1 s threshold (touched at load; the sweep
    // runs every 2 s). This half rules out the opposite cheat: a sweep broken so
    // thoroughly that it never fires at all would pass the guard checks above.
    wait_until(&handle, 15, |status| {
        status
            .slots
            .iter()
            .all(|slot| slot.category != CategoryId::Rp || slot.model.is_none())
            && status.jobs.iter().any(|job| {
                job.kind == JobKind::Unload
                    && job.model == "slow-me"
                    && job.outcome.as_deref() == Some("idle timeout")
            })
    })
    .await;
}
