use super::*;

/// One `ActorState` with the shape `begin_spawn` consumes: a `Dispose` load
/// row on one slot whose plan-assigned engine port is `port`, the mock
/// adapter registered, the mock catalog row present, and a runtime that
/// counts spawns so "the refusal lands before the runtime" is an observed
/// fact. `cfg` travels unchanged so a pin can carry its own protected set.
fn preflight_state(
    port: u16,
    cfg: crate::config::AppConfig,
) -> (
    ActorState,
    Arc<SettleRuntime>,
    mpsc::UnboundedReceiver<ActorMsg>,
    JobId,
) {
    preflight_state_with_witness(
        port,
        cfg,
        Arc::new(LedgerOnlyWitness) as Arc<dyn crate::budget::VramWitness>,
    )
}

/// The same fixture as [`preflight_state`], with the witness supplied by the
/// caller so a pin can script the selected card.
fn preflight_state_with_witness(
    port: u16,
    cfg: crate::config::AppConfig,
    witness: Arc<dyn crate::budget::VramWitness>,
) -> (
    ActorState,
    Arc<SettleRuntime>,
    mpsc::UnboundedReceiver<ActorMsg>,
    JobId,
) {
    let (tx, rx) = mpsc::unbounded_channel::<ActorMsg>();
    let runtime = Arc::new(SettleRuntime {
        confirm: true,
        ..Default::default()
    });
    let mut adapters: BTreeMap<String, Arc<dyn EngineAdapter>> = BTreeMap::new();
    adapters.insert(
        "mock".to_string(),
        Arc::new(MockAdapter) as Arc<dyn EngineAdapter>,
    );
    let mut state = ActorState::empty(
        cfg,
        crate::testutil::temp_dir("engine-port-preflight"),
        adapters,
        Arc::clone(&runtime) as Arc<dyn crate::engine::EngineRuntime>,
        witness,
        tx,
    );
    state.catalog = vec![ModelEntry::from_flat(
        &BTreeMap::from([
            ("name".to_string(), "preflight-m".to_string()),
            ("engine".to_string(), "mock".to_string()),
            ("cost".to_string(), "fixed".to_string()),
        ]),
        "preflight-m",
    )
    .expect("valid row")];
    let ticket = SpawnTicket {
        generation: 3,
        kind: ResourceKind::ChildProcess,
        pid: 4_242,
        port,
    };
    let job_id = seat_spawn_row(&mut state, "preflight-m", SwapState::Dispose, &ticket, None);
    (state, runtime, rx, job_id)
}

/// A scripted witness that names one selected card and never samples. The pin
/// tests need the scheduler's selected-card answer, not a memory reading.
#[derive(Clone)]
struct SelectedGpuWitness(Option<crate::gpu::SelectedGpu>);

#[async_trait::async_trait]
impl crate::budget::VramWitness for SelectedGpuWitness {
    async fn sample(&self) -> Result<crate::budget::MemorySample, String> {
        Err("scripted selected-gpu witness has no memory reading".to_string())
    }

    fn source(&self) -> String {
        "scripted-selected-gpu".to_string()
    }

    fn selected_gpu(&self) -> Option<crate::gpu::SelectedGpu> {
        self.0.clone()
    }
}

/// A minimal adapter for pin tests that need a non-mock engine id. Its spec
/// carries the caller's script, container, and rendered-profile fields, so the
/// Ninfer rewrite, the Maya config rewrite, and the row-placement refusal can
/// run without a real engine binary.
struct StubAdapter {
    engine: &'static str,
    script: Option<String>,
    container: Option<String>,
    rendered_profile: Option<crate::engine::RenderedProfile>,
}

impl EngineAdapter for StubAdapter {
    fn engine_id(&self) -> &str {
        self.engine
    }

    fn spec(
        &self,
        model: &ModelEntry,
        _port: u16,
    ) -> Result<crate::engine::LaunchSpec, crate::engine::EngineError> {
        let mut argv = vec!["stub-engine".to_string()];
        if let Some(profile) = self.rendered_profile.as_ref() {
            let placeholder = crate::process::staged_profile_name(&model.name, &profile.text);
            argv.extend(["--config".to_string(), placeholder]);
        }
        Ok(crate::engine::LaunchSpec {
            argv,
            cwd: std::path::PathBuf::from("."),
            env: BTreeMap::from([("HOME".to_string(), "/tmp".to_string())]),
            log_name: model.name.clone(),
            readiness: crate::engine::ReadinessSpec::Http {
                path: "/health".to_string(),
                expect_status: 200,
            },
            container: self.container.clone(),
            script: self.script.clone(),
            rendered_profile: self.rendered_profile.clone(),
            custody: None,
        })
    }
}

