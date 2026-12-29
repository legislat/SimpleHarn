---
title: Current architecture
owner: operator
status: active
audience: [contributor, agent, architect]
source_of_truth_for: [current architecture]
last_reviewed: 2026-12-29
review_trigger: behavior-change, release, new-decision
---

# OVERVIEW.md

Up: `docs/DOCS_README.md`. This file describes the architecture as shipped,
last verified against `src/` and `Cargo.toml` on 2026-12-08 and editorially
reviewed on 2026-11-06. Binding rules live in
`docs/architecture/DOCTRINE.md`; rulings and rationale live in
`docs/architecture/DECISIONS.md`. This file summarizes and links; it does not
duplicate either ledger. User-facing setup lives in `README.md`; the config,
model, and API reference tables live in `docs/reference/`.

## 1. System context

- SimpleHarn is a local LLM harness: one Rust crate (`simpleharn`,
  `Cargo.toml`), one process, one NVIDIA GPU, several local LLM inference
  engines (`llama`, `strata`, `basalt`, `maya`, `xolotl`, `ninfer`, plus a
  test-only `mock` and an opt-in `foreign`). It runs on Windows (tray, an optional feature) and Linux
  (headless).
- It owns engine processes as its children, swaps models between four
  category listeners through one single-writer scheduler, and admits loads
  against the card's live reading. It refuses with named blockers rather than
  overcommit (`docs/architecture/DOCTRINE.md`).
- The harness is the only writer of engine configuration. Engine binds,
  ports, and keys are harness-forced, never read from engine-side files.
- Key runtime dependencies (`Cargo.toml`): `tokio` (async runtime), `axum`
  with `tower-http` (HTTP), `reqwest` (proxy and readiness probes),
  `nvml-wrapper` (GPU witness), `tray-icon` behind the optional `tray`
  feature, the target-gated `windows` crate (Job Objects, single-instance
  mutex) with the unix side in `src/platform/unix.rs`, `tracing` (logging), `serde`
  (config and API), `base64` (ninfer script staging).
- Engine software itself (llama.cpp, strata, basalt, the ninfer container)
  is external. The harness launches and supervises it; it does not contain
  it.

## 2. Process and actor model

One harness process, one tokio runtime, plus OS-level children:

- `src/main.rs` - entry point. Boot order: single-instance guard, then config,
  listeners bound before any engine work, zero engine spawns at boot
  (`process::SingleInstanceGuard::acquire` rejects a second instance).
- Scheduler actor - `src/scheduler/mod.rs` (`Scheduler`, `SchedulerHandle`).
  One task owns all slot and budget state; callers send
  `scheduler::vocab::Command` values and hold a oneshot waiter. The actor
  never performs engine I/O inline: each step runs as a spawned task whose
  result returns as an event, so status and cancel calls never queue behind
  a load. The actor loop, command channel, and state owner stay in `mod.rs`;
  the method clusters live in child modules (`admission`, `catalog`,
  `commands`, `events`, `fit`, `measured`, `occupant`, `spawn`, `status`).
- Multi-GPU scheduler - [SCHEDULER_ACTOR.md](SCHEDULER_ACTOR.md) defines the
  approved single-writer actor model for v1.7.2 and v1.8.0. One actor owns all
  mutable scheduler state, each card has its own witness and ledger, and v1.8.0
  adds atomic split reservation in the same actor. The shipped v1.7.1 remains
  single-card; the shipped v1.7.2 MVP implements the one-card pool; split has
  not shipped.
- HTTP tasks - four category listeners, all served from `src/api/mod.rs`
  over axum routers (`api::ApiState`). The control-category listener also
  serves the `/har/*` control surface (section 7).
- Engine children - spawned by `src/process.rs` (`ProcessRuntime`) through the
  `src/platform/` seam. On Windows each owned tree lives in a Job Object with
  `KILL_ON_JOB_CLOSE`; on Linux the child leads its own session
  (`setsid`) and a group kill reaches the tree, with the pid-identity sweep as
  the crash path (`boot_id`-stamped custody). Ninfer stays the documented
  carve-out: on Windows the child is a short-lived `wsl.exe` client, on Linux
  the same script runs in the local distro; the container is reaped by name
  with `docker rm -f` and reconciled pre-spawn. Basalt's direct child is the
  Python server and rides the same group; Basalt puts the engine child in its
  own kill-on-close group, so the crash path cannot orphan the engine.
