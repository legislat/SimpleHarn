---
title: Changelog
owner: operator
status: active
audience: [user, maintainer]
source_of_truth_for: [release history]
last_reviewed: 2026-12-29
review_trigger: release
---

# Changelog

Up: `docs/DOCS_README.md`. Release history of SimpleHarn. Older entries keep the product
names they shipped with. The format follows Keep a Changelog. Versions follow Semantic
Versioning; an urgent hotfix may add a fourth tag segment while the crate version stays
three-part (see `docs/process/GIT_WORKFLOW.md`).

Rule: no tag without a dated entry here and a matching `Cargo.toml` version.

The release steps live in `docs/process/GIT_WORKFLOW.md`.

Entry policy: an entry records user-visible impact — behavior, config keys, API
shape, artifact health. Internal work (review sweeps, test moves, doc gates,
process changes) stays out; the decision ledger and the commit log hold it.
Every release names its upgrade urgency, and a breaking change is named as one.
The GitHub release body renders from the version entry.

Errata (operator ruling 2026-12-08): a GitHub release body may add exactly one
blockquote errata or advisory block, marked as text added after the release, and the
advisory states the same fact the entry states or amends. A historical entry made
factually wrong by a later retro-edit receives an appended erratum line, forward-only,
naming the damage and its date. No shipped bullet is rewritten and no release is
re-tagged.

## v1.7.2 - 2026-12-29

Upgrade urgency: LOW for existing single-card configurations; the GPU pool is
opt-in. The MVP is implemented cardless and verified by the two-card card
window. Model split is not included.

### Added

- `gpu_mode: pool` enables the configured `gpus[]` card array. Each card has a
  stable `id` (GPU UUID or PCI bus ID), an advisory `role` (`compute` or
  `display`), an optional `reserve_gb` that falls back to `vram_reserve_gb`,
  `allow_inference`, and `enabled`. Pool mode requires at least two enabled
  cards. Unknown, duplicate, disabled, display-only, and unresolved bindings
  refuse by name.
- Model rows accept the harness-owned `gpu` placement key: `auto` selects one
  eligible card, and one stable card ID pins one card. List bindings refuse
  because split models are not included in the MVP. In pool mode an
  engine-side placement conflict refuses by name.
- Pool mode samples each card with its own witness and ledger. Admission reads
  the target card's total, reserve, used, and in-flight bookings. It never sums
  free VRAM across cards. A victim on another card supplies no credit.
- Auto placement picks one eligible card deterministically from the enabled
  pool. It prefers the configured-total match, no display output, largest
  total, then UUID and index.
- Engine pinning uses the target card. Process children receive the target
  card in `CUDA_VISIBLE_DEVICES` and `CUDA_DEVICE_ORDER=PCI_BUS_ID`. Maya
  normalizes a zero selector; a nonzero scalar or any list other than `[0]`
  refuses in pool mode. Ninfer rewrites its container device slot to the target
  card's physical index; a nonzero or multi-device selector refuses in pool
  mode.
- `/har/status` keeps the legacy `mem` fields and adds `mem.cards[]` with each
  card's stable id, role/display, reserve, booked and in-flight figures,
  observed used memory, attribution, source, and unavailable code. The control
  page renders one VRAM bar per card and keeps the legacy single bar when
  `mem.cards[]` is absent.
- Pool card badges use the NVML index and short card model name in one
  `GPU<index>-RTX-<number>-<variant>` style (for example `GPU1-RTX-5000-PRO`
  and `GPU0-RTX-5070-TI`) instead of the full UUID. `mem.cards[]` carries the
  resolved NVML `index` and model `name` beside the stable id; the stable id
  remains the SSE DOM key. Card and RAM bars share one label/bar/value grid
  track so every bar starts and ends on the same axis; RAM uses the same badge
  style as the GPU labels. Admission refusals and job logs use the same short
  card label, with the stable configured id as the unresolved-card fallback.

### Changed

- Pool mode uses the configured card pool instead of `vram_total_gb` for
  per-card totals. `vram_total_gb` stays the legacy single-card ceiling.
- Device pinning in pool mode resolves the target card ID. A missing card fails
  closed instead of borrowing another card's reading.

### Fixed

- CPU-resident rows (`cpu_offload: true`) load in pool mode without requiring a
  GPU target card or receiving a CUDA pin.
- Auto placement counts same-card evictable victims before refusing a
  non-whole load. A WORK request can evict RP/AUX holders on the target card
  instead of failing with a placement refusal while those victims still hold
  the VRAM.
- Basalt rows with `basalt_parallel: 1` omit the staged model-entry
  `max-running` key; Basalt 0.12.0 GLM rows accept the config and the server
  uses its default one slot. Values above `1` still render `max-running`.
- The lockfile moves `field-offset` from the yanked `0.3.6` release to `0.3.8`,
  restoring the `deny` pass.

Security: none

## v1.7.1 - 2026-12-26

Upgrade urgency: MEDIUM for existing multi-GPU configurations that rely on
`device_index`; LOW otherwise.

### Added

- `gpu_mode` selects one card for witness sampling and engine pinning. `single_auto` is the default and `single_manual` keeps `device_index`. Auto selection prefers the configured total, then the inactive display card, then the largest card, with a stable tie-break. Process engine children receive the selected card in `CUDA_VISIBLE_DEVICES` and `CUDA_DEVICE_ORDER=PCI_BUS_ID`. Maya's staged config `gpu` selector is normalized to the pinned child's visible index `0`, and Ninfer rewrites its container device mapping to the selected physical index. The scope stays single-card: no pooling, no split model, and no second-card UI. Existing configs with `device_index` must set `gpu_mode: single_manual` to preserve the old selector.

### Changed

- `single_auto` is now the default selection when `gpu_mode` is absent. This is breaking for existing multi-GPU configurations that rely on `device_index`; set `gpu_mode: single_manual` to preserve the old selector.

Fixed: none

Security: none

## v1.7.0 - 2026-12-21

Upgrade urgency: MEDIUM for deployments on untrusted input, because the dependency
refresh fixes raw-value advisories; LOW otherwise. The import lanes and control-page
fixes are additive and change no admission rule.

### Added

- The control page now sets an idle auto-unload timer for each category. The
  category tab carries a YES/NO switch and minutes plus seconds fields, with
  10 minutes as the prefill. The value writes back to `idle_timeout_s` in
  `simpleharn.json` and applies to the running sweep after the write lands. A
  live request holds the sweep off, and the request's end restarts the idle
  clock. `0` disables the timer.
