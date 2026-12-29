---
title: Configuration reference
owner: operator
status: active
audience: [user, contributor, agent]
source_of_truth_for: [harness configuration keys, category eviction rules]
last_reviewed: 2026-12-29
review_trigger: behavior-change, release
---

# Configuration reference

Up: `docs/DOCS_README.md`. This file owns the harness configuration keys,
the category eviction rules, and the category listener port matrix. The
`README.md` Categories and ports section is a short summary of these
documented defaults; this file is the owner.

## The config file: `simpleharn.json`

The file lives beside the executable. Override the path with the
`SIMPLEHARN_CONFIG` environment variable. The harness reads only the
`SIMPLEHARN_*` environment names; pre-rename environment names are inert.
A file named by that variable is an
instruction, not an absence: boot fails when it does not exist, and
first-start creation never writes there. Delete the default file to have the
next boot re-create it at the default path. A file named by `SIMPLEHARN_CONFIG`
must exist. Auto-discovery finds only `simpleharn.json`. The harness ignores
pre-rename config files: it never reads
them, never writes them, and never migrates them. **The config file
is authoritative.** A `default_model` change made on the page persists back
to the exact file boot read, through an atomic rewrite. The harness completes
partial files. An invalid file stops boot and the harness logs every problem;
it never applies silent defaults.

## Environment variables

The harness reads exactly three environment names for configuration:
`SIMPLEHARN_CONFIG`, `SIMPLEHARN_TOKEN`, and `SIMPLEHARN_LOG`. It also reads
`PATH`, `HOME`, and `USERPROFILE` for file placement and child environments.
No other `SIMPLEHARN_*` spelling is read. Pre-rename environment names are
inert: they change nothing, warn nothing, and grant nothing.

| Name | Behavior |
|---|---|
| `SIMPLEHARN_CONFIG` | The explicit config file path. It wins over the default location beside the executable. The named file must exist: boot fails when it does not, and first-start creation never writes to this path. |
| `SIMPLEHARN_TOKEN` | The control token. It beats the `control_token` field and keeps the secret out of the file. When the name is unset, `control_token` still applies. |
| `SIMPLEHARN_LOG` | The tracing filter for the console and the `/har/log` ring, as an `EnvFilter` directive (for example `info`, `debug`, or `simpleharn=trace`). Unset: the level is `info`. An invalid value does not silence the harness: it falls back to `info`, and the harness logs one warning after the log subscriber exists. The on-disk harness log keeps its own `INFO` floor whatever this name asks for (see the Log retention section of `docs/reference/OPERATIONS.md`). |

## Fields