- Tray - `src/tray.rs`. The tray is a view: it renders the scheduler snapshot
  and the listener registry and sends the same commands the HTTP handlers
  send. No tray-only state.

## 3. Scheduler and job lifecycle

- Commands (`src/scheduler/vocab.rs`, `Command`): `Swap`, `Restart`,
  `ReportDeadEngine`, `Cancel`, `Unload`, `UnloadModel`, `UnloadAll`,
  `Reload`.
- Job state machine (`vocab::SwapState`, LOCKED graph, checked by
  `transition_allowed`):
  `Idle -> Admit -> Quiesce -> Dispose -> Spawn -> Ready -> Install ->
  Serving`, with `AdmitFail`, `Failed`, `Reap`, `CancelRequested` as the exit
  paths, plus the gate-park edge `Admit -> Idle` (operator rulings 2026-11-10
  and 2026-11-22): a deficit covered only by waitable sources - another
  non-terminal load's booking and/or a resident release already in progress -
  parks the row on its free slot (the `pending` place, state `Idle`, waiters
  held, nothing booked). A release wait also requires every named blocker to
  be a releasing resident and the floor to be reachable with that release; the
  in-flight booking park keeps its 2026-11-10 rule (its named blocker is not
  the wait source). The terminal funnel re-gates the row when a booking clears
  or a release terminalizes - a re-gate still short on waitable sources
  re-parks, and a gate now short on foreign memory ends `AdmitFail`. No skips:
  a job may not jump to `Spawn` (that is how double spawns happened, defect
  F-6).
- `Dispose -> Spawn` is a confirmation gate, not a delay: the edge is legal
  only once release is proven (handle signaled plus TCP-refused proof); an
  unproven release within `release_timeout_s` fails into `Reap` and refuses.
- `SwapState::reserves_vram` marks the states that hold GiB booked but not
  yet card-visible; the admission gate debits exactly that set and the page
  shows the same figure as "booked".
- Same-slot policy is supersede: a same-category load of a different model
  cancels the running job - or takes a parked row's queue place when one
  waits on an otherwise-free slot, the lighter replacement (operator ruling
  2026-11-10) - and starts when the slot returns to `Idle`. A repeat load of
  the parked model itself joins the queued row (ruling 2026-11-10).
  `UnloadAll` can target a parked row's slot too. Other requests queue FIFO. Cancel is
  cooperative: the current step completes, cleanup runs, then `Reap`.
- Eviction follows the `evictable_by` matrix from the config
  (`config::CategoryConfig`): WORK is evicted by nobody, RP only by WORK,
  AUX and EMB by both; same-slot replacement is always allowed. The planner
  takes the cheapest sufficient victim set (`budget::VictimInfo`). A
  per-model `min_turn` guard keeps a holder younger than its knob out of
  that set, and the refusal names it as a blocker (`MODELS.md`).

## 4. Admission and the witness

- Witness (`src/witness.rs`, `NvmlWitness`; trait `budget::VramWitness`):
  in-process NVML primary, `nvidia-smi` fallback, a 2 s success TTL
  (`SAMPLE_TTL`) and a 1 s failure cache. When neither answers, `sample()`
  errors and the caller refuses - never a stale guess. Only
  `budget::LedgerOnlyWitness` (no-GPU mode) budgets from the ledger; a dead
  witness on real hardware fails closed.
- Host RAM witness (`src/witness.rs`, `GlobalRamWitness`; trait
  `witness::RamWitness`): Windows reads `GlobalMemoryStatusEx`; Linux reads
  `/proc/meminfo`. Both report `used` as `total - available`. On Linux
  `available` is the kernel's `MemAvailable` estimate, which counts reclaimable
  page cache as available, so a page cache does not refuse a load; `MemFree`
  is only the fallback for kernels without `MemAvailable`. A zero total
  answers `None`, and the gate then refuses rather than guess.