- `simpleharn import strata` now maps the profile keys `aliases` and
  `reasoning_budget_tokens` to the row keys `strata_aliases` and
  `strata_reasoning_budget`.
- `simpleharn import xolotl <profile.json>` now maps a manual Xolotl profile
  to the `xolotl_*` row keys. `--apply <row.yaml>` preserves `xolotl_python`,
  `xolotl_launcher`, and `xolotl_profile_extra`, replaces the emitted keys,
  and deletes stale `xolotl_*` keys. A `vision` block without `gpu` imports
  as `gpu=false`, and a duplicate `--vision` token in `args` beside the
  block is refused.
- `simpleharn import llama <config.yaml>` now maps a flat llama.cpp launcher
  config to the llama row keys, drops `host` and `port`, and filters
  `extra_args` through the llama policy record. `--apply <row.yaml>` replaces
  the emitted keys, deletes stale typed llama policy knobs the config no
  longer declares, keeps the row's `name` and `model` lines when the config
  omits those keys, and preserves `cpu_offload`, `llama_server_exe`, unrelated
  row fields, comments, and key order byte-verbatim. The emitted header guides
  the operator to copy the row-only `cpu_offload` and `llama_server_exe` lines
  from the old row.
- `simpleharn import basalt <basalt_server_config.json>` now maps a Basalt v2
  server config to the Basalt row keys. The verb flattens `models[0]` with the
  engine's key normalization, maps model, alias, slot, vision, and sampling
  legs, and maps verified engine flags to `basalt_engine_args`; duplicate
  normalized alias spellings refuse. Harness-owned keys in the server and model
  sections (`server.host`, `server.port`, `models[0].gpu`, idle unload, fit max
  tokens, and policy-owned server/model keys) are dropped by name; policy-owned
  flags in `engine{}` refuse with the owner sentence, and server-only options
  such as `more-samplers` refuse in `engine{}` and `models[0]`. `--apply <row.yaml>`
  preserves `basalt_python`, `basalt_cwd`, `basalt_exe`, `model`, and
  `serve_model`, deletes stale `basalt_*` keys outside that preserve-list, and
  keeps unrelated row fields, comments, and key order. A v1 config, malformed
  or unreadable config, foreign sampling key, or forbidden engine flag refuses
  by name and writes nothing.
- `simpleharn import maya <config.json>` now validates a Project Maya L1 JSON
  config through the Maya adapter doors and emits the Maya row envelope:
  `engine: maya`, `serve_model` equal to the config `model_name`, `maya_config`
  as the absolute config path, and `load_timeout: 300` as the floor. The verb
  emits `maya_vision` when the config carries a `vision` object and reports the
  named conflict with the unchanged config-side vision block; a config-side
  `vision.gpu` accepts a boolean or the overlay words, an absent value emits
  `true`, and an unknown value refuses naming `vision.gpu`. A config without
  `vision` emits no overlay or conflict. `maya_python` and `maya_cwd` are
  row-only keys to copy from the old row, and the config `exe` is the native
  engine binary. Legal config `env` names pass, while harness-owned, illegal,
  NUL, and non-scalar entries refuse by name. The config file is never rewritten.
  `--apply <row.yaml>` requires a Maya row, preserves `maya_python`, `maya_cwd`,
  and an existing valid `load_timeout` of 300 seconds or more, fills an absent,
  below-floor, or invalid `load_timeout` with the floor, deletes stale
  `maya_vision` when the config omits `vision`, keeps unrelated fields,
  comments, and key order, and never opens or rewrites the config file.
- `simpleharn import ninfer <legacy-script>` is now a refusal-only verb for the
  removed legacy ninfer autostart path. It refuses with the migration sentence
  naming `ninfer_autostart` and template mode, opens no script, touches no
  target row, and emits no yaml; harness log sink initialization is normal
  process startup. Missing, empty, malformed, and `--apply` argument shapes
  refuse with the same migration reason and exit with a non-zero code.

### Fixed

- The control page's idle auto-unload minute and second number fields use a
  compact height, and the checkbox is vertically aligned with those fields.
- The llama Fit probe now resolves the platform-native `llama-fit-params`
  calculator on Linux (`llama-fit-params.exe` on Windows), so
  `engines.llama.fit_probe` finds the sibling tool instead of warning and
  leaving rows on the cost ladder.
- The harness log sink no longer counts lock contention as a write failure.
  The one-time write-failure warning and the `log_write_failures` count appear
  only on serialization or `write_all` errors.

### Security

- The dependency audit is clean again. The lockfile moves serde_json to
  1.0.157, which fixes the raw-value advisories RUSTSEC-2026-0649 and
  RUSTSEC-2026-0650. It also moves pin-project-lite to 0.2.19, which
  replaces a yanked release.
- The serde, serde_core, and serde_derive crates move to 1.0.230, past the
  yanked 1.0.229 release.

Changed: none

## v1.6.0 - 2026-12-07

Upgrade urgency: HIGH for Linux and headless deployments — every earlier Linux
artifact bound its listeners and exited at uptime zero (see Fixed). Recommended
for Windows users.

### Added

- The harness now compiles an `engine: foreign` adapter: one row can launch an
  arbitrary engine program under the same supervision as a typed engine. The
  config key `allow_foreign_engine` (default `false`) registers it, and boot
  warns when it is registered. The argv renders with no shell from
  `foreign_args` and the closed placeholder set `{host}`, `{port}`,
  `{key-file}`, `{model}`, `{model-dir}`. The bind stays loopback. The port is
  the harness slot. `--host`, `--port`, `--api-key`, `--model`, and
  `--model-id` refuse by exact name and by strict abbreviation. The key file
  is validated by shape (`<word>.key` directly under a `.simpleharn/keys`
  directory). The harness never reads it. Stop-hook and container keys are
  refused, naming the key and the later slice.
- The typed ninfer row key `ninfer_context_capacity` carries the context
  pool for engine images that replaced `--kv-capacity` with
  `--context-capacity` (master commit `22c225b0`). A row needs a byte size
  (`512MiB`, `1.5G`, or a bare byte count) or the word `auto`. The launch
  stamp folds the declared capacity into the profile identity, so an edit
  still voids a stored engine figure.
- The witness device index is a config key: `device_index` (default `0`)
  scopes both the NVML device and `nvidia-smi -i`. An out-of-range index
  fails closed at boot, and the value is stamped on write-back.

### Changed

- Before a ninfer load the harness now probes the image's own serve
  `--help` and caches the answer by image ID. A newer image gets
  `--context-capacity` from `ninfer_context_capacity`; the legacy fork
  keeps the historic `--kv-capacity` render byte for byte. Help that
  names neither capacity flag refuses the load and names the image. The
  probe runs only at a load, never at boot, and a probe failure never
  falls back to a guessed dialect.