/// One `ActorState` for an engine other than the mock fixture, with a catalog
/// row carrying `row_pairs` and a seated `Dispose` job on `port`.
fn preflight_state_for_engine(
    port: u16,
    cfg: crate::config::AppConfig,
    witness: Arc<dyn crate::budget::VramWitness>,
    adapter: Arc<dyn EngineAdapter>,
    engine: &str,
    name: &str,
    row_pairs: &[(&str, &str)],
) -> (ActorState, JobId) {
    let (tx, _rx) = mpsc::unbounded_channel::<ActorMsg>();
    let runtime = Arc::new(SettleRuntime {
        confirm: true,
        ..Default::default()
    });
    let mut adapters: BTreeMap<String, Arc<dyn EngineAdapter>> = BTreeMap::new();
    adapters.insert(engine.to_string(), adapter);
    let mut state = ActorState::empty(
        cfg,
        crate::testutil::temp_dir("engine-pin-preflight"),
        adapters,
        Arc::clone(&runtime) as Arc<dyn crate::engine::EngineRuntime>,
        witness,
        tx,
    );
    let mut flat = BTreeMap::from([
        ("name".to_string(), name.to_string()),
        ("engine".to_string(), engine.to_string()),
        ("cost".to_string(), "fixed".to_string()),
    ]);
    for (key, value) in row_pairs {
        flat.insert((*key).to_string(), (*value).to_string());
    }
    state.catalog = vec![ModelEntry::from_flat(&flat, name).expect("valid pin row")];
    let ticket = SpawnTicket {
        generation: 1,
        kind: ResourceKind::ChildProcess,
        pid: 4_242,
        port,
    };
    let job_id = seat_spawn_row(&mut state, name, SwapState::Dispose, &ticket, None);
    state
        .jobs
        .get_mut(&job_id)
        .expect("the seated job is present")
        .engine = engine.to_string();
    (state, job_id)
}

fn selected_card(index: u32, uuid: Option<&str>) -> crate::gpu::SelectedGpu {
    match uuid {
        Some(uuid) => crate::gpu::SelectedGpu::from_card(crate::gpu::GpuCard {
            index,
            uuid: uuid.to_string(),
            pci_bus_id: format!("0000:{index:02x}:00.0"),
            name: "selected-card".to_string(),
            total_gib: 72.0,
            display_active: Some(false),
            display_connected: Some(false),
        }),
        None => crate::gpu::SelectedGpu::from_index(index),
    }
}

/// A scripted pool witness that names one resolved card per stable ID.
struct SelectedCardWitness(BTreeMap<String, crate::gpu::SelectedGpu>);

#[async_trait::async_trait]
impl crate::budget::VramWitness for SelectedCardWitness {
    async fn sample(&self) -> Result<crate::budget::MemorySample, String> {
        Err("scripted selected-card witness has no memory reading".to_string())
    }

    fn source(&self) -> String {
        "scripted-selected-card".to_string()
    }

    fn selected_gpu_card(&self, card_id: &str) -> Option<crate::gpu::SelectedGpu> {
        self.0.get(card_id).cloned()
    }
}

fn pool_config() -> crate::config::AppConfig {
    crate::config::AppConfig {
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
        ],
        ..crate::config::AppConfig::default()
    }
}

fn selected_card_witness(card_id: &str, index: u32) -> Arc<dyn crate::budget::VramWitness> {
    Arc::new(SelectedCardWitness(BTreeMap::from([(
        card_id.to_string(),
        selected_card(index, Some(card_id)),
    )])))
}