- Budget arithmetic (`src/budget.rs`): admission computes free space as
  `total - reserve - observed_used`, credits the same-slot victim, and
  debits in-flight bookings (`SwapState::reserves_vram`). A resident release
  already in progress (a non-terminal `Unload`) is a waitable projection, not
  a booking: it lets a park wait and counts toward the floor reach, but never
  enters `free`. `need_gb` costs a
  load as declared `vram_gb`, else GGUF size x 1.15 + 2, else
  `AdmissionError::UnderSpecified`. The same-slot credit is the larger of the
  victim's booking and the VRAM footprint its own spawn folded: a release
  projection, never a booking, and the settle re-gate stays the physical truth
  (operator ruling 2026-11-06).
- Refusals name facts, not just numbers: `BudgetFacts`, `VictimInfo`, and
  `BlockerInfo` carry `unreleasable`, `used_gib`, and `booked_total` into the
  refusal text and the job ledger (`GET /har/jobs`).
- The experimental knob `prefetch_on_release` (`config`, off by default) is
  the only admission-window side effect of a committed release: the driver's
  wait opens a detached, non-blocking OS-cache warm of the weight files the
  incoming model's launch opens (`src/prefetch.rs`; llama and basalt rows),
  and no warm outcome feeds any decision (design note: `DEFERRED-IDEAS.md`
  section 3).
- The accepted decision names its rung. `AdmissionPath` (`scheduler::jobs`,
  derived once in `finish_admit`) answers `FitsNow`, `ReleaseFirst` (the
  same-slot release-first door), or `Drain` (planned cross-category
  victims). The rung rides the job ledger as `jobs[].path` and one
  `admission path` log line. It names the gate decision, not the outcome: a
  load the gate refused carries no rung; a load a later step refused keeps
  the rung the gate decided. The ladder
  shape follows the Berth broker: fits-now, beside-residual, lend, park,
  drain, cheapest first. The gate implements three rungs. The rungs
  `beside-residual`, `lend`, and `park` are reserved; no code path
  produces them.
- Cost classes (`src/model/mod.rs`, `CostClass`): `fixed` (size binds),
  `greedy` (offload; a launch floor is mandatory), `exact` (engine-computed
  number required). The launch floor `launch_only_with_at_least_vram_free`
  refuses before spawn; when no release the harness can perform would reach
  the floor the refusal reads "No releases allow for the VRAM floor. Check
  foreign residents." (in `budget.rs`). Foreign occupancy never counts
  toward meeting a floor. The key also takes the keyword `whole`: a
  whole-machine gate that waits instead of evicting (operator ruling
  2026-11-04). A `whole` load admits only when the rest of the card is
  free — its own slot's occupant may be replaced, credited as the
  request's named target — and the refusal names every holder and evicts
  nothing. On a `greedy` row `whole` replaces the numeric floor leg; the
  global default never applies to it. `VramGate` (in `src/model/mod.rs`)
  is the typed form: `Floor(Option<f64>)` or `Whole`.
- Cost sources (`model::CostSource`, `MeasuredAttribution`): a measured
  figure books only for trusted provenance (`engine_report`, `engine_status`,
  `per_process`); a `total_diff` figure displays but never books
  (`MeasuredAttribution::bookable`). The llama Fit class (`src/engine/fit.rs`)
  asks the engine's own `llama-fit-params` before spawn; a Fit figure is never
  persisted and is recomputed per proven change; the scheduler owns the cache.