- `--context-capacity` joined the harness-owned ninfer serve flags, so a
  serve arg can no longer resize the pool the booking measured.
  `--host-context-mib` and `--host-cache-capacity` stay open engine
  options.
- The Basalt adapter renders the slot count as the v0.7.0 model-entry key
  `max-running`. The row key stays `basalt_parallel`, and the default stays `1`.
  The harness refuses `--max-running` through `basalt_engine_args`. The old
  `--parallel` flag stays refused.
- `POST /har/load` answers at the gate verdict, not at readiness. Admit or park
  answers `202` with `status` `loading` or `queued` and the `job` id; the
  receipt then rides `GET /har/jobs/{id}` until the row is `terminal`. A repeat
  of an in-flight load answers `202` naming the same job. A model that already
  serves keeps its `200`. A named refusal still answers inline, in the same
  envelope. The job row carries the receipt `port` and `serve_id` when the
  install had them. A client that needs readiness polls the row; no client
  must hold the connection open until the engine serves.
- A Windows console Ctrl+C or Ctrl+Break requests the same clean shutdown the
  tray Exit uses, so the harness unwinds through the bounded shutdown watch
  instead of taking the OS hard stop. Ctrl+Close still takes the OS default;
  the kill-on-close job reaps the engines either way.
- The admission gate carries the ruled same-slot pre-refusal and the witness
  fail-closed guards: a non-finite or negative witness reading refuses before
  any spawn, and an unreachable need names its protected holder before any
  release.
- The floor projection may now credit a victim that is the only booked GPU
  resident at max(booked, card holds minus other installed bookings),
  bounded by the live witness and never counting foreign or unattributable
  bytes. It is a projection, never a booking. The physical gate, the
  settle re-gate, the in-flight debit rule, and ledger-only mode stay
  unchanged.
- A timed-out fit probe retries once inside a 30 s deadline, and the probe
  result carries the failure class.
- The NInfer memory report books the `weights ready` line plus the split
  rank/device runtime figure as weights plus runtime, and keeps host lines out
  of the booking.

### Fixed

- Headless and no-tray builds dropped the only shutdown sender before the run,
  so they bound every listener and exited `SUCCESS` at uptime zero. This
  affected every Linux artifact shipped before this release (nine tarballs).
  The sender now lives for the whole run, the packaged Linux binary and a
  headless Windows build are served and signalled in the release pipeline
  before they ship, and the smoke fails by name if the serve was a drain-window
  illusion.
- A tray-feature binary whose tray cannot be built now logs the failure and
  keeps serving headless instead of exiting after a brief serve.
- A shutdown stuck in blocking I/O now exits within a 15 s deadline instead of
  hanging while its children live under the job handle.
- The Origin and JSON content-type gates cover every non-safe method: a
  PUT/DELETE with a cross-site Origin answers `403` and a non-JSON body answers
  `415` instead of reaching the token stage.
- The bind-posture re-check is a real release check: a non-loopback bind without
  a token fails boot in every build instead of a debug-only assert.
- `--config` is refused for the llama engine in every spelling through the
  engine args.
- A held engine port is refused before spawn, naming the holder, instead of
  failing later inside the engine start.
- Config and row publication retry a transient Windows sharing lock (3
  attempts, 25 ms) instead of reporting a false `RenameFailed`.

Tag: `v1.6.0`. Commit: `d0110ff` (release prep). Artifacts (published):
`simpleharn.exe` SHA256
`FF3FBFB7F85C1511EEC990E7A67E2E6A0CF80D4D2E0AFEAEDAEA86823668CDDF`, zip
`SimpleHarn-1.6.0-win-x64.zip` SHA256
`808DBD73E8441D3BE283B53F67B0141FE4298A0849BDC2AF7A288EEA4126A4B8`, linux
`SimpleHarn-1.6.0-linux-x64.tar.gz` SHA256
`9483bcfce412aa37374eb2b38f897200a726c7553b8475a884a918fc93c4b7e5`.

## v1.5.2 - 2026-11-25

### Added

- A typed `maya_vision` row block carries the Maya vision settings (a closed
  key set of exe, mmproj, model, gpu) as row data: the harness renders it into
  the staged profile, refuses an engine-side vision object as a named conflict
  before any path check, and keeps the previous check when no overlay is set.

### Changed

- A swap that meets an in-progress release parks the load and waits for the
  release instead of failing. The release park needs every named blocker to be
  releasing and the floor reachable with the release credit; a committed
  release is a planner blocker and never a victim, and the refusal's
  unreleasable figure credits the release. The in-flight booking park is
  unchanged.
- Strata defaults and the shipped fp4local rows repoint to the Strata 0.2.19
  terminal layout (the terminal venv interpreter and cwd) so `-m serve.server`
  resolves; model paths, the nvfp4 fork, and unrelated rows are untouched.
- A named 503 refusal no longer writes an ERROR line on the HTTP trace: the
  scheduler's WARN refusal stays the visible record and the trace failure line
  drops to DEBUG.
- Scheduler invariant violations now answer the refused command with `500`
  `invariant_violation` instead of stopping the actor. The client receives
  generic wording, while the detailed reason stays in the harness log.
- Basalt launches render the v2 config the current server requires, and the
  alias and pool size ride that config instead of argv, so updated Basalt
  servers launch again.
- Maya configs pass the engine settings in their `env` block under the names
  Maya documents (`MAYA_*`, `HY4_*`, `DS4_*`, `IK2_*`, and the older `STRATA_*`
  fallbacks) instead of refusing everything outside `MAYA_*`. The harness-owned
  process environment (path, scratch, interpreter setup, GPU selection, loader
  control) is still refused by name, and an illegal env name or value is
  refused at the scan. A Hy4-Flash config that sets `HY4_DENSE_MAX` now scans
  and loads.
- Model scans now accept `.yml` rows the same way they accept `.yaml` rows
  (operator override 2026-11-25): a regular, non-symlink `.yml` file publishes
  as an entry or a named scan problem, case-insensitive; an `m.yaml`/`m.yml`
  pair on one stem reports the existing duplicate-name refusal; and write-back
  keeps the row's own extension. Every other extension stays silently inert.

Tag: `v1.5.2`. Commit: `8843bc7` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-25, SHA256
`6B5630C9A39B05C74481FEF3397E7F01F5D2172850F04C5F4B84DB40FA9AF672`, zip
`SimpleHarn-1.5.2-win-x64.zip` SHA256
`AC31C2ADD5FF8AB65BE77AD87A2F1DF75C4AABE5859D9261ED11E4F5B13A1441`.