| Field | Default | Meaning |
|---|---|---|
| `internal_host` | `127.0.0.1` | Bind address. `0.0.0.0` publishes to the LAN. Set `control_token` first; a non-loopback bind with no control token refuses boot unless `allow_unauthenticated_network_bind` is true; see the Security note in `README.md`. |
| `control_token` | *unset* | When set, every route except the page assets requires it, on `X-Har-Token` or `Authorization: Bearer`. `SIMPLEHARN_TOKEN` overrides it and keeps the secret out of the file. |
| `allow_unauthenticated_network_bind` | `false` | Explicit opt-in to publish a non-loopback `internal_host` with no control token. False: boot refuses the open bind before any listener binds and names both remedies (set a token, or set this key true). True: boot proceeds and the page keeps its `lan_open_without_token` warning on every status read. Loopback binds never consult it; a resolved token never consults it. The write-back stamps it (default and opt-in alike), so the file states the posture. |
| `categories` | four defaults | Per-category `id`, optional `label`, `public_port`, `max_models` (1-6 for AUX, exactly 1 otherwise), `default_model`, `evictable_by`, `idle_timeout_s` (0 = never; the control page sets it per category as minutes and seconds), `control` (exactly one), and `engine_ports` (empty = automatic plan; a non-empty list must name exactly `max_models` ports). An omitted `evictable_by` and an empty list mean the same: nobody may evict that category. Boot names every non-WORK category left with no evictor. |
| `vram_total_gb` | `72.0` | Admission ceiling. First start normally **detects it** (NVML total, floored to 0.1 GiB). This default survives only a failed card probe. Every boot warns when the stored value and the card disagree beyond `witness_tolerance_gb`. It never repairs the value. |
| `vram_reserve_gb` | `2.0` | Card GiB kept unreachable: the gate subtracts it before it compares (DOCTRINE item 4). It is also the foreign-residency allowance for a `whole` launch floor: a `whole` row counts the card as free when the witness reaches `total - reserve`, so unreclaimable foreign VRAM (the desktop, a driver) may use up to this many GiB. A workstation whose desktop holds more than the reserve keeps `whole` rows refused until the reserve is raised to cover it. |
| `ram_reserve_gb` | `8.0` | Host GiB kept unreachable for CPU-resident loads: the RAM gate subtracts it before it compares. The RAM twin of `vram_reserve_gb` on its own resource (operator ruling 2026-11-05). The OS and the desktop need the headroom, and a refused load costs one retry. |
| `witness_tolerance_gb` | `2.0` | Tolerance band for driver lag after a kill. A load may spawn up to this far under the gate. The band absorbs the lag between a confirmed release and the card reading catching up. It is also the settle allowance. |
| `gpu_mode` | `single_auto` | How the harness selects the GPU. `single_auto` reads the NVML inventory and applies the selection rule below. `single_manual` keeps the `device_index` behavior. `pool` uses the configured `gpus[]` array; each load pins to one card, and admission never sums free VRAM across cards. Split models are not included in the pooled MVP. Auto selection falls back to `device_index` and logs the fallback when inventory cannot answer. An existing config with `device_index` must set `gpu_mode: single_manual` to preserve the old selector. A full-config write stamps `gpu_mode`; a category default-model write-back patches only that category and can preserve an absent key. Earlier builds refuse the unknown field when present, so restore a backup config before a downgrade. |
| `device_index` | `0` | Manual GPU selector and automatic-mode fallback. Index `0` is the first card. `single_manual` samples this index. `single_auto` uses this index only when inventory cannot answer. The witness reads the memory figures of the selected card in NVML and in the `nvidia-smi` fallback. When the selected index names no card, every sample fails and admission refuses. The witness never samples GPU 0 in place of the selected card. A full-config write stamps the key; a category default-model write-back patches only that category and can preserve an absent key. If the key is present, an earlier build refuses the written file (unknown fields are refused), so restore the config from a backup before you downgrade. |
| `gpus` | `[]` | Configured card pool for `gpu_mode: pool`. Each entry has a stable `id` (a GPU UUID such as `GPU-...` or a PCI bus ID), an advisory `role` (`compute` or `display`, default `compute`), an optional `reserve_gb` (absent uses `vram_reserve_gb`), `allow_inference` (default `true`), and `enabled` (default `true`). PCI bus IDs accept both the 4-hex and 8-hex domain spellings (`0000:01:00.0` and `00000000:01:00.0`). Pool mode requires at least two enabled cards. Duplicate or malformed IDs refuse boot by name. Missing, disabled, unknown, or display-only pins refuse by name. Per-card totals come from the witness, not from `vram_total_gb`. |
| `greedy_launch_min_free_gb` | `4.0` | Launch floor for `cost: greedy` models without their own `launch_only_with_at_least_vram_free`. |
| `expert_offload_evict_cpu_above_gb` | `4.0` | Host-RAM reclaim threshold for expert-offload engines (operator ruling 2026-11-06). Admitting a `cost: greedy` row on strata, basalt, or maya first drains every CPU-resident row booked above this many host GiB, largest first, through the normal confirmed release. A protected or `min_turn`-young holder is skipped and named, never a refusal. Boot refuses a negative or non-finite value. `0` disables the rule. |
| `load_timeout_s` | `120` | Readiness deadline per load. Range 1-86400 seconds; boot refuses a value outside it. A model can override it with the `load_timeout:` yaml key. |
| `measured_sample_s` | `60` | Seconds between witness samples while a model serves. |
| `measured_drift_warn_ratio` | `0.25` | Drift warning band. A new measured figure warns when it differs from the model's declared `vram_gb` by more than the larger of `declared * ratio` and 2 GiB. Range 0.0-1.0. Set `0.0` to silence the warning. Absent means `0.25`, today's value. It changes no booking and no admission decision. |
| `release_timeout_s` | `60` | Kill-confirmation deadline. Range 1-86400 seconds; boot refuses a value outside it. |
| `settle_timeout_s` | `30` | Memory-settle deadline after release. Range 1-86400 seconds; boot refuses a value outside it. |
| `protected_ports` | small reserved set | Ports the harness must never bind or touch. Extend the set to cover servers you run manually outside this app. |
| `wsl_distro` / `wsl_user` | `Ubuntu` / *(set for ninfer)* | WSL coordinates for ninfer containers on Windows. On Linux the keys are ignored: the container runs in the local distro. |
| `ninfer_log_max_size_mib` | `25` | Per-container ninfer log rotation size, in MiB. The harness renders it into the canonical autostart script's `--log-opt max-size`. Range 1-1024. Absent means `25`, today's value, so an unchanged file renders byte-identical. |
| `ninfer_log_max_files` | `5` | Per-container ninfer log rotation file count. The harness renders it into the script's `--log-opt max-file`. Range 1-50. Absent means `5`, today's value. |
| `llama_server_exe` | *unset* | Optional default engine binary for every llama row. Boot refuses a blank value; omit the key to keep it unset. First start prefers a `llama-server.exe` found on PATH (absolute entries only) and records the winner in the created file. A llama row may override this default with its own `llama_server_exe` key (see `MODELS.md`). The harness binary embeds no install path. |
| `engines.strata.python` / `engines.strata.cwd` | `C:\Strata\terminal\.venv\Scripts\python.exe` / `C:\Strata\terminal` | Interpreter and working directory for strata launches. The per-model `strata_python`/`strata_cwd` keys still override this section. The defaults point at the main install's `terminal/` layout; `-m serve.server` does not resolve from the old `C:\Strata` root. The separate `nvfp4` fork keeps its own root and paths. |
| `engines.llama.fit_probe` | `false` | When true, the harness asks the engine's own `llama-fit-params` calculator (`llama-fit-params.exe` on Windows), a sibling of `llama_server_exe`, before spawn how much a llama row will need. The harness projects every llama row after boot and rescan, off the hot path. |
| `engines.llama.fit_margin_gb` / `engines.llama.mmproj_surcharge_gb` / `engines.llama.fit_probe_timeout_s` | unset (timeout: 30 s) | Calibration constants for the projection. The margin is added per active GPU. The surcharge applies to vision rows. The timeout is the probe deadline in seconds for one attempt. An unset key means 30 s. The harness retries a timed-out probe once. A probe that fails to start or exits with an error gets no retry. While the two figures are unset the probe stays silent and rows fall back down the cost ladder. Set them once from a calibrated card window. |
| `modelconf_dir` | `<exe dir>\ModelConf` | Catalog directory. |
| `tray_enabled` | `true` | Tray icon at boot. |
| `allow_mock_engine` | `false` | Test-only. When true, boot registers the mock engine adapter and warns that it is not for production. A row with `engine: mock` is refused when the grant is false. |
| `allow_foreign_engine` | `false` | When true, boot registers the foreign engine adapter and writes a warning that the operator vouches for every `engine: foreign` row on this machine. Without the grant, a foreign row is dropped with the unknown-engine reason. See "Foreign engines" in `MODELS.md`. |
| `prefetch_on_release` | `false` | Experimental. When true, a load that commits a release reads the weight files the incoming model's launch opens into the OS cache during the release wait, so the reload reads from cache. A llama row warms `model:` and `mmproj:`; a basalt row warms its `model:` pack; other engines open nothing these keys name and warm nothing. The warm is a pure hint: it changes no admission decision, never blocks a step, and a failed warm changes no job outcome. `DEFERRED-IDEAS.md` (section 3) owns the measurement it still waits for. |