/// A CPU-resident row owns no GPU: pool mode must not require a target card
/// for it and must not pin it to a card's CUDA environment.
/// Falsifier: on the pre-fix path pool mode refuses the launch with
/// "pool launch has no target card".
#[test]
fn pool_cpu_resident_row_skips_gpu_pinning() {
    let witness = selected_card_witness("GPU-a", 0);
    let adapter = Arc::new(StubAdapter {
        engine: "llama",
        script: None,
        container: None,
        rendered_profile: None,
    }) as Arc<dyn EngineAdapter>;
    let (state, job_id) = preflight_state_for_engine(
        free_port(),
        pool_config(),
        witness,
        adapter,
        "llama",
        "cpu-row",
        &[("cpu_offload", "true"), ("ram_gb", "10")],
    );
    let (spec, entry) = state
        .preflight_spec(job_id)
        .expect("a CPU-resident row launches without a GPU target card");
    assert_eq!(entry.resource(), crate::model::Resource::Ram);
    assert!(
        !spec.env.contains_key("CUDA_VISIBLE_DEVICES"),
        "a CPU-resident row must not receive a GPU pin"
    );
    assert!(
        !spec.env.contains_key("CUDA_DEVICE_ORDER"),
        "a CPU-resident row must not receive a CUDA device order"
    );
}

fn free_port() -> u16 {
    let picked = std::net::TcpListener::bind("127.0.0.1:0").expect("pick a free port");
    let port = picked.local_addr().expect("addr").port();
    drop(picked);
    port
}

/// Process engine children receive the selected card UUID on Unix, or the
/// physical index on Windows. Existing adapter environment keys stay. Falsifier:
/// on the pre-change code the witness has no selected-card answer and the launch
/// spec carries no `CUDA_VISIBLE_DEVICES`.
#[test]
fn launch_spec_pins_process_engine_env_to_the_selected_gpu() {
    let witness = Arc::new(SelectedGpuWitness(Some(selected_card(
        1,
        Some("GPU-pinned-card"),
    )))) as Arc<dyn crate::budget::VramWitness>;
    let port = free_port();
    let (state, runtime, _rx, job_id) =
        preflight_state_with_witness(port, crate::config::AppConfig::default(), witness);
    let (spec, entry) = state.preflight_spec(job_id).expect("mock spec renders");
    assert_eq!(entry.name, "preflight-m");
    let expected = if cfg!(unix) { "GPU-pinned-card" } else { "1" };
    assert_eq!(
        spec.env.get("CUDA_VISIBLE_DEVICES").map(String::as_str),
        Some(expected),
        "the selected card must reach CUDA_VISIBLE_DEVICES"
    );
    assert_eq!(
        spec.env.get("CUDA_DEVICE_ORDER").map(String::as_str),
        Some("PCI_BUS_ID"),
        "the pin must force PCI bus order so numeric CUDA indices match NVML"
    );
    assert_eq!(
        spec.env.get("MOCK_ENGINE").map(String::as_str),
        Some("mock"),
        "the adapter's own environment key must stay"
    );
    assert_eq!(
        runtime.spawns(),
        0,
        "preflight is read-only and spawns nothing"
    );
}

/// When inventory reports no UUID, the pin falls back to the selected index.
/// Falsifier: make the value optional or use GPU 0 and the fallback assert fails.
#[test]
fn launch_spec_pins_the_index_when_the_selected_card_has_no_uuid() {
    let witness = Arc::new(SelectedGpuWitness(Some(selected_card(2, None))))
        as Arc<dyn crate::budget::VramWitness>;
    let (state, _runtime, _rx, job_id) =
        preflight_state_with_witness(free_port(), crate::config::AppConfig::default(), witness);
    let (spec, _entry) = state.preflight_spec(job_id).expect("mock spec renders");
    assert_eq!(
        spec.env.get("CUDA_VISIBLE_DEVICES").map(String::as_str),
        Some("2"),
        "the selected index is the fallback without a UUID"
    );
    assert_eq!(
        spec.env.get("CUDA_DEVICE_ORDER").map(String::as_str),
        Some("PCI_BUS_ID")
    );
    assert_eq!(
        spec.env.get("MOCK_ENGINE").map(String::as_str),
        Some("mock")
    );
}