## v1.5.1.6 - 2026-11-16

### Added

- `simpleharn --version` prints the crate version and the embedded release tag
  without reading config or binding a listener.
- Xolotl `xolotl_vision`, `xolotl_parallel`, and `xolotl_profile_extra`; Strata
  `strata_aliases`, `strata_reasoning_budget`, and `strata_profile_extra`;
  Basalt `basalt_sampling`; and a multi-pair `ninfer_env` list.

### Changed

- `/har/status` memory states `total_basis` (`measured` or `configured`) and always
  carries `configured_total_gb`. A dead witness reports `source: "unavailable"`
  with a closed `unavailable_code`; the detailed OS reason stays in the harness
  log. The page shows the configured budget as a labelled figure, never as an
  observed card bar.
- A stopped scheduler actor is now explicit: `/har/status` answers `200` with
  `scheduler_state: "down"` and a restart remedy, commands answer `503`
  `scheduler_unavailable`, and the page shows a persistent banner. The same
  response shape names the configured total beside its basis.
- Admission invariants now have a named cardless conformance target,
  `cargo test --test admission_conformance`: witness outage, in-flight booking
  debit, victim credit, eviction order, and unreachable-floor refusal. The card
  suite remains the hardware proof.
- Llama `extra_args` is a policy-filtered passthrough for every non-forced
  engine flag; a new reviewed knob no longer needs an adapter change.
  `jinja: false` now emits `--no-jinja`.
- The Windows zip is built in tag CI on `windows-2025` and handed to the publish
  wrapper; `simpleharn --version` proves the embedded tag. Windows builds are
  not byte-reproducible (MSVC PE timestamp/debug directory), so the published
  artifact is verified by `SHA256SUMS.txt`.

Tag: `v1.5.1.6`. Commit: `62f78af` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-16, SHA256
`160511E407060FF39D1D5E7D3551A4602427ED544D237B52C38CFDB6B490864E`, zip
`SimpleHarn-1.5.1.6-win-x64.zip` SHA256
`39EE02E522EF7077AB1887E2A071F2441A4D1BA11293A04184BC94DF4E89AE3B`.

## v1.5.1.5 - 2026-11-10

### Changed

- A load that is short only because another load's booking is counted on top of
  the memory that load already holds now waits for it instead of failing. The
  request keeps its row, parks on its free slot and is re-gated the moment the
  blocking load reports serving; when the card then cannot hold it (foreign
  memory, or an unreachable launch floor) it takes the normal named refusal.
  Paper bookings are never credited as physical memory, so a load the card truly
  cannot hold still fails rather than waiting forever.

Tag: `v1.5.1.5`. Commit: `6673d7a` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-10, SHA256
`430ECF9DB3723C543179473E795782C8CBB3B88D02250EA2F4E814B1D3038D44`, zip
`SimpleHarn-1.5.1.5-win-x64.zip` SHA256
`E554BA759651B450333C6BBEB6161DD32C5D5E5903529AA84A7113ACD71A1187`.

## v1.5.1.4 - 2026-11-10

### Fixed

- A repeated load for a model that is already waiting for a busy slot now joins
  that queued load instead of superseding it. The duplicate request shares the
  one job and its outcome, so the ledger shows one row rather than a cancelled
  attempt followed by a fresh one; a load for a different model still supersedes
  the queued one, which remains by design. The duplicate caller waits through the
  same load as the first, exactly as a repeat that arrives while the model is
  loading.

Tag: `v1.5.1.4`. Commit: `3782a3a` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-10, SHA256
`62F22AC145F6F87805B0569CC240F04661411D2C63C8805B466342F36DD60B95`, zip
`SimpleHarn-1.5.1.4-win-x64.zip` SHA256
`8453DC70BDE31944C455782747516798B6D9E225F358BB75673DD00EE3A3C313`.

## v1.5.1.3 - 2026-11-10

### Changed

- Errors appear once. A failed action shows a dismissible banner in flow
  between the tab strip and the model table, and a refusal the server already
  recorded stays in its job row instead of appearing twice. The page no longer
  renders the separate `last fault:` headline, and retries that fail the same
  way print the reason once, with later rows marked "same reason as above".
  The banner is opaque, so it can never paint its text over the page.

Tag: `v1.5.1.3`. Commit: `62e9b17` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-10, SHA256
`C965DF6CB9D9810CC4407ABEE576AE9E9568685BC393EC275E1B5F2EAEAF0C8C`, zip
`SimpleHarn-1.5.1.3-win-x64.zip` SHA256
`236DE087A1EADD15A8630C5A81D2BC269BC85C3EF85FEFB05C149AA4EC5D8C0F`.

## v1.5.1.2 - 2026-11-10

### Added

- Release identity beside the crate version: a build made from a tagged clean
  source tree embeds its exact tag, and an untagged or dirty build reports
  none. `/har/status` now carries `release` next to `version` (null when the
  build has no identity), the boot banner logs it beside the version, and the
  control page header shows it when one exists.

Tag: `v1.5.1.2`. Commit: `5e7bd66` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-10, SHA256
`E85814AABFCE0C050DCC424C841F3E10DFA1FF2AEAFEC099D391AE0930662E46`, zip
`SimpleHarn-1.5.1.2-win-x64.zip` SHA256
`4FB8F0E0AB1B39B00290605307DEBE1DCB833C0A6AC96EC5C7B61FFFAFEAFF94`.

## v1.5.1.1 - 2026-11-10

The fourth tag segment is the hotfix counter (`docs/process/GIT_WORKFLOW.md`):
this release accompanies crate version `1.5.1`, which stays three-part.

### Changed

- Linux artifact portability: the release artifact now builds in a pinned
  manylinux2014 container base and runs on glibc 2.16 and newer instead of
  glibc 2.39. The release workflow measures the floor on every artifact and
  fails above the documented value. A fully static musl artifact was probed
  and is not shipped: the probed static-pie musl build answered `Dynamic
  loading not supported` for `libnvidia-ml.so.1` and could not read the card
  through NVML.
- Release tags may carry a fourth hotfix segment; the release checker, the
  doc-facts checker, and the asset builder accept `v<major>.<minor>.<patch>.<hotfix>`.
- The comment-gate sweep across the source tree and the comment checker.
- The card suite runs with its test token.
- Release tooling accepts a fourth hotfix segment and refuses `.0` in both
  scripts, the card suite declares `-ReuseStaged`, and the task-schema checker
  carries a frozen grandfather list for the 26 legacy task files.