## GPU selection and pinning

`gpu_mode` selects the card set:

- `single_auto` reads the NVML inventory. It prefers a card whose total matches
  `vram_total_gb` within `witness_tolerance_gb`. It then prefers a card with no
  active display and no connected display. It then takes the largest card. A
  stable tie-break uses the UUID, then the NVML index.
- `single_manual` samples `device_index`. This mode keeps the historical index
  behavior.
- `pool` uses the enabled entries in `gpus[]`. Each load pins to one card. Auto
  placement considers each enabled card once, requires `allow_inference`, and
  checks the card's own fit. Its tie-break follows the actor model: configured
  total match, display-free, largest total, then UUID and resolved index. It
  never adds free memory across cards. A victim on another card supplies no
  credit. A non-whole auto row may count same-card evictable victims when the
  current reading alone is short; the chosen card then plans and releases those
  victims before spawn. The pool MVP does not split a model. Refusals and job
  logs label a
  resolved card by its NVML index and short model name (for example
  `GPU1-RTX-PRO-5000`); an unresolved card keeps its stable configured id.
  CPU-resident rows (`cpu_offload: true`) stay on the host RAM ladder and launch
  without a target card or a CUDA pin.

When NVML inventory cannot answer, `single_auto` uses `device_index` and logs
the fallback. The witness samples only the selected card. In pool mode the
witness samples one named card and never returns an aggregate free figure. A
configured card that the inventory cannot resolve fails closed.