- Resource routing (operator ruling 2026-11-05): a row's `cpu_offload`
  chooses the ladder, never the engine family. A CPU-resident row is
  scheduled against host RAM: the gate compares
  `ram_total - ram_reserve_gb - observed ram_used` (the host reading from
  `witness::ram_sample`), and the booking follows the ONE RAM ladder in
  `ModelEntry::ram_booking` — declared `ram_gb` floor, else the GGUF
  estimate `size x 1.0 + 2`, and the trusted measured working set above
  both (max truth, floor never undercut). Only a `per_process` tree pair
  can book a RAM figure; a `total_diff` reading never persists, and a
  `cpu_offload` flip voids the pair at scan. The RAM planner considers RAM
  residents only: a GPU resident's host RAM rides the reading, never the
  releasable set, and rides the refusal as an uncontrolled holder. The
  working-set sampler polls the trusted pair inside the rebook band
  (`occupant.rs`, `RAM_REBOOK_BAND_GIB`). `/har/status` slot rows and
  `/har/models` carry the booked figure with its rung (slot rows
  `ram_cost_basis`, model rows `cost_basis`) and source (`ram_source`);
  a GPU row carries no RAM key at all.
- Process-engine measurement (`basalt`, `strata`; `TASK-ENGINE-MEASUREMENT`):
  at readiness the sampler reads the `engine` block of the engine's own
  `GET /metrics` snapshot and books its figure as `engine_status`, the
  process-engine analog of `engine_report`. The captured bodies make the
  semantics explicit: the components are a lower bound (weights and KV are
  not itemized) and a RAM-spilling engine's component sum exceeds the card,
  so the declared row stays the booking floor and the measured figure only
  ever books growth above it. With no answer, the witness sums the bytes of
  the engine's pid and ALL its descendants (both engines hang two levels
  below the harness child: python launcher -> python server -> engine, plus
  the engine's vision child) and books the `per_process` tree sum;
  per-process NVML is unavailable on the captured driver, so that fallback
  cannot book there, and it stays the only full-footprint route on a driver
  that reports per-process bytes. An elastic resident keeps polling
  `/metrics` and re-books under the down-band hysteresis (`occupant.rs`). A
  fold or a cost-only rescan re-books the slot occupant without a reload; an
  amber or greedy-launched resident is never re-booked.
- Fold gate: `budget::grade_card_occupancy` grades the movement of
  unaccounted memory across a serve; a `ForeignDominated` window mints no
  `total_diff` pair.

## 5. Engine adapters

- Contract (`src/engine/mod.rs`): `EngineAdapter` builds a `LaunchSpec`
  (argv, env, cwd) from the model row; `EngineRuntime` spawns, probes
  readiness (`ReadinessSpec`, typed `Probe`), and releases. `default_adapters`
  builds the map. `LaunchSpec` must be constructible from data alone.
- Policy table (`src/engine/policy.rs`, `EnginePolicy::all`): the compiled-in
  single-source table behind L1/L2/L3 - one row per engine, `forced_fields`,
  forbidden words, and word contracts. One mechanism, eight instances.
- `llama` (`src/engine/llama.rs`): native `llama-server` (`llama-server.exe`
  on Windows) per GGUF. The
  flag map is data, parity-tested against the operator's start script. The
  harness forces `--host 127.0.0.1` (`LLAMA_ENGINE_HOST`) and the assigned
  `--port`. `cpu_offload` forces `-ngl 0` (llama only). `extra_args` is an open,
  policy-filtered passthrough; a reviewed record of harness-owned words is
  refused by name (DOCTRINE item 19). The optional Fit probe is the R11
  booking source (section 4).
- `strata` (`src/engine/strata.rs`): template mode is the current and only
  mode. The row yaml owns the profile fields (`strata_*` keys); the harness
  renders the full profile JSON at every load under
  `.simpleharn\strata-profiles` (`process::strata_profiles_dir`,
  content-addressed,
  atomic, keep-N prune) and launches only its own staged copy
  (`python -m serve.server --engine strata` with forced `--host 127.0.0.1`
  and `--port`). The external `strata_config` mode is superseded: a row that
  declares it is refused at scan (`model/scan.rs`) and at the adapter
  (`superseded_sentence`) naming `simpleharn import strata <profile.json>`.
  Readiness needs `/health` 200 and the JSON `loaded` flag (strata answers
  200 while weights stream).
