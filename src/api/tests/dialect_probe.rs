use super::*;
use crate::engine::ninfer::{FakeProbe, NinferDialectCache};
use std::sync::atomic::AtomicBool;

/// A live actor with a scripted engine, a seeded ninfer row, and a
/// capacity-dialect cache the caller supplies (here, one whose probe always
/// fails). Mirrors `scripted_live_state` but wires `with_dialect_cache`, so the
/// load boundary probes the cache the test controls.
fn state_with_dialects(
    config: AppConfig,
    rows: &[(&str, &str)],
    dialects: Arc<NinferDialectCache>,
) -> (Arc<ApiState>, Arc<ScriptedEngine>) {
    let dir = crate::testutil::temp_dir("api-dialect");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("catalog dir");
    for (name, body) in rows {
        std::fs::write(dir.join(format!("{name}.yaml")), *body).expect("seed row");
    }
    let runtime = Arc::new(ScriptedEngine {
        probe_ready: AtomicBool::new(true),
        ..Default::default()
    });
    let mut adapters: BTreeMap<String, Arc<dyn crate::engine::EngineAdapter>> = BTreeMap::new();
    adapters.insert(
        "mock".to_string(),
        Arc::new(crate::engine::mock::MockAdapter) as Arc<dyn crate::engine::EngineAdapter>,
    );
    // The ninfer engine must be installed or the scan drops its row as an
    // unavailable engine. The boundary refuses before the swap, so this adapter
    // is never reached and the scripted runtime still records zero spawns.
    adapters.insert(
        "ninfer".to_string(),
        Arc::new(crate::engine::ninfer::NinferAdapter::new("Ubuntu", "ops"))
            as Arc<dyn crate::engine::EngineAdapter>,
    );
    let scheduler = crate::scheduler::Scheduler::start(
        config.clone(),
        dir,
        adapters,
        Arc::clone(&runtime) as Arc<dyn crate::engine::EngineRuntime>,
        Arc::new(crate::budget::LedgerOnlyWitness),
    );
    let api = Arc::new(
        ApiState::new(
            config,
            scheduler,
            crate::listeners::ListenerRegistry::new(),
            Arc::new(crate::budget::LedgerOnlyWitness),
            BootTimings::default(),
        )
        .with_dialect_cache(dialects),
    );
    (api, runtime)
}

/// A probe failure at the load boundary refuses before the scheduler swap. With
/// a cache whose probe cannot identify the image, `/har/load` answers the
/// boundary's named refusal, the job ledger stays empty, and the scripted
/// engine never spawns: the load is refused, and it costs no eviction and no
/// engine start. Falsifier: make `ensure_dialect` fall back to a guessed
/// dialect (or move it after the swap) and the swap runs, a job appears, and a
/// scripted engine spawns — the exact defect the boundary must prevent.
///
/// Observation limit, stated honestly: the `/har/load` wire body collapses an
/// `Upstream` failure to a generic message (the probe's OS detail stays in the
/// harness log by the error-envelope rule), so the image name is not on the
/// wire. This pin therefore asserts the named refusal directly through the very
/// function the handler calls (`ApiState::ensure_dialect`, whose `Err` reason
/// names the image), and asserts the refusal class on the wire plus the absence
/// of a swap. It does not observe the scheduler's eviction decision: the
/// scripted runtime records spawns and the job ledger records swaps, which is
/// what proves "before the swap", and the scheduler's internal eviction book
/// stays unobserved.
#[tokio::test]
async fn a_probe_failure_at_the_load_boundary_refuses_before_the_swap() {
    let config = AppConfig {
        wsl_user: Some("ops".to_string()),
        ..aux_config_on_reserved_ports(1, 120)
    };
    let (api, runtime) = state_with_dialects(
        config,
        &[(
            "nd-model",
            "name: nd-model\nengine: ninfer\ncategory: aux\nvram_gb: 3\nninfer_image: ninfer:local\nninfer_container: nd-box\n",
        )],
        // An empty fake table: every image-ID inspect fails, so the probe
        // cannot determine the dialect for any image.
        Arc::new(NinferDialectCache::with_fake_probe(Arc::new(
            FakeProbe::default(),
        ))),
    );

    // The named refusal: the boundary function the handler calls reports the
    // image it could not probe. The actor's initial catalog scan lands after
    // `Scheduler::start` returns, so poll the catalog for the seeded row before
    // probing it (the same catalog the `/har/load` handler resolves against).
    let mut entry = None;
    for _ in 0..200 {
        let catalog = api.catalog().await.expect("catalog");
        if let Some(found) = catalog.iter().find(|e| e.name == "nd-model") {
            entry = Some(found.clone());
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let entry = entry.expect("the ninfer row is in the catalog");
    match api.ensure_dialect(&entry).await {
        Err(ApiError::Upstream { reason }) => {
            assert!(reason.contains("ninfer:local"), "named refusal: {reason}");
        }
        other => panic!("expected an Upstream refusal naming the image, got {other:?}"),
    }

    // Over the wire: the load is refused as an upstream failure (502), not a
    // success and not an unrelated class.
    let (status, body) = post_control(&api, "/har/load", json!({ "model": "nd-model" })).await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{body}");
    assert_eq!(body["code"], json!("upstream"), "{body}");

    // No swap was recorded: the job ledger stayed empty and no engine spawned.
    let (status, jobs) = get_control(&api, "/har/jobs").await;
    assert_eq!(status, StatusCode::OK, "{jobs}");
    let jobs = jobs["jobs"].as_array().expect("jobs array");
    assert!(
        jobs.is_empty(),
        "a refused load must record no job: {jobs:?}"
    );
    assert_eq!(
        runtime.spawn_count(),
        0,
        "a refused load must start no engine"
    );
}