### Fixed

- The lock-path and documentation fixes landed after v1.5.1.

Tag: `v1.5.1.1`. Commit: `4a69cd0` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-10, SHA256
`2629C582C2334561D0340612687DC990EB1BEF49D7E06A9DD001FCDFD967E97C`, zip
`SimpleHarn-1.5.1.1-win-x64.zip` SHA256
`D99ED52B219B95CD1782999EB2EB47F2EA2ED46B328B93C0F90E6A0B81CB7763`.

## v1.5.1 - 2026-11-10

### Fixed

- The fatal-error console hold now also requires a visible console window. The
  hidden `SimpleHarn.vbs` launcher allocates a console with no window, so the
  terminal test alone waited on an invisible prompt while holding the
  single-instance lock; a hidden launch now exits at once, exactly as before the
  hold existed. A redirect, a service supervisor, and a hidden window all
  return immediately.
- A slot that is still loading no longer renders as a serving row. The dot, the
  row wash and the Unload/Load action now follow `slots[].state`, so a load in
  flight shows `Loading…` and claims no resident; a payload without `state`
  renders exactly as it did.
- The selected tab keeps the pinned matte olive border. The checked cost
  figures moved to their own ink token (`#536542` in light, the olive in dark)
  instead of darkening the pinned accent.
- The idle tabs, row buttons and selects keep their calm chrome in both themes:
  the checked-box and scrollbar rules stay unscoped, and the tests now pin that
  absence instead of a substring that a theme-scoped copy would satisfy.

### Changed

- The control page, shipped in v1.5.0 and recorded here after the fact: a
  serving row carries a start-edge bar and a full-row wash with its launch
  stamp in secondary ink; `Ctx` and `Cost` align right with tabular figures;
  every model header carries `scope="col"`; rows take a zebra and hover tint;
  and dark mode paints its chrome from a muted slate instead of the saturated
  primary blue.

Tag: `v1.5.1`. Commit: `1009b5b` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-10, SHA256
`6306A0A9424498FF3ABD52BE2B759ACB9A27145CA30CD2008FB4BA3A57AA6C4C`, zip
`SimpleHarn-1.5.1-win-x64.zip` SHA256
`276D65D2B7EC0294A135E9FADED93C767B6AB05C6E4BCB74FD6D30E7D00EDBC9`.

## v1.5.0 - 2026-11-09

### Added

- **Linux port (headless).** The platform seam now has a Linux side:
  `/proc/<pid>/stat` identity with a boot-id stamp in custody, `setsid` plus
  `killpg` trees, a `flock` single instance and a `/proc/meminfo` RAM witness.
  Every engine row carries its host platforms; ninfer lists both and runs its
  container inside the distro without the `wsl.exe` hop. llama, strata, basalt,
  maya and xolotl serve on Linux from the Windows stores through `/mnt`, and the
  Windows-authored card legs have a bash runner in the private handoff release-card suite.
  CI adds ubuntu check/test/clippy/fmt and Linux MSRV legs; the tag workflow
  builds a Linux artifact.
- New engine `xolotl`: the harness supervises the Xolotl DeepSeek-V4.1-Flash
  GSQ serve (`ds41_generate.exe` behind the `serve_ds41.py` shim) as one 256K
  row. It launches `python -I <launcher> --engine strata --host 127.0.0.1
  --config <staged> --port <slot>`, renders and stages its own serve profile
  from the `xolotl_*` row knobs under `.simpleharn\xolotl-profiles`, refuses a
  row that names a path the disk lacks (engine, launcher, weights, `--engram`
  entries, `--rank`, a DSpark sidecar) at scan and spec by path, reuses the
  Strata `/health` `loaded` readiness and `/metrics` `engine`-block booking,
  and admits the row as a whole-card greedy resident with the expert-offload
  host-RAM drain. The launch rides the custody sidecar like strata. Row keys
  and the setup recipe are in `docs/reference/MODELS.md` and
  `docs/reference/ENGINE-RECIPES.md`.

### Changed

- The harness no longer publishes an unauthenticated control plane. Boot now
  refuses a bind address that is not loopback when no control token is set,
  and the refusal names both remedies. Set `control_token` or the
  `SIMPLEHARN_TOKEN` environment variable to publish to the local network
  with the token guarding every route. To keep the previous open-bind
  behavior on purpose, set the new config key
  `allow_unauthenticated_network_bind` to `true`; the harness then boots and
  keeps warning on the control page that the bind is open and outside the
  supported posture. The key defaults to `false`; loopback boots and
  token-guarded boots are unchanged.

### Fixed

- A fatal boot error now keeps an interactive console window open and waits for
  Enter, so a double-clicked exe shows the reason instead of closing. Redirected
  output, the `SimpleHarn.vbs` launcher, and service supervisors are unchanged:
  they never wait on the prompt.
- A load that misses its readiness deadline now answers its own code,
  `readiness_timeout` (HTTP 502), and names the deadline in the message — for
  example `readiness deadline 300 s exceeded; the engine did not answer the
  health probe`. The probe's own text — the engine URL, the reqwest error, the
  container publish annotation — stays in the harness log, like every other
  harness failure class. Every other load failure keeps its current class: an
  engine that never becomes ready for another reason, a live-but-slow engine,
  and a forward whose connection merely closed all stay `upstream`.