- `basalt` (`src/engine/basalt.rs`): native engine with a Python
  OpenAI-compatible server on Windows and Linux. The harness launches `python -m serve.server`
  directly in `basalt_cwd` (not the source-tree launcher), forces
  `--host 127.0.0.1` and the assigned `--port`, and supplies `--engine-bin`
  and `--gpu 0`. It renders the v2 config
  `{"version": 2, "models": [<model entry>]}` — the shape the current server
  requires — at every load under `.simpleharn/basalt-profiles`
  (`process::rendered_profiles_dir`, content-addressed, atomic, keep-N
  prune) and rewrites `--config` to exactly that staged file. The served
  alias and the pool size ride the model entry, not argv: the server refuses
  a command-line value for a key the config file sets. Readiness
  needs `/health` 200 with the JSON `loaded` flag not `false`, then
  `/v1/models` must report the `serve_model` alias. Cost is the declared
  `vram_gb` with `cost: fixed` (or `cost: greedy` with the launch floor, per
  the 2026-11-04 ruling); no Fit, because the engine reports no projection.
  Kill is the host tree guard (Job Object on Windows, the session group on
  Linux); the engine child rides Basalt's own kill-on-close group.
- `maya` (`src/engine/maya.rs`): Project Maya, a Python server in front of a
  native engine. The harness launches `python -m serve.server --engine maya`
  directly in `maya_cwd` (not the `maya.py` launcher, which opens a browser
  and may recalibrate), forces `--host 127.0.0.1`, the assigned `--port`, and
  `--idle-unload 0`. The row's `maya_config` is the L1 file: the adapter
  validates every path it names, strips `host`, `port`, `api_key`,
  `idle_unload_s`, and `cors_origins`, and forces `model_management` false,
  so no client can switch the model on a managed resident and no config can
  grant CORS. It stages the scrubbed JSON under
  `.simpleharn\maya-profiles` (`process::rendered_profiles_dir`,
  content-addressed, atomic, keep-N prune) and rewrites `--config` to exactly
  that staged file. Readiness is `/health` 200 whose `model` is the
  `serve_model`; the server probes the port once before the load and serves
  only after it, so a closed port is NotYet and `load_timeout` (required,
  300 s floor) is the deadline. Cost is `greedy` (the expert cache
  spills to RAM/SSD; the launch floor is the gate) or `fixed` with a declared
  `vram_gb`; `exact` is refused. Kill is the host tree guard (Job Object on Windows, the session group on
  Linux): it takes the server and all descendants.
- `ninfer` (`src/engine/ninfer.rs`): GPU container inside WSL2 on Windows and
  inside the local distro on Linux (empty `wsl_prefix`, same script). Template
  mode is the current and only mode: the row declares `ninfer_image`, and
  the harness renders the canonical autostart script
  (`CANONICAL_NINFER_SCRIPT` in `engine/policy.rs`), stages it into the
  distro content-addressed with checksum verification, and launches the
  staged copy: `--restart no`, loopback-only publish
  (`--publish 127.0.0.1:...`), bounded container logs, name-scoped pre-reap.
  The legacy `ninfer_autostart` path (operator script) is removed (row 18,
  after a green Wave C): a row that declares it is refused at scan
  (`model/scan.rs`) and at the adapter (`legacy_removed_sentence`) with the
  migration message, never published. Unload reaps
  by container name; the claim ledger is `ownership::ContainerClaims`
  (`ninfer-claims.json`), and `ownership::boot_reap_decision` is the single
  boot-reclaim rule.
- `xolotl` (`src/engine/xolotl.rs`): the Xolotl DeepSeek fork. The row names
  the interpreter, the `serve_ds41.py` launcher, the engine tree and binary,
  and the `xolotl_*` profile knobs; the harness renders and stages the serve
  profile and forces the port. Path validation resolves `-m` and every
  `--engram`/`--rank` entry the row names, and the engram list splits by host
  (`;` on Windows, `:` on Linux). Readiness reuses the Strata `/health`
  `loaded` flag and the `/metrics` engine block for booking.
- `mock` (`src/engine/mock.rs`): test-facing adapter. Production boot
  registers it only when config `allow_mock_engine` is true; integration
  tests build their own adapter maps.