/// A Strata row with a nonzero `strata_gpu` that disagrees with the selected
/// card refuses by key name before any spawn. Falsifier: hide cards or ignore
/// the declared key and this refusal never fires.
#[test]
fn preflight_refuses_a_strata_row_whose_gpu_key_disagrees_with_the_selected_card() {
    let witness = Arc::new(SelectedGpuWitness(Some(selected_card(1, None))))
        as Arc<dyn crate::budget::VramWitness>;
    let adapter = Arc::new(StubAdapter {
        engine: "strata",
        script: None,
        container: None,
        rendered_profile: None,
    }) as Arc<dyn EngineAdapter>;
    let (state, job_id) = preflight_state_for_engine(
        free_port(),
        crate::config::AppConfig::default(),
        witness,
        adapter,
        "strata",
        "strata-row",
        &[("strata_gpu", "2")],
    );
    let error = state
        .preflight_spec(job_id)
        .expect_err("the disagreeing nonzero key must refuse");
    let text = error.to_string();
    assert!(text.contains("strata_gpu"), "{text}");
    assert!(text.contains("selected GPU index 1"), "{text}");
}

/// A Strata row whose nonzero `strata_gpu` equals the selected index keeps all
/// cards visible and receives no environment pin. Falsifier: pin every row and
/// the row's own physical index no longer matches the child's visible devices.
#[test]
fn preflight_keeps_cards_visible_for_a_matching_nonzero_strata_gpu() {
    let witness = Arc::new(SelectedGpuWitness(Some(selected_card(1, None))))
        as Arc<dyn crate::budget::VramWitness>;
    let adapter = Arc::new(StubAdapter {
        engine: "strata",
        script: None,
        container: None,
        rendered_profile: None,
    }) as Arc<dyn EngineAdapter>;
    let (state, job_id) = preflight_state_for_engine(
        free_port(),
        crate::config::AppConfig::default(),
        witness,
        adapter,
        "strata",
        "strata-row",
        &[("strata_gpu", "1")],
    );
    let (spec, _entry) = state
        .preflight_spec(job_id)
        .expect("the matching nonzero row loads");
    assert!(
        !spec.env.contains_key("CUDA_VISIBLE_DEVICES"),
        "a matching nonzero row must keep all cards visible"
    );
    assert_eq!(
        spec.env.get("CUDA_DEVICE_ORDER").map(String::as_str),
        Some("PCI_BUS_ID"),
        "the matching nonzero row still needs PCI bus order"
    );
    assert_eq!(
        spec.env.get("HOME").map(String::as_str),
        Some("/tmp"),
        "the adapter's own environment stays"
    );
}

/// Ninfer preflight rewrites the rendered canonical script's device slot to the
/// selected physical index. Falsifier: on pre-change code the script keeps the
/// row selector and the selected index never reaches the container mapping.
#[test]
fn ninfer_preflight_rewrites_the_rendered_script_to_the_selected_physical_index() {
    let script = "#!/usr/bin/env bash\ndocker run -d --name \"$NAME\" \\\n  --gpus '\"device=0\"' \\\n  image\n";
    let witness = Arc::new(SelectedGpuWitness(Some(selected_card(
        2,
        Some("GPU-ninfer"),
    )))) as Arc<dyn crate::budget::VramWitness>;
    let adapter = Arc::new(StubAdapter {
        engine: "ninfer",
        script: Some(script.to_string()),
        container: Some("ninfer-x".to_string()),
        rendered_profile: None,
    }) as Arc<dyn EngineAdapter>;
    let (state, job_id) = preflight_state_for_engine(
        free_port(),
        crate::config::AppConfig::default(),
        witness,
        adapter,
        "ninfer",
        "ninfer-row",
        &[],
    );
    let (spec, _entry) = state
        .preflight_spec(job_id)
        .expect("the ninfer spec renders");
    let rewritten = spec.script.expect("the script stays on the spec");
    assert!(
        rewritten.contains("--gpus '\"device=2\"'"),
        "the script must carry the selected physical index: {rewritten}"
    );
    assert!(
        !rewritten.contains("--gpus '\"device=0\"'"),
        "the old device must not stay: {rewritten}"
    );
    assert_eq!(spec.container.as_deref(), Some("ninfer-x"));
}