- A proxied request that witnesses its serving engine's port refuse two
  connections (the crash-retry's reload then refuses too) now terminalizes
  what it witnessed: the slot frees through the standard confirmed release,
  the owning load row leaves `Serving`, and `/har/status` and the ledger stop
  claiming a dead resident — the release row names the cause `engine died`.
  The first refusal still takes the T10.1 crash-retry unchanged; timeouts and
  plain forward failures still never reap, and the report names exactly one
  model, category and refused port, so no other resident is touched.

Tag: `v1.5.0`. Commit: `8c20550` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-09, SHA256
`7F3296E5FDE7E21C30D261DDE3C412CDA7628DB0E585C5F4E4E617CB1FBC9A2A`, zip
`SimpleHarn-1.5.0-win-x64.zip` SHA256
`EF1B6B1713BD800E687EBC6F7AE76B74DA88A39CA02920EFB8F58919D4D1E73D`.

## v1.4.0 - 2026-11-07

### Added

- The control page shows a persistent warning banner at the top of the page
  when the harness boots with config warnings, for example a LAN bind with no
  control token. The banner names the harness reason verbatim; the operator no
  longer opens the harness log to see it.
- A llama row may set `llama_server_exe` to run its own llama.cpp fork. The
  path is an absolute path to an existing `llama-server.exe` used only by that
  row; the working directory follows the executable's parent.

### Changed

- The harness no longer embeds a llama.cpp install path. `llama_server_exe` is
  an optional global default; first start detects and records a
  `llama-server.exe` found on PATH. A llama load with no configured and no
  detected binary refuses with a named reason.
- The build toolchain is pinned (`rust-toolchain.toml`, Rust 1.98.1) and the
  crate declares MSRV 1.88 (`rust-version`). CI builds the pinned gate, checks
  the MSRV, runs the cargo-deny policy, and Dependabot updates Cargo and
  Actions weekly.
- Documented as a design choice: the harness scans only `ModelConf/*.yaml` and
  never model directories. Model rows stay hand-written (`MODELS.md`).
- Dependencies updated: nvml-wrapper 0.13, reqwest 0.13, tower-http 0.7,
  base64 0.23. The card witness reads the NVML v2 memory report, so witness
  figures may shift slightly.

### Fixed

- A same-slot replacement of a greedy model now admits when it physically
  fits. The release credit is the larger of the resident's nominal booking and
  the footprint its own running spawn measured; once that measurement lands,
  the swap clears the floor and the victim releases first. Before the first
  measurement lands the nominal booking still governs, and the paper refusal
  is unchanged.

Tag: `v1.4.0`. Commit: `4978343` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-07, SHA256
`284FD5708BDBAEB7C406255B670CE7290BB2677385F5D725B0AE1DA44588E33E`, zip
`SimpleHarn-1.4.0-win-x64.zip` SHA256
`5735531E40FA0007CAD0D5D3571D17E53D7039D00401490DE449F477A056FCCA`.

## v1.3.4 - 2026-11-06

### Fixed

- The slot pill keeps the departing occupant, the `releasing` state and a live
  Unload action while a release drain is in flight, instead of showing an empty
  or loading look.
- A superseded load shows the ledger reason verbatim; a cancel now uses muted
  ink, while a real refusal keeps the fault-red error style.

Tag: `v1.3.4`. Commit: `6adfb85` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-06, SHA256
`AF799E81B7F3FCD7689C34AADFDB26C84126A715B01F25635193BC6C1B46B441`, zip
`SimpleHarn-1.3.4-win-x64.zip` SHA256
`61E663A5A7E88FE432861C1726C8011905437792A135F682FDF8DF3234607F13`.

## v1.3.3 - 2026-11-06

### Added

- `docs/reference/ENGINE-RECIPES.md`: minimal per-engine setup for llama.cpp,
  Strata, Basalt, Project Maya, and NInferno, each with an installed-engine
  wiring path and a fresh-install path.

### Fixed

- The job ledger keeps every live row, the load row of each installed
  occupant, and the newest 200 terminal rows; `/har/status` `jobs` stays
  bounded over long uptimes. An aged id answers unknown on the job and
  cancel routes.
- An admit no longer stats the model file on the scheduler turn. A cached
  fit projection is voided by the fingerprint the last scan or probe actually
  read; a silent rewrite is caught at the next scan or probe, and the
  physical gate stays the witness.
- Repeated failed rescans leave one `catalog_errors` row per reason; the next
  successful scan replaces the set with that scan's own errors.
- A descendant walk that stops at the 4,096-pid cap is refused as a RAM or
  measurement sample instead of being booked as complete.
- `GET /har/log` answers `400 bad_request` for a `limit` that is present but
  not a whole number, instead of silently using the default.

Tag: `v1.3.3`. Commit: `51c29f4` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-06, SHA256
`1F6C66176DE2B72EF6A5E6D1CBF5596601FC6388ABFA24ED42E8D7668F790F9F`, zip
`SimpleHarn-1.3.3-win-x64.zip` SHA256
`2B480B73D958C4DDE3C8D1D65D00D5A6C9C1C5D157DE4D4794F54E82BFE6B2BB`.

## v1.3.2 - 2026-11-06

### Added

- Project Maya engines: an `engine: maya` row names `maya_python`,
  `maya_cwd`, `maya_config`, and `serve_model`, and it requires a
  `load_timeout` of 300 s or more. The harness launches `serve.server`
  headless (never the `maya.py` launcher) and forces the loopback bind, the
  slot port, and `--idle-unload 0`. It launches only a scrubbed copy of the
  operator config: the harness strips `host`, `port`, `api_key`,
  `idle_unload_s`, and `cors_origins`, forces `model_management` off, and
  stages the bytes content-addressed under `.simpleharn/maya-profiles`.
  `cost: greedy` is the honest class, the launch floor is the gate, and
  `exact` is refused.
- `expert_offload_evict_cpu_above_gb` (default 4.0, `0` disables): a
  `cost: greedy` admit on an expert-offload engine (`strata`, `basalt`,
  `maya`) drains every CPU-resident row whose booked host RAM is above the
  threshold, largest first, through the confirmed release and the RAM settle
  before the spawn. Rows at the threshold, GPU residents, and protected rows
  stay; a skipped row never refuses the load.
- The control page names the running build: `SimpleHarn v<version>` in the
  header, the browser tab, and the footer, read from `/har/status.version`.
  An absent version renders the bare name.
- The release package ships `SimpleHarn.vbs` for a hidden manual launch
  (window style 0); running the console binary directly remains the
  diagnostic path.

### Fixed

- `/har/models` reports the digits-only `--max-context` figure captured from
  a maya row's L1 config at scan, in both spellings; a config with no token
  answers `null`.
- A Maya staged render's sidecars prune with the render inside the keep-N
  bound; orphan sidecars are removed. The shared `vision-memory.json` and
  savings ledger stay.

## v1.3.1 - 2026-11-05

### Added

- Two container log-rotation knobs the harness renders into every ninfer
  launch script: `ninfer_log_max_size_mib` (default 25, 1..=1024) and
  `ninfer_log_max_files` (default 5, 1..=50). An absent key renders the
  previous bytes.
- `measured_drift_warn_ratio` (default 0.25, 0..=1, 0 silences): the warn-only
  band that compares the measured engine footprint to the declared row. It
  never changes admission.

### Changed

- SimpleHarn is the only name (operator instruction 2026-11-05). The harness
  retires the working-name spellings. Config discovery reads only
  `simpleharn.json` and ignores pre-rename config files. The harness reads only
  `SIMPLEHARN_CONFIG`,
  `SIMPLEHARN_TOKEN` and `SIMPLEHARN_LOG` and treats the old names as
  inert. The wire carries `simpleharn_error` and `owned_by: "simpleharn"`.
  The harness writes custody under `.simpleharn/` and holds
  `SimpleHarn-SingleInstance`. Backward compatibility and migration do not
  exist.

### Internal

- Ten opaque numbers became named constants; operator-facing messages
  interpolate them.
- The fingerprint, log-pruning and guard-capture traps are retired by code
  and pins, not by prose.
- The T14 soak log leg now seeds synthetic logs and asserts the per-model
  prune, so it can fail.
- A final chunked review ran over the whole tree; the remaining Medium and
  Low findings are filed for 1.4.

Tag: `v1.3.1`. Commit: `f092b0a` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-05, SHA256
`78599990617DF46876301F26DA6E0441502A08D10917A3E0391D0969ACBA5B80`.


## v1.3.0 - 2026-11-05

### Added

- Category display names are a config option: a `categories[]` entry gains an
  optional `label`. `/har/status` category rows carry the effective `label`
  (the trimmed name, or the id), and the page shows it on the tabs, the pills,
  and the category options. The ids stay the wire vocabulary: request
  payloads, yaml `category:` values, `evictable_by`, and the engine-port plan
  are unchanged. A non-blank label must be at most 24 printable characters;
  absent or blank falls back to the id, and the label survives the config
  write-back.
- The tray paints the operator's logo set: five embedded 16x16 RGBA icons, one per
  tray state, instead of drawn solid circles. The control page carries the operator's
  favicon: `/favicon.png` serves the embedded PNG, `/favicon.ico` answers the same
  bytes, and the page head links the icon.
- A CPU-only llama row (`cpu_offload: true`) books host RAM instead of VRAM. New model
  key `ram_gb` (a GGUF estimate is the floor without it) and config key `ram_reserve_gb`
  (default 8). A RAM shortfall refuses with named blockers and numbers as `unavailable`
  (503). RAM and VRAM keep separate ledgers: a CPU row never debits or blocks the card,
  and a GPU job is never evicted because a CPU row holds RAM. A CPU row can now be
  evicted under RAM pressure, and the RAM planner considers CPU residents only. The
  harness measures a served CPU row's working set, persists the trusted pair as
  `measured_ram_gb` / `measured_ram_gb_min`, and books it above the floor. The surface
  shows it: `/har/status` slot rows carry `booked_ram_gb`, `ram_cost_basis`, and
  `ram_source` (CPU rows only), the `mem` block carries `booked_ram_gb` and
  `ram_reserve_gb`, `/har/models` prices a CPU row on the RAM ladder with its
  `ram_source`, and the page Cost cell shows the booked RAM figure with provenance in
  the tooltip. A GPU row carries no RAM key anywhere: its wire shape is unchanged.
- A per-row `min_turn` guard: admission refuses to evict a model that has served less
  than the configured seconds.
- Memory refusals carry `queue_position` and `expected_release_s` (a rolling median of
  the harness's own measured releases).
- `/har/status` slots carry `state`; a committed release reads `releasing` until the
  driver confirms it.
- `launch_only_with_at_least_vram_free: whole` selects the whole-machine gate, which
  waits for a fully free card and never evicts.
- The job ledger names the admission rung (`jobs[].path`).
- Two cardless chaos legs: engine killed mid-release, harness runtime dropped mid-drain.
- `prefetch_on_release` (experimental, off by default) warms the incoming llama or
  basalt model during the release wait.
- `docs/reference/COMPATIBILITY.md`, copy-ready `examples/` rows, and the control-page
  screenshot.

### Changed

- The light theme is the dark theme with the lightness direction mirrored: warm page,
  one table surface (header equals the table), controls with a darker edge, matte olive
  accent, brighter working dot.
- The row actions are renamed `Default` and sized to their words.
- The local gate runs the documentation checks that CI runs.

### Fixed

- A confirmed victim release now terminalizes the victim's own ledger row
  (`evicted`/`unloaded`) instead of leaving it `Serving`.
- CI on the Windows runner: LF checkout, host-independent tests, and a toolchain-safe
  atomic helper.
- The release check verifies the webui fixture version against `Cargo.toml`.

### Internal

- The scheduler's 7,409-line inline test module moved to `scheduler/tests.rs`
  (move-only; 9,002-line file becomes 1,595).

Tag: `v1.3.0`. Commit: `011257a` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-05, SHA256
`E4B57FCFE5B9A0B7A1FF0C31D4450DE4D43519ACE0E6A80E3C90F95C93E806A3`.

## v1.2.0 - 2026-11-04

Tag: `v1.2.0`. Commit: `8fcaa82` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-04, SHA256
`CE2CCF1E5721C6006FDB8F8B891ABED1CEC9A532D15DFCC21CEF937F6E4AE1FA`.

- Renamed the project and binary to SimpleHarn; the config file is now
  simpleharn.json; SIMPLEHARN_TOKEN and SIMPLEHARN_CONFIG are the only
  environment names read. No behavior change.

Erratum (2026-12-08): the environment-names line above was changed by the 2026-11-27
name purge and no longer matches this release as shipped. At v1.2.0, `SIMPLEHAR_TOKEN`
and `SIMPLEHAR_CONFIG` were still read with a once-per-process deprecation warning;
they became inert at v1.3.1.

## v1.1.3 - 2026-11-04

Tag: `v1.1.3`. Commit: `ba7d3aa` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-04, SHA256
`125603C84D1522C84B20430EE2ECA426D73DDE4246C186DDD5DF683A136FE7F3`.

### Added

- Strata and Basalt book a measured memory footprint. After readiness the
  harness reads the footprint from the engine's own status snapshot (`/v1/status`
  for Basalt, `/status` for Strata) and stamps it `engine_status`. Above the
  declared `vram_gb` the measured figure books instead of it; the declared
  value stays the floor. The status bodies for Strata and Basalt were later
  captured on real hardware (evidence layer). Strata's automatic
  `engine_status` booking is live-verified (59.8 GiB, High). Basalt's
  automatic booking verification is still owed.
- A process engine that answers no status endpoint is measured from the
  witness over its own process tree: the engine's pid plus its direct
  children. That figure books as `per_process`. A `total_diff` figure stays
  display-only.
- Elastic Basalt and Strata residents keep polling their status while
  serving. The harness re-books the resident when the footprint rises, or
  when it falls past the hysteresis band (1 GiB or 1 percent of the card).

### Changed

- A Basalt row may declare `cost: greedy` (operator ruling 2026-11-04: the
  engine offloads experts to RAM dynamically). A greedy Basalt row may omit
  `vram_gb`: a greedy admit never refuses on the nominal size, and the
  booking takes at most the room at admit; the launch floor is the gate. The
  ruling sets the launch floor at 60 GiB. Note for owners of existing rows:
  a `cost: greedy` edit made before this binary is in place drops the row
  from the catalog, so set the row to greedy together with the new build.
  A `vram_gb` present on a greedy row is the last measured figure:
  it never refuses the admit and books only up to the room at admit; the
  measured pair never books or re-books a greedy row. A `cost: fixed` row
  still requires `vram_gb`, and `cost: exact` still refuses with a message
  naming the two bookable classes.
- A measured fold re-books the loaded resident's slot booking, so same-slot
  release credit and the launch-floor guard read the measured figure. An
  amber or greedy-launched resident is never re-booked.
- A rescan that moves only cost figures re-books the loaded resident without
  a reload. A flag change still marks the resident `stale_config` and needs
  a reload.

### Fixed

- `POST /har/config/default` applies a new category default to memory only
  after its bytes land in the config file. A write that never lands answers
  `persisted: false` and names the previous default, so memory can no longer
  hold a value the file does not.
- The llama fit probe refuses a memory-key value the serve path refuses (a
  blank, option-shaped, or control-bearing token). An option-shaped value can
  no longer reach `llama-fit-params` unvalidated; the refusal names the key,
  the flag, and the value.
- The page header stops claiming "N loaded" when the harness is unreachable.
  A failed status fetch stamps the header `harness unreachable` (or
  `state not confirmed`), and the next success repaints the real header even
  when the state did not change.
- Engine log captures and container snapshots share one forensic pool key: the
  model name sanitized like the staged profiles. A model with a space in its
  name no longer keeps two half-pools, and one model's keep-N prune can no
  longer delete a differently named model's files.
- A spawned engine cannot escape its kill-on-close job: the child starts
  suspended, is assigned to the job, and only then resumes, so no engine
  descendant can be born outside the reaped tree. A seal that fails kills the
  still-frozen child and leaves no ownership evidence behind.

## v1.1.2 - 2026-11-03

Tag: `v1.1.2`. Commit: `2583faf` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-03, SHA256
`24F38CAE27E203D4A240F4341E3D0AB41E2D023D3511AE9F3CFF597E9628A425`.

### Fixed

- The Basalt child receives `USERPROFILE` and `HOME` so its Python server can
  resolve `Path.home()` for the model cache. The v1.1.1 release harness failed
  Basalt loads without them. This is a regression that v1.1.1 introduced;
  v1.1.2 fixes it.

## v1.1.1 - 2026-11-03

Tag: `v1.1.1`. Commit: `405505e` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-03, SHA256
`E0B06DFF692B7AEF4406920DE805607B1BA81343FA0D9E449768FB3A828CB8C2`.

### Added

- Basalt engine support: direct Python server launch with a harness-rendered
  server profile, `/health` loaded and `/v1/models` alias readiness, declared
  `vram_gb` booking, and job-object release. The card-window test run passed.

### Changed

- Split the scheduler's `ActorState` method clusters into child modules:
  `admission`, `catalog`, `commands`, `events`, `fit`, `measured`, `occupant`,
  `spawn`, and `status`. The actor loop, command channel, and state owner stay in
  `scheduler/mod.rs`. This completes Phase 1 and Phase 2 of the cohesion split;
  the API split remains deferred. No behavior changes.

### Fixed

- Boot refuses a non-empty `engine_ports` list whose length differs from
  `max_models` and names the required and given counts. Automatic ports now
  follow canonical WORK, RP, AUX, EMB order, not file order.
- Boot refuses `release_timeout_s` and `settle_timeout_s` above 86400 seconds,
  and refuses a blank `llama_server_exe`.
- The idle sweep no longer starts a second unload behind a cross-slot eviction
  victim; the ledger names one cause of death.
- A send timeout is classified before a connect failure, so a slow live engine
  is not reaped; connect-only failures still restart once.
- The catalog documentation no longer claims full-path aliases.

## v1.1.0 - 2026-11-03

Tag: `v1.1.0`. Commit: `f6c6381` (release prep). Artifact: `simpleharn.exe`,
built 2026-11-03, SHA256
`031D94D827E407AB5A3B1B5E75B651E3FF108BE804B7C869A665EDD76D45A376`.

### Added

- `simpleharn import strata <profile.json> --apply <row.yaml>` merges the
  emitted knob block into a live row in one atomic write. It preserves the
  scheduling keys and `strata_python`, deletes `strata_config`, and refuses
  conflicts without a partial write.

### Security

- The canonical ninfer launch now passes `--api-key` when `ninfer_key: true`.
  Before this fix the engine ran unauthenticated while the stamp said `key=on`.
  If you relied on the stamp, treat earlier ninfer launches as unprotected.

### Fixed

- Strata rejects `--host=` and `--port=` as well as the space forms.
- Admission settles against `gate + reserve`, and a same-slot holder is
  credited once.
- A late unconfirmed release gets one bounded, observe-only watcher.
- The boot config is flushed before rename; a landed-but-unverified write
  records the real verdict.
- Model files must be regular files; `mmproj` is traced and resolved.
- Log rotation prunes the generation budget; a contended sink cannot wedge
  emitters.
- The control page is self-contained and a refused logging flip unflips.
- The Windows test gate uses an ephemeral foreign port.

### Changed

- Dependencies: the unused `reqwest` blocking feature is removed and `tokio`
  uses the explicit feature set.
- README documents the current logs, tray, model keys, and import contract.

### Removed

- The legacy `ninfer_autostart` launch path. A row that declares it is refused
  with a migration message; template mode is the only ninfer path.

## v1.0.1 - 2026-11-02

Tag: `v1.0.1`. Commit: `c91e179`. The annotated tag was created and pushed on
2026-11-02. The release covers the 12 commits between `446a3d3` and
`c91e179`. The commit log holds the change detail.

## v1.0.0 - 2026-10-29

Tag: `v1.0.0`. Commit: `11b60a1`. First release of SimpleHarn.

### Added

- A Windows tray harness that supervises local LLM inference engines (llama,
  strata, ninfer, mock) on one GPU.
- A single-writer swap scheduler. It admits loads against live measured memory
  (the witness) and refuses with named blockers. It never overcommits.
- Four category listeners (WORK, RP, AUX, EMB) with an OpenAI-compatible API.
- A control page on the WORK listener.
- Declarative configuration: one JSON config file for the harness and one YAML
  file per model, with write-back.

## Operator notes (local)

Internal release bookkeeping (build staging, deploy steps, and rollback
handling) lives in this project's private handoff layer. It is not part of
this changelog, and this file names no paths or steps for it.