- `foreign` (`src/engine/foreign.rs`): a row names an engine program the
  harness does not know. Boot registers the adapter only when config
  `allow_foreign_engine` is true, and warns when it does. The launch renders
  argv with no shell from `foreign_args` and the closed placeholder set
  (`{host}` is always loopback, `{port}` the harness slot; both mandatory);
  harness-owned flags refuse by exact name and by strict abbreviation. The key
  file is validated by shape and never read. Readiness is a typed HTTP probe.
  Stop hook and container keys are refused naming a later slice; `exact` cost
  is refused (the adapter measures nothing).
- Custody: `src/custody.rs` (`CustodyLedger`) records what the harness
  launched for custodied engines (strata) and reconciles by pid identity at
  boot; engine-side custody is untrusted. Basalt rides the host tree guard and
  its own engine group instead of a sidecar entry; the witness sees the Python
  child rather than the engine grandchild, so the grandchild reads only as
  a display-only `total_diff`.

## 6. Configuration layers L1/L2/L3

- L1 import: engine-native artifacts (strata and xolotl profiles, llama flat
  launcher configs, Basalt v2 server configs, Maya L1 JSON configs) are copied in
  by an explicit operator verb, then forgotten. The sanctioned reader is the
  import bridge
  (`src/import.rs`, `strata_yaml`/`xolotl_yaml`/`llama_yaml`/`basalt_yaml`/`maya_yaml`,
  plus the refusal-only `ninfer_yaml`; CLI in `src/main.rs`):
  `simpleharn import strata <profile.json>`,
  `simpleharn import xolotl <profile.json>`,
  `simpleharn import llama <config.yaml>`,
  `simpleharn import basalt <basalt_server_config.json>`, and
  `simpleharn import maya <config.json>` emit a yaml knob block
  and, without `--apply`, touch neither the row nor the source file;
  `--apply <row.yaml>` merges the block into the live row (ruling 2026-11-03).
  `simpleharn import ninfer <legacy-script>` is a refusal-only migration door:
  it opens no script, touches no target row, emits no yaml, and returns the
  migration sentence naming `ninfer_autostart` and template mode; harness log
  sink initialization is normal process startup.
  Harness-forced fields found in L1 are reported as dropped; the serve path
  never reads an L1 file. The xolotl lane also refuses a duplicate `--vision`
  token in `args` beside its vision block and emits an explicit `gpu=false`
  when the profile omits `vision.gpu`. The llama lane reads the flat config
  through the scan reader, drops `host` and `port`, filters `extra_args`
  through the llama policy record, and merges by a named typed policy-knob list
  instead of a prefix because its typed row keys carry no prefix; when the
  config declares `name` or `model`, `--apply` replaces that row line, and when
  it omits one, the row keeps its existing line. `cpu_offload` and
  `llama_server_exe` remain row-only copy-forward keys and survive `--apply`
  byte-verbatim. The Basalt lane reads the v2 JSON through the engine's own
  version/comment rules, flattens `models[0]`, maps typed model and sampling
  legs, maps verified engine flags to `basalt_engine_args`, drops server/model
  harness-owned keys by name, refuses forbidden policy flags in `engine{}` with
  the owner sentence, and refuses server-only options in engine keys instead of
  mapping them as doors. Its
  row-only `basalt_python`, `basalt_cwd`, and `basalt_exe` keys plus `model`
  and `serve_model` are excluded from stale `basalt_*` deletion; stale keys
  outside that preserve-list delete under `--apply`. The Maya lane validates
  the external L1 JSON config through the Maya adapter doors, emits only the
  row envelope (`engine`, `serve_model`, `maya_config`, the `load_timeout`
  floor, and `maya_vision` when the config carries `vision` with the named
  conflict warning), validates config-side `vision.gpu` against the overlay word
  table with unknown values refused naming `vision.gpu`, keeps `maya_python` and
  `maya_cwd` row-only, never rewrites the L1 file, and preserves the row-only
  paths plus an existing valid `load_timeout` of 300 seconds or more under
  `--apply`; an absent, below-floor, or invalid `load_timeout` takes the floor.
  Its stale deletion names `maya_config` and `maya_vision` only; unrelated
  `maya_*` keys stay.