/// Maya preflight normalizes a nonzero rendered config `gpu` selector to the
/// pinned child's visible index `0` and moves the `--config` placeholder to the
/// rewritten bytes' content address. Falsifier: on the pre-change pin the
/// selector stays nonzero or the placeholder keeps the old hash and staging
/// refuses the launch.
#[test]
fn preflight_rewrites_maya_config_gpu_to_visible_zero_and_updates_the_placeholder() {
    for (label, gpu, expected) in [
        ("scalar", serde_json::json!(1), serde_json::json!(0)),
        ("list", serde_json::json!([1]), serde_json::json!([0])),
    ] {
        let text = serde_json::to_string_pretty(&serde_json::json!({
            "gpu": gpu,
            "model_name": "maya-row",
        }))
        .expect("fixture JSON");
        let old_placeholder = crate::process::staged_profile_name("maya-row", &text);
        let witness = Arc::new(SelectedGpuWitness(Some(selected_card(1, Some("GPU-maya")))))
            as Arc<dyn crate::budget::VramWitness>;
        let adapter = Arc::new(StubAdapter {
            engine: "maya",
            script: None,
            container: None,
            rendered_profile: Some(crate::engine::RenderedProfile {
                engine: "maya",
                text,
            }),
        }) as Arc<dyn EngineAdapter>;
        let (state, job_id) = preflight_state_for_engine(
            free_port(),
            crate::config::AppConfig::default(),
            witness,
            adapter,
            "maya",
            "maya-row",
            &[],
        );
        let (spec, _entry) = state
            .preflight_spec(job_id)
            .expect("the Maya pin spec renders");
        let profile = spec.rendered_profile.expect("the rendered profile stays");
        let value: serde_json::Value =
            serde_json::from_str(&profile.text).expect("normalized JSON parses");
        assert_eq!(
            value["gpu"], expected,
            "{label}: the selector must become the visible index 0"
        );
        let expected_placeholder = crate::process::staged_profile_name("maya-row", &profile.text);
        let config_slot = spec
            .argv
            .iter()
            .position(|arg| arg == "--config")
            .and_then(|at| spec.argv.get(at + 1))
            .expect("the Maya argv carries --config");
        assert_eq!(
            config_slot, &expected_placeholder,
            "{label}: the placeholder must match the rewritten bytes"
        );
        assert_ne!(
            config_slot, &old_placeholder,
            "{label}: a changed config must move the content address"
        );
        assert_eq!(
            spec.env.get("CUDA_DEVICE_ORDER").map(String::as_str),
            Some("PCI_BUS_ID")
        );
        assert_eq!(
            spec.env.get("CUDA_VISIBLE_DEVICES").map(String::as_str),
            Some(if cfg!(unix) { "GPU-maya" } else { "1" })
        );
        assert_eq!(spec.env.get("HOME").map(String::as_str), Some("/tmp"));
    }
}

/// The one verdict `begin_spawn`'s task sends for its job.
async fn next_actor_event(rx: &mut mpsc::UnboundedReceiver<ActorMsg>, job_id: JobId) -> Event {
    let message = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("the spawn verdict lands inside the test deadline")
        .expect("the actor channel is open");
    let ActorMsg::Event { job, event } = message else {
        panic!("expected the spawn verdict for {job_id}");
    };
    assert_eq!(job, job_id, "the event belongs to the seated row");
    event
}