The card map logs each configured card ID with its resolved UUID, PCI bus ID,
and NVML index. A model `gpu` key pins one stable card ID or selects `auto`. In
pool mode a conflict between the harness `gpu` placement and an engine-side
placement key refuses by name. Single-card mode keeps the legacy engine
placement keys.

At launch, the harness pins process engine children to the target card. It sets
`CUDA_VISIBLE_DEVICES` in the launch environment. On Unix the value is the card
UUID when inventory reports one. Otherwise the value is the NVML index. On
Windows the value is the index. It also sets `CUDA_DEVICE_ORDER=PCI_BUS_ID`, so
a numeric CUDA index follows the NVML PCI bus order. Existing adapter
environment variables stay.

Maya's rendered config `gpu` selector is normalized to the pinned child's
visible index `0` in single-card mode. A scalar becomes `0`; a list becomes
`[0]`. Absence and an already-zero selector keep their bytes unchanged.
Malformed or unsupported selector shapes fail closed by naming
`maya_config.gpu`. In pool mode a nonzero scalar or any list other than `[0]`
refuses as an engine-side placement conflict.

A Strata or Xolotl row that declares a nonzero `strata_gpu` or `xolotl_gpu`
keeps all cards visible when the declared index equals the selected index in
single-card mode. The harness refuses the row by name when the declared index
disagrees with the selected index. In pool mode a nonzero engine-side placement
refuses. A row with the key absent or `0` uses the environment pin, so the
selected card is visible index `0` inside the child.

Ninfer uses the container device mapping. The harness rewrites the rendered
canonical script's `--gpus '"device=..."'` slot to the target card's physical
NVML index. A rendered script without that slot fails closed. The harness builds
no shell string from operator input. In pool mode a nonzero or multi-device
`ninfer_gpu_device` refuses as an engine-side placement conflict.

## The `categories` key

Each entry in `categories` declares one category. The keys:

- `id`: the category identity, one of `WORK`, `RP`, `AUX`, `EMB`.
- `label`: an optional display name for the category. The page and
  `/har/status` show it; the operator ruling of 2026-11-05 keeps the four
  default names (`WORK`, `RP`, `AUX`, `EMB`) as defaults, not fixed text.
  The id stays the identity: the yaml `category:` values, the `evictable_by`
  lists, the `/har/*` request payloads, and the automatic engine-port plan
  keep using the ids. The page never edits a label. Rules: the harness
  stores the value trimmed. A non-blank label must be at most 24 characters.
  It must be printable (no control characters). A refusal names the
  category id and the broken rule. An absent or blank value falls back to
  the id. An unset key serializes nothing, so an existing file keeps its
  exact shape, and the write-back preserves a set label.
- `public_port`: the public HTTP listener that serves the category. The
  defaults are the table in "Category listener ports" below.
- `max_models`: the slot count. 1-6 for AUX, exactly 1 for every other
  category. AUX can hold up to six models at once.
- `default_model`: the model the harness loads for the category when a
  request names no model and nothing is loaded. A change made on the page
  persists back to this file.
- `evictable_by`: the categories that may evict this one. An omitted key and
  an empty list mean the same: nobody may evict that category. Boot names
  every non-WORK category left with no evictor.
- `idle_timeout_s`: idle timeout in seconds; `0` means never. The category tab
  on the control page sets this key as minutes and seconds. A change persists to
  the config and applies to the running sweep after the write lands. The sweep
  unloads a category's model after that many idle seconds on its listener. A live
  request holds the sweep off, and the request's end restarts the idle clock.
- `control`: marks the control listener, which hosts the control page and
  the `/har/*` routes. Exactly one category carries it.
- `engine_ports`: the per-slot engine port plan the harness assigns. An empty
  list keeps the automatic plan. A non-empty list must name exactly
  `max_models` ports, one per slot. Boot refuses another length and names the
  required and the given port count.

Every value is declarative.

## Category listener ports

This table is the category listener port matrix. A `public_port` value can
move a category off its default. Exactly one category carries `control:
true`: it hosts the control page and the `/har/*` routes.

| Category id | Default port | Default slots | Control listener |
|---|---|---|---|
| `WORK` | 8708 | 1 | yes (default carrier) |
| `RP` | 8709 | 1 | no |
| `AUX` | 8710 | 1-6 | no |
| `EMB` | 8711 | 1 | no |

## Port plan

The harness assigns engine ports per slot, sequentially from 18109. The
automatic plan walks the canonical category order (WORK, RP, AUX, EMB), not
the order of `categories` in the file. The
default four single-slot categories use `18109`-`18112`. With six AUX slots
the plan reaches `18117`.

## Eviction rules

The `evictable_by` field is the eviction priority matrix. It is the only
category-level rule that decides which models the scheduler unloads to make
room. When a load does not fit the free VRAM, the scheduler first unloads
occupants of the **other** categories that may evict them. The matrix is a
one-way hard filter: a category yields only to the categories that list it.

- **Same-slot replacement is always allowed.** Loading a different model
  into a category evicts that category's own occupant, whatever the matrix
  says.
- A model row that sets `min_turn` stays unevictable for other categories
  until it has served that many seconds (see `MODELS.md`). The guard never
  blocks same-slot replacement. It covers only the eviction that another
  category's load requests. An idle-timeout unload and an explicit operator
  unload still evict a young holder.
- WORK is the most protected category, and nothing evicts it. AUX and EMB
  are the most disposable, and both WORK and RP evict them. Only WORK
  evicts RP.
- When several victims would cover the deficit, the planner takes the
  **cheapest sufficient set**: the lowest total VRAM need. On a tie it
  releases the **most disposable** category first, never by slot order. So
  the planner spares RP, the costliest category to bring back, when a
  cheaper and more disposable AUX or EMB model would do.
- A refusal that cannot free enough VRAM names the blockers, for example
  `only WORK can evict RP`, or names a model inside its `min_turn` guard.

The matrix is data, not code. Edit `categories[].evictable_by` in
`simpleharn.json` and restart to change who yields to whom.