- L2 intent: the hand-authored per-model records in `ModelConf/*.yaml` and
  `ModelConf/*.yml`. `src/model/scan.rs` builds the typed catalog
  (`model::ModelEntry`): only regular non-symlink `*.yaml` and `*.yml` files
  (operator override 2026-11-25: `.yml` behaves exactly like `.yaml`; every
  other extension stays silently inert), identity is the file stem, a problem
  line never publishes. `src/catalog.rs` resolves names and v3.3 aliases.
  `src/model/writeback.rs` writes page edits back byte-preserving: ordering,
  comments, and unknown keys survive.
- L3 launch spec: generated from L2 plus `EnginePolicy` plus scrubbed L1;
  the harness launches only from L3 (rendered strata profile, rendered
  ninfer script, rendered llama argv). The invariant is byte-reproducibility
  from L2 + policy + L1 (see `docs/architecture/DOCTRINE.md` item 11).
- Harness config: `src/config/mod.rs` (`AppConfig`, `simpleharn.json`,
  `SIMPLEHARN_CONFIG`-aware, shared `default_config_path`). A present-but-
  invalid file fails boot per field; a missing file is materialized at first
  start by real probes (`src/config/firstrun.rs`, never overwriting an
  existing file). `AppConfig::port_claim` is the single port-namespace
  decision (DOCTRINE item 13). `control_token` is optional;
  `SIMPLEHARN_TOKEN` beats it.

## 7. Public listeners and control surface

- Four categories (`config::CategoryId`, defaults `four_defaults`): WORK
  (8708, also the control listener), RP (8709), AUX (8710, up to six slots),
  EMB (8711). Engine ports are assigned sequentially from 18109 in category
  order.
- Listener health (`src/listeners.rs`, `ListenerRegistry`): every category
  carries a verdict - `Pending`, `Serving`, or `Down` - from registry
  construction. A bind failure or dead listener marks the category `Down`,
  the harness keeps running, the tray turns red, and `main` retries the
  bind.
- HTTP surface (`src/api/mod.rs`): each category listener serves the
  OpenAI-style `POST /v1/chat/completions`, `/v1/completions`,
  `/v1/embeddings` and `GET /v1/models` (category-filtered, deliberately
  minimal - no local paths). A body naming no model targets the category's
  occupant or its `default_model`. Proxy responses stream byte-for-byte,
  SSE included.
- Control listener: `/har/status`, `/har/events` (SSE), `/har/jobs`,
  `/har/log`, `/har/models`, `POST /har/load`, `/har/unload`, `/har/rescan`,
  and the config write endpoints (full table in `docs/reference/API.md`).
  `POST /har/load` answers at the gate verdict - `202 loading`/`queued` with
  the `job` id on admit or park - and the receipt lands on the job row.
- Request guards run in fixed order (DOCTRINE item 7): Host (400), cross-site
  Origin (403), and content-type (415) refusals precede the token check
  (`401`); only the
  page assets are unauthenticated; `GET /health` is token-gated. Error codes
  come from the `ApiError` type, never from message text.
- Control page (`src/webui/mod.rs`): Pico CSS plus vanilla JavaScript
  embedded with `include_str!`; the page renders only `/har/*` JSON and
  every action is an API call.
- Tray states (`src/tray.rs`, `tray_state`): precedence red (listener down)
  > amber (no verdict after boot grace) > yellow (swap in flight) > green
  (loaded) > gray (idle). Per-job errors ride the tooltip, never the color.

## 8. Module map