/// A port a foreign listener holds refuses the spawn before the runtime is
/// ever called, and the refusal names the blocked port and the excluded-range
/// class — the shape a reserved port must take so the operator reads a port
/// blocker on the job row instead of an engine that died at its own bind with
/// a bare exit code. Falsifier: on the pre-probe code path the runtime spawn
/// runs first, the scripted answer is `Spawned(Ok)`, and this pin dies at the
/// `SpawnFailed` match — there is no `SpawnFailed` reason containing the held
/// port pre-change, and `spawns()` is 1 instead of 0.
#[tokio::test]
async fn a_held_engine_port_refuses_the_spawn_with_a_named_blocker() {
    let held = std::net::TcpListener::bind("127.0.0.1:0").expect("hold an engine port");
    let port = held.local_addr().expect("held addr").port();
    let (mut state, runtime, mut rx, job_id) =
        preflight_state(port, crate::config::AppConfig::default());

    assert!(state.begin_spawn(job_id));
    let Event::Spawned(Err(crate::engine::SpawnError::SpawnFailed { reason })) =
        next_actor_event(&mut rx, job_id).await
    else {
        panic!("the held port must refuse the spawn by name");
    };
    assert!(
        reason.contains(&port.to_string()),
        "the blocker names the blocked port: {reason}"
    );
    assert!(
        reason.contains("excluded port range"),
        "the blocker hints at reserved Windows ranges: {reason}"
    );
    assert!(
        reason.contains("netsh int ipv4 show excludedportrange"),
        "the blocker names the operator's check command: {reason}"
    );
    assert!(
        !reason.contains("exited early") && !reason.contains("exit code"),
        "the probe's own words, never the generic early-exit text: {reason}"
    );
    assert_eq!(
        runtime.spawns(),
        0,
        "the refusal lands before the runtime spawn: a process that never started cannot exit early"
    );

    state.apply_event(
        job_id,
        Event::Spawned(Err(crate::engine::SpawnError::SpawnFailed { reason })),
    );
    assert!(
        drive_ram_release(&mut state, &mut rx).await,
        "the stamped spawn is reaped on the confirmed release"
    );
    let row = &state.jobs[&job_id];
    assert!(row.terminal);
    let detail = row
        .error
        .as_ref()
        .expect("the row keeps the refusal")
        .to_string();
    assert!(
        detail.contains(&port.to_string()),
        "the job detail keeps the blocked port: {detail}"
    );
    let projected = state
        .snapshot()
        .jobs
        .into_iter()
        .find(|job| job.id == job_id)
        .expect("the row projects to the jobs ledger");
    assert!(
        projected
            .error
            .as_deref()
            .is_some_and(|error| error.contains(&port.to_string())),
        "the projected job detail names the blocked port: {projected:?}"
    );
    assert!(projected.is_fault, "a refused load is a fault on the page");
}

/// The probe is a gate, not a detour: a bindable port passes it and the real
/// spawn runs exactly once, unchanged. Falsifier: make the probe refuse on a
/// successful bind (or hand its listener to the runtime instead of dropping
/// it) and the expected `Spawned(Ok)` answer never arrives.
#[tokio::test]
async fn a_bindable_engine_port_spawns_through_the_probe_unchanged() {
    let picked = std::net::TcpListener::bind("127.0.0.1:0").expect("pick a free port");
    let port = picked.local_addr().expect("addr").port();
    drop(picked);
    let (mut state, runtime, mut rx, job_id) =
        preflight_state(port, crate::config::AppConfig::default());

    assert!(state.begin_spawn(job_id));
    let Event::Spawned(Ok(spawned)) = next_actor_event(&mut rx, job_id).await else {
        panic!("a bindable port must spawn unchanged");
    };
    assert_eq!(spawned.port, port, "the plan's port is the spawn's port");
    assert_eq!(
        runtime.spawns(),
        1,
        "the probe never skips or replaces the real spawn"
    );
}

/// The probe's own safety fence: a protected port is never bound, even for
/// an instant. Here the protected coordinate is a held ephemeral stand-in,
/// so a probe that missed the filter refuses on the held listener instead of
/// skipping. Falsifier: drop the `protected_ports` filter in `begin_spawn`
/// and this leg answers `SpawnFailed` where the skip must answer `Spawned(Ok)`.
#[tokio::test]
async fn the_bind_probe_never_binds_a_protected_port() {
    let held = std::net::TcpListener::bind("127.0.0.1:0").expect("hold the protected stand-in");
    let port = held.local_addr().expect("addr").port();
    let mut cfg = crate::config::AppConfig::default();
    cfg.protected_ports.insert(port);
    let (mut state, runtime, mut rx, job_id) = preflight_state(port, cfg);

    assert!(state.begin_spawn(job_id));
    let Event::Spawned(Ok(spawned)) = next_actor_event(&mut rx, job_id).await else {
        panic!("a protected port must never be probed");
    };
    assert_eq!(spawned.port, port);
    assert_eq!(runtime.spawns(), 1, "the protected skip is not a refusal");
}