| Module | Responsibility |
|---|---|
| `src/main.rs` | boot order, wiring, first-start bind supervisor, `import` CLI |
| `src/config/` | typed `simpleharn.json` schema, validation, `port_claim`, first-run probes (`firstrun.rs`) |
| `src/model/` | typed yaml rows (`mod.rs`), Fork-C scan (`scan.rs`), byte-preserving write-back (`writeback.rs`) |
| `src/catalog.rs` | model identity and alias resolution |
| `src/scheduler/` | single-writer actor and job state machine (`mod.rs`, `vocab.rs`, method-cluster child modules) |
| `src/budget.rs` | admission arithmetic, `AdmissionError`, witnesses' types |
| `src/prefetch.rs` | release-window OS-cache warm of the weight files the incoming row's launch opens (knob-gated, fire-and-forget) |
| `src/witness.rs` | NVML witness with `nvidia-smi` fallback, TTL caches |
| `src/engine/` | adapters (`llama.rs`, `strata.rs`, `basalt.rs`, `maya.rs`, `xolotl.rs`, `ninfer.rs`, `mock.rs`), `EnginePolicy` table (`policy.rs`), Fit probe (`fit.rs`) |
| `src/process.rs` | Job-Object supervision, script staging, single-instance guard, log files |
| `src/ownership.rs` | `SpawnTicket` provenance, `ContainerClaims` ledger, boot-reap rule |
| `src/custody.rs` | harness-side custody sidecar for strata launches |
| `src/import.rs` | strata, xolotl, llama, basalt, and maya config import bridge (emits yaml, merges under `--apply`) |
| `src/listeners.rs` | listener health registry and verdicts |
| `src/api/` | public and control HTTP surface, guards, proxy |
| `src/webui/` | embedded control page assets |
| `src/tray.rs` | tray view and menu |
| `src/observability.rs` | tracing init, in-memory ring, on-disk harness log |
| `src/testutil.rs` | shared test helpers |

## 9. Data flow: one load or swap

1. A client request, a page action, or a tray command arrives; the handler
   resolves the model (`catalog::resolve`) and sends a scheduler `Command`.
2. The actor moves the slot `Idle -> Admit`: it samples the witness, costs
   the load (cost ladder, section 4), and compares free VRAM minus reserve
   against the need plus in-flight bookings.
3. If short, the planner selects victims through the `evictable_by` matrix;
   a load short only on waitable sources (other loads' bookings and/or a
   release already in progress) parks for them (section 3); a release wait
   also requires every named blocker to be releasing and the floor to be
   reachable with that release; a refusal names the blockers
   (`AdmissionError` -> `AdmitFail` -> `Idle`).
4. `Quiesce -> Dispose`: victims release one at a time; each release needs
   the evidence pair (handle signaled, TCP refused); settle re-samples the
   card before the gate re-checks.
5. `Spawn`: the adapter builds the L3 `LaunchSpec`; the runtime launches it
   under its host tree guard (Job Object on Windows, session group on Linux)
   with scrubbed environment and log capture.
6. `Ready`: typed readiness probes (`Probe`) poll the engine - `/health`,
   `/v1/models`, and engine-specific flags such as the `loaded` figure that
   strata and basalt answer while weights stream.
7. `Install -> Serving`: the occupant enters the slot table, measured
   footprints fold back toward the model row, SSE pushes the new state, and
   proxy traffic streams through to the engine.

## 10. Key invariants

The binding list is `docs/architecture/DOCTRINE.md`. Architecturally
load-bearing among them: the witness is budget
truth; the scheduler is the single writer; engines obey only harness-owned
configuration; the harness launches only from L3; reaping is ownership-
scoped; a stale `(port, generation)` ticket is refused; card evidence
belongs to an operator-run window.

## 11. Where to read next

- Binding invariants: `docs/architecture/DOCTRINE.md`.
- Rulings and rationale: `docs/architecture/DECISIONS.md`.
- User-facing behavior and quick start: `README.md`. Config keys:
  `docs/reference/CONFIG.md`. HTTP table: `docs/reference/API.md`. Model
  schema: `docs/reference/MODELS.md`.
- Historical design record (not a current spec): `DESIGN.md`.
- Coding and documentation standards: `docs/process/ENGINEERING.md`.

## 12. Verification notes

Claims here were checked against `src/` and `Cargo.toml`. Two classes are
Unverified in this repository because the code lives outside it: the strata
server's flag precedence over profile keys (documented in
`docs/reference/MODELS.md`), and engine-side log formats the ninfer parser
reads (documented in `docs/reference/MODELS.md`, exercised by tests against
captured fixtures). Machine-local facts (live
services, protected ports, card windows) live in `HANDOFF.md` and are out
of scope for a durable document.