/// Pool pinning resolves the job's target card, not the single-card witness
/// answer. Falsifier: use `selected_gpu` and the environment pin names another
/// card than the job's target.
#[test]
fn pool_launch_pins_process_children_to_the_target_card() {
    let witness = selected_card_witness("GPU-b", 3);
    let port = free_port();
    let (mut state, _runtime, _rx, job_id) =
        preflight_state_with_witness(port, pool_config(), witness);
    state.jobs.get_mut(&job_id).expect("seated job").card_id = Some("GPU-b".to_string());
    let (spec, _entry) = state.preflight_spec(job_id).expect("mock spec renders");
    let expected = if cfg!(unix) { "GPU-b" } else { "3" };
    assert_eq!(
        spec.env.get("CUDA_VISIBLE_DEVICES").map(String::as_str),
        Some(expected),
        "the target card must reach CUDA_VISIBLE_DEVICES"
    );
    assert_eq!(
        spec.env.get("CUDA_DEVICE_ORDER").map(String::as_str),
        Some("PCI_BUS_ID")
    );
}

/// A pool Ninfer launch rewrites its container device slot to the target card's
/// resolved physical index. Falsifier: rewrite to index 0 or the single-card
/// witness answer and the script names the wrong device.
#[test]
fn pool_ninfer_preflight_rewrites_the_script_to_the_target_card_index() {
    let witness = selected_card_witness("GPU-b", 3);
    let adapter = Arc::new(StubAdapter {
        engine: "ninfer",
        script: Some(
            "#!/usr/bin/env bash\n docker run --gpus '\"device=0,1\"' image\n".to_string(),
        ),
        container: Some("ninfer-x".to_string()),
        rendered_profile: None,
    }) as Arc<dyn EngineAdapter>;
    let (mut state, job_id) = preflight_state_for_engine(
        free_port(),
        pool_config(),
        witness,
        adapter,
        "ninfer",
        "ninfer-row",
        &[],
    );
    state.jobs.get_mut(&job_id).expect("seated job").card_id = Some("GPU-b".to_string());
    let (spec, _entry) = state
        .preflight_spec(job_id)
        .expect("the ninfer spec renders");
    let script = spec.script.expect("ninfer spec carries the script");
    assert!(
        script.contains("--gpus '\"device=3\"'"),
        "the target card index must replace the container device slot: {script}"
    );
    assert!(
        !script.contains("device=0,1"),
        "the old device list must be gone: {script}"
    );
}

/// Pool mode refuses a Maya engine-side `gpu` selector that conflicts with
/// harness placement instead of silently rewriting it. Falsifier: normalize the
/// selector and this refusal never fires.
#[test]
fn pool_maya_nonzero_selector_refuses_as_an_engine_placement_conflict() {
    let witness = selected_card_witness("GPU-b", 3);
    let profile = crate::engine::RenderedProfile {
        engine: "maya",
        text: r#"{"gpu": 1, "model_name": "maya-row"}"#.to_string(),
    };
    let adapter = Arc::new(StubAdapter {
        engine: "maya",
        script: None,
        container: None,
        rendered_profile: Some(profile),
    }) as Arc<dyn EngineAdapter>;
    let (mut state, job_id) = preflight_state_for_engine(
        free_port(),
        pool_config(),
        witness,
        adapter,
        "maya",
        "maya-row",
        &[],
    );
    state.jobs.get_mut(&job_id).expect("seated job").card_id = Some("GPU-b".to_string());
    let error = state
        .preflight_spec(job_id)
        .expect_err("the engine-side selector conflicts with harness placement");
    let text = error.to_string();
    assert!(text.contains("maya_config.gpu"), "{text}");
    assert!(text.contains("harness `gpu` placement"), "{text}");
}

/// A Maya row with a zero selector keeps the harness target-card pin in pool
/// mode: the child sees only the target card as visible index 0.
#[test]
fn pool_maya_zero_selector_keeps_the_target_card_env_pin() {
    let witness = selected_card_witness("GPU-b", 3);
    let profile = crate::engine::RenderedProfile {
        engine: "maya",
        text: r#"{"gpu": 0, "model_name": "maya-row"}"#.to_string(),
    };
    let adapter = Arc::new(StubAdapter {
        engine: "maya",
        script: None,
        container: None,
        rendered_profile: Some(profile),
    }) as Arc<dyn EngineAdapter>;
    let (mut state, job_id) = preflight_state_for_engine(
        free_port(),
        pool_config(),
        witness,
        adapter,
        "maya",
        "maya-row",
        &[],
    );
    state.jobs.get_mut(&job_id).expect("seated job").card_id = Some("GPU-b".to_string());
    let (spec, _entry) = state
        .preflight_spec(job_id)
        .expect("the zero selector has no conflict");
    let expected = if cfg!(unix) { "GPU-b" } else { "3" };
    assert_eq!(
        spec.env.get("CUDA_VISIBLE_DEVICES").map(String::as_str),
        Some(expected)
    );
}

/// Pool mode refuses an engine-side placement key conflict at admission before
/// any witness sample or eviction. Falsifier: ignore `engine_placement_conflict`
/// and the strata row admits or dies at spawn instead of refusing by name.
#[test]
fn pool_admission_refuses_an_engine_placement_conflict_by_name() {
    let witness = selected_card_witness("GPU-a", 0);
    let port = free_port();
    let (mut state, _runtime, _rx, job_id) =
        preflight_state_with_witness(port, pool_config(), witness);
    let flat = BTreeMap::from([
        ("name".to_string(), "strata-row".to_string()),
        ("engine".to_string(), "strata".to_string()),
        ("strata_gpu".to_string(), "1".to_string()),
        ("gpu".to_string(), "GPU-a".to_string()),
        ("vram_gb".to_string(), "4".to_string()),
    ]);
    state.catalog = vec![ModelEntry::from_flat(&flat, "strata-row").expect("valid row")];
    let error = state
        .placement_refusal(&state.catalog[0].clone())
        .expect("the engine-side pin conflicts");
    assert!(error.1.to_string().contains("strata_gpu"), "{error:?}");
    assert!(
        error.1.to_string().contains("harness `gpu` placement"),
        "{error:?}"
    );
    let _ = job_id;
}

/// A Maya `[0]` list selector is an already-zero selector and stays accepted in
/// pool mode; the harness still pins the target card. Falsifier: reject every
/// list in pool mode and this accepted leg fails.
#[test]
fn pool_maya_list_zero_selector_is_accepted() {
    let witness = selected_card_witness("GPU-b", 3);
    let profile = crate::engine::RenderedProfile {
        engine: "maya",
        text: r#"{"gpu": [0], "model_name": "maya-row"}"#.to_string(),
    };
    let adapter = Arc::new(StubAdapter {
        engine: "maya",
        script: None,
        container: None,
        rendered_profile: Some(profile),
    }) as Arc<dyn EngineAdapter>;
    let (mut state, job_id) = preflight_state_for_engine(
        free_port(),
        pool_config(),
        witness,
        adapter,
        "maya",
        "maya-row",
        &[],
    );
    state.jobs.get_mut(&job_id).expect("seated job").card_id = Some("GPU-b".to_string());
    let (spec, _entry) = state
        .preflight_spec(job_id)
        .expect("the [0] selector is already zero");
    let expected = if cfg!(unix) { "GPU-b" } else { "3" };
    assert_eq!(
        spec.env.get("CUDA_VISIBLE_DEVICES").map(String::as_str),
        Some(expected)
    );
}

/// Any Maya list other than `[0]` refuses in pool mode as an engine placement
/// conflict. Falsifier: normalize the list and this refusal never fires.
#[test]
fn pool_maya_nonzero_list_selector_refuses_as_an_engine_placement_conflict() {
    let witness = selected_card_witness("GPU-b", 3);
    let profile = crate::engine::RenderedProfile {
        engine: "maya",
        text: r#"{"gpu": [0, 1], "model_name": "maya-row"}"#.to_string(),
    };
    let adapter = Arc::new(StubAdapter {
        engine: "maya",
        script: None,
        container: None,
        rendered_profile: Some(profile),
    }) as Arc<dyn EngineAdapter>;
    let (mut state, job_id) = preflight_state_for_engine(
        free_port(),
        pool_config(),
        witness,
        adapter,
        "maya",
        "maya-row",
        &[],
    );
    state.jobs.get_mut(&job_id).expect("seated job").card_id = Some("GPU-b".to_string());
    let error = state
        .preflight_spec(job_id)
        .expect_err("a nonzero Maya list conflicts with harness placement");
    let text = error.to_string();
    assert!(text.contains("maya_config.gpu"), "{text}");
    assert!(text.contains("harness `gpu` placement"), "{text}");
}
