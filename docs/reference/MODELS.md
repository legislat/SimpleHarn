---
title: Model reference
owner: operator
status: active
audience: [user, contributor, agent]
source_of_truth_for: [ModelConf schema, engine-specific model keys]
last_reviewed: 2026-12-29
review_trigger: behavior-change, release
---

# Model reference

Up: `docs/DOCS_README.md`. This file owns the ModelConf schema and the
engine-specific model keys.

## Contents

- [Model files: `ModelConf/*.yaml` and `*.yml`](#model-files-modelconfyaml-and-yml)
- [Rows are hand-written (operator ruling 2026-11-06)](#rows-are-hand-written-operator-ruling-2026-11-06)
- [Llama engines](#llama-engines)
- [Strata engines](#strata-engines)
- [Basalt engines](#basalt-engines)
- [Maya engines](#maya-engines)
- [Xolotl engines](#xolotl-engines)
- [Ninfer engines](#ninfer-engines)
  - [autostart.sh template](#autostartsh-template)
- [Foreign engines](#foreign-engines)

## Model files: `ModelConf/*.yaml` and `*.yml`

Write one flat `key: value` file per model. The harness keeps `#` comments
when it rewrites a file. An unchanged value passes through byte-for-byte.

**What counts as a model file:** a regular file whose extension is `.yaml`
or `.yml` (case-insensitive). The harness parses both the same way (operator
ruling 2026-11-25). The harness ignores every other name in `ModelConf`,
with zero errors: readme files, text files, thumbnails, and backup copies.
The harness skips symlinks and never follows them. Only real `*.yaml` and
`*.yml` files are parsed, and only they can report parse errors.

When an atomic write fails its own validation, the harness restores the
original bytes. The error names exactly where every byte ended up. A failed
edit never leaves a half-written model file in use.

The harness never scans a model directory. It reads only `ModelConf/*.yaml`
and `ModelConf/*.yml`.
See "Rows are hand-written" below.

## Rows are hand-written (operator ruling 2026-11-06)

You write one row per model. The harness never scans model directories for
`.gguf` files. Four reasons make the hand-written row the design:

- Engine keys: a row names engine-specific paths, profiles, and serve ids
  that a model file cannot carry.
- Category and cost: the category, the cost class, and the launch floor are
  operator decisions. A scan cannot guess them.
- Split files: a GGUF split set needs every shard plus the right `mmproj`.
  A scan cannot pair a shard set or pick the vision projector.
- Conservative admission: admission books only figures a row declares or a
  trusted source proves (DOCTRINE items 3 and 12). An inferred row would
  publish numbers the gate must not trust.

Start a new row by copy and paste, then edit the fields:

```yaml
engine: llama
model: <models-dir>\<model>.gguf
category: AUX
vram_gb: 8
cost: fixed
context: 8192
```

The file stem is the model identity (see the `name` key below). Save the file
in `ModelConf` beside the exe, then rescan or restart.

| Key | Notes |
|---|---|
| `name` | Optional. The file stem is the model identity. A `name` that mismatches the stem is refused: rename the file or drop the key. |
| `model` | GGUF path (or the engine's model URI). **Required for llama**. A basalt row requires an absolute `.basalt` pack path. |
| `engine` | `llama` (default), `strata`, `basalt`, `maya`, `xolotl`, `ninfer`, or `foreign`. |
| `category` | `WORK`/`RP`/`AUX`/`EMB`. |
| `gpu` | Harness-owned card placement. `auto` (default) lets admission pick one eligible card from the configured pool. One stable card ID (GPU UUID or PCI bus ID) pins one card. A list binding refuses: split models are not included in the pooled MVP. In pool mode, unknown, disabled, display-only, unresolved, or engine-conflicting pins refuse by name. A conflict between this key and an engine-side placement key refuses. |
| `vram_gb` | Declared admission cost in GiB. `fixed` falls back to `file size x 1.15 + 2`. `exact` refuses without it. |
| `cost` | `fixed` (default): the declared size binds admission. `greedy`: the model offloads to RAM/SSD; the size never refuses, but a launch floor is mandatory. `exact`: an engine-computed number, required and binding. |
| `launch_only_with_at_least_vram_free` | GiB, or the keyword `whole`. GiB: the harness refuses the load **before spawn** unless free VRAM reaches this floor. The reserve is deducted. Free VRAM that meets the floor counts only what the harness itself can make free: its own releasable residents. Foreign occupancy never counts toward the floor, so a floor is the right lever on a machine that always holds desktop VRAM: size it to the model's measured footprint plus a margin. A floor below the real need can admit and then the engine aborts on allocation; the floor is a promise made by the operator, not a measurement. When no release the harness can perform would reach the floor, the refusal says so: "No releases allow for the VRAM floor. Check foreign residents." This is the thrash guard for large and greedy quants. Greedy models without this key inherit `greedy_launch_min_free_gb`. Set `0` on a model to opt out. `whole`: a wait posture, not a number (operator ruling 2026-11-04). The load starts only when the rest of the card is free, and the harness evicts nothing to get there: the refusal names every holder and the client retries. The card counts as free when the read free VRAM, credited for the occupant in the request's own slot, reaches the whole budget minus the reserve; what no release can reclaim must sit inside the reserve band. In plain terms: `whole` is exclusive except for up to `vram_reserve_gb` of foreign, unreclaimable residency (the desktop, a driver). A machine whose desktop holds more than that allowance refuses forever; raise `vram_reserve_gb` to cover the GUI baseline, or switch the row to a numeric floor. The refusal prints both figures: the required free (the budget minus the reserve) and the observed free, so the shortfall is the foreign excess over the reserve. A load onto a slot that already holds a model replaces that occupant: the request named it. Any other holder stops the load. `whole` also replaces the greedy launch floor: a `greedy` row with `whole` never inherits `greedy_launch_min_free_gb`. `/har/models` reports a `whole` row with `launch_floor_gb: null`. |
| `cpu_offload` | `true`/`1`/`on` forces `-ngl 0` (**llama only**). Other engines report an `inert_key` hint, and the page offers no CPU control for them. |
| `ram_gb` | Declared host-RAM booking floor in GiB (**CPU-resident rows only**). Only a row with `cpu_offload` on consumes it; on any other row it is inert and never changes a VRAM booking. Without it the row books the GGUF estimate `file size x 1.0 + 2`. A row with neither number is under-specified: the RAM gate refuses rather than guess. |
| `measured_ram_gb` / `measured_ram_gb_min` | The RAM working-set range the harness measured while a CPU-resident row served; the high end and the low end. The harness writes them back after a witnessed serve (harness-owned keys). A trusted pair above the floor books instead of it (max truth); the declared floor is never undercut. Only a `per_process` process-tree figure can book a RAM pair; a `total_diff` reading never persists. A `cpu_offload` flip voids the pair. |
| `serve_model` | The expected engine-reported id. A mismatch records a warning; the harness never trusts it. |
| `measured_gb` / `measured_gb_min` | The footprint range the harness measured while this model served: `measured_gb` is the high end and `measured_gb_min` the low end. The harness writes them back after a load. When `vram_gb` is absent, admission books `measured_gb`. The `measured_attribution` stamp decides whose number it is, and only these attributions book: `engine_report` (the container's own startup reservation), `engine_status` (a process engine's own status endpoint stated the footprint), and `per_process` (the witness attributed the bytes to the engine's own process tree). A `total_diff` figure (a free-memory delta) displays but never books. An **absent** stamp is grandfathered and books on `fixed` rows. `greedy` never books a measured figure, whatever the provenance, because it is offloaded by design. Ninfer rows also carry `measured_profile`: an `engine_report` figure is voided when the resolved profile identity changes. The identity is the profile name, plus the resolved `ninfer_context_capacity` for a row that declares that key, else the resolved `kv` for an override line. An edit that changes the declared capacity figure keeps the identity moving, because the reservation follows the KV pool; an edit to the line's `ctx`/`conc`/`kv_dtype` that leaves the capacity alone keeps the figure. The write-back also records `measured_offload`, the `cpu_offload` state the pair was taken under; a later flip voids the pair. |
| `is_embedding_model` | A truthy value forces category `EMB`. It conflicts with another explicit category. |
| `context`, `batch`, `flash_attn`, and other flag keys | The harness maps these keys to the corresponding `llama-server` flags. `context` is **llama only**: on other engines it stays an inert key (the scan says so), and the page and API never display it there. The Ctx figure shown for a strata row is the `--max-context` figure in its `strata_args` (the `--max-context` token or the `--max-context=` spelling, digits only). For a ninfer row it is the max-context of the resolved profile. A `maya` row reports the digits-only `--max-context` figure from its L1 config's `args` (either spelling; the scan captures it), or no figure when the config spells none. A `xolotl` row reports the digits-only `--ctx` figure in its `xolotl_args` (the `--ctx` token or the `--ctx=` spelling). |
| `load_timeout` | Per-model readiness deadline in seconds. The llama default is 120; strata and ninfer cold starts commonly need 600 to 1200. For the basalt 482B class, `load_timeout: 1200` is the recommended starting point. A `maya` row must declare 300 or more: the scan refuses a missing or smaller value rather than let a healthy load meet the 120 s default. A `xolotl` row must declare 600 or more, for the same reason (a cold 256K load requants and streams for minutes). |
| `min_turn` | Minimum seconds of service before a different model's request may evict this model. The harness refuses to evict a model that has served less than `min_turn` seconds for a different model's request. Omitting the key means no guard. An explicit request for the model's own slot is never blocked. Range 1-86400 seconds; scan refuses a value outside it. A measured swap runs 14-45 s, so the knob stops a ping-pong of swaps between two hot models. |
| `llama_server_exe` | **llama only.** Optional absolute path to an existing `llama-server.exe` that **only this row** uses. It selects a different llama.cpp fork for that model. The working directory follows the executable's parent, so the engine DLLs must sit beside the file. The global `llama_server_exe` config key stays the default for rows that set none (see `CONFIG.md`). See "Llama engines" below. |
| `strata_exe` | **Required for strata** (template mode): the absolute path of the engine binary that the harness-rendered profile names. Its presence selects template mode. `serve_model` is also required, and it becomes the profile's served model name. |
| `strata_tokenizer` | **Required for strata**: the absolute tokenizer path that the rendered profile names. |
| `strata_python` | Interpreter. It must be an existing `.exe` **file**; it is the program the harness launches (default `C:\Strata\terminal\.venv\Scripts\python.exe`). |
| `strata_cwd` | Working directory. It must be an existing directory (default `C:\Strata\terminal`; the `-m serve.server` module resolves from the `terminal/` layout since Strata 0.2.19). |
| `strata_args` | Comma-separated engine argv tokens rendered into the profile's `args`. Put weights, quant, and context here, for example `--native D:\Models\m.gguf`. The harness forces `--host` and `--port` and refuses them in this list. A `strata_vision` block appends the engine's `--vision` switch, so do not write that token here too. |
| `strata_lib_dirs` | Comma-separated absolute directories rendered as the profile's `lib_dirs`. |
| `strata_env` | Whitespace-separated `STRATA_<NAME>=<VALUE>` tokens rendered as the profile's `env`. Only uppercase `STRATA_`-prefixed engine settings pass. |
| `strata_gpu` / `strata_parallel` | Non-negative integers rendered as the profile's `gpu` / `parallel`. In single-card mode a nonzero `strata_gpu` must equal the selected GPU index; the harness refuses a disagreement by key name. A row with `strata_gpu` absent or `0` receives the `CUDA_VISIBLE_DEVICES` pin. In pool mode a nonzero value refuses as a harness placement conflict. |
| `strata_vision` | Whitespace-separated `k=v` vision block over the closed key set `exe`, `mmproj`, `model`, `gpu`, `max_tokens`, `min_tokens`, `threads`, `elastic`, `mib`, `idle_s`. `exe`, `mmproj`, and `model` are absolute paths and are required together. `gpu` defaults on. Rendering the block also appends the `--vision` switch to `args`. |
| `strata_sampling` | Whitespace-separated `key=value` sampling defaults (number or bool) rendered as the profile's `sampling` dict. |
| `strata_aliases` | Comma-separated served alias names rendered as the profile's `aliases` list. |
| `strata_reasoning_budget` | Non-negative integer rendered as the profile's `reasoning_budget_tokens`. |
| `strata_profile_extra` | One JSON object merged after the typed profile keys. It carries the non-forced Strata keys that have no typed knob (for example `drafting`, `answer_room`, `tool_call_recovery`); harness-owned, typed-key, and admission/multi-GPU keys are refused by name. |
| `strata_uncensored` | Strict `true`/`false` rendered as the profile's `uncensored` switch. An explicit `false` is written intent and is different from absence. |
| `strata_config` | **Superseded** (operator ruling 2026-11-02, row 19). A row that still declares it is refused at scan, with the migration sentence: run `simpleharn import strata <profile.json> --apply <row.yaml>` to merge the emitted knobs and delete the `strata_config` line, or print and paste manually. A row that carries both `strata_exe` and `strata_config` meets the mutual-exclusion refusal; delete the `strata_config` line. |
| `basalt_python` | **Required for basalt**: the interpreter `.exe`. It must be an absolute path to an existing file, and it is the program the harness launches. |
| `basalt_cwd` | **Required for basalt**: the Basalt source-root directory. It must be an absolute path to an existing directory. The `-m serve.server` module resolves from this working directory. |
| `basalt_exe` | **Required for basalt**: the engine binary. It must be an absolute path to an existing file, and the harness passes it as `--engine-bin`. |
| `basalt_vision` | Image input: `off` (default), `dynamic`, `cpu`, or a GPU number as nvidia-smi spells it. Rendered into the config's model entry as `vision`, never into argv: vision files are a harness decision, so `--vision` stays refused in `basalt_engine_args`. |
| `basalt_parallel` | Optional slot count: a whole number `1..=8`, default `1`. At `1` or when absent, the config's model entry omits `max-running` (GLM rows reject the key and the server already uses one slot); values above `1` render `max-running`. It changes the KV footprint, so the row's declared cost must match it. |
| `basalt_engine_args` | Comma-separated engine flags appended to the launch line; each entry is exactly one word. Long options only (`--flag` or `--flag=value`). The harness refuses a server-owned flag by exact name and says which mechanism owns that decision. |
| `basalt_sampling` | One JSON object of launch-time sampling defaults and generation budgets, keyed by the server's dash spelling (`temperature`, `top-p`, `top-k`, `min-p`, presence/frequency/repetition penalty, penalty-last-n, seed, `reasoning-budget-tokens`, `thinking-loop-tokens`, `answer-room`); values are numbers. `answer-room` alone also accepts the string `auto`: it takes `auto` or a whole number of tokens, and no boolean. Rendered into the config's model entry, never into argv. |
| `maya_python` | **Required for maya**: the interpreter `.exe`. It must be an absolute path to an existing file, and it is the program the harness launches. |
| `maya_cwd` | **Required for maya**: the Project Maya root directory. It must be an absolute path to an existing directory. The `-m serve.server` module resolves from this working directory. |
| `maya_config` | **Required for maya**: the operator's Maya JSON config. It must be an absolute path to an existing file. The harness reads it at every load, validates every path it names, and launches only its own scrubbed, staged copy. `serve_model` must equal the config's `model_name`, and `load_timeout` is required with a floor of 300 seconds. In pool mode a nonzero scalar or any list other than `[0]` config `gpu` selector refuses as an engine placement conflict. See "Maya engines" below. |
| `maya_vision` | Optional (operator ruling 2026-11-17). Whitespace-separated `k=v` vision overlay over the closed key set `exe`, `mmproj`, `model`, `gpu`. `exe`, `mmproj`, and `model` are absolute existing-file paths and are required together; their paths may not contain spaces (the token dialect splits on whitespace). `gpu` is a strict figure from `true`/`false`/`1`/`0`/`yes`/`no`/`on`/`off` (case-insensitive) and defaults on; any other value is refused by name. A key spelled twice is refused. The overlay renders the staged profile's `vision` object; `maya_vision` and an engine-side `vision` object are alternatives, one or the other, never both. Any key outside the closed set is refused by name. |
| `xolotl_python` | **Required for xolotl**: the interpreter `.exe` the launch starts (`argv[0]`, run with `-I`). It must be an absolute path to an existing `.exe` file. |
| `xolotl_launcher` | **Required for xolotl**: the absolute path to the existing `serve_ds41.py` shim the interpreter runs. |
| `xolotl_cwd` | **Required for xolotl**: the engine tree root directory. It must be an absolute path to an existing directory. A relative `-m` in `xolotl_args` resolves against it (the weights-cache workaround), and a relative miss is refused naming the resolved path. |
| `xolotl_exe` | **Required for xolotl**: the engine binary. It must be an absolute path to an existing file, and the rendered profile names it as `exe`. |
| `xolotl_tokenizer` | **Required for xolotl**: the absolute tokenizer path that the rendered profile names. It must exist. |
| `xolotl_args` | Comma-separated engine argv rendered into the profile's `args`; each entry is a whitespace-separated group of engine words (`--backend cuda`), and the render emits the engine's one-word-per-element array. The harness forces `--host` and `--port` and refuses them in this list. A relative `-m` must resolve against `xolotl_cwd`; `--engram` entries (split on `;`) and `--rank` must exist, each refusal naming the flag and the path. The Ctx figure is the digits-only `--ctx` figure here. |
| `xolotl_env` | Whitespace-separated `NAME=VALUE` tokens rendered as the profile's `env`. Only uppercase `STRATA_`-prefixed engine settings and the curated `GGML_NO_BACKTRACE` pass; values are plain words or paths (no whitespace). `STRATA_SERVE_DSPARK` and `STRATA_DSPARK_KEEP` are existence-checked by path (the keep value's `:64`-style suffix is stripped first); absence means no DSpark. |
| `xolotl_lib_dirs` | Comma-separated absolute directories rendered as the profile's `lib_dirs`. |
| `xolotl_gpu` | Non-negative integer rendered as the profile's `gpu`. In single-card mode a nonzero `xolotl_gpu` must equal the selected GPU index; the harness refuses a disagreement by key name. A row with `xolotl_gpu` absent or `0` receives the `CUDA_VISIBLE_DEVICES` pin. In pool mode a nonzero value refuses as a harness placement conflict. |
| `xolotl_sampling` | Whitespace-separated `key=value` sampling defaults (number or bool) rendered as the profile's `sampling` dict. |
| `xolotl_aliases` | Comma-separated served alias names rendered as the profile's `aliases` list. |
| `xolotl_reasoning_budget` | Non-negative integer rendered as the profile's `reasoning_budget_tokens`. |
| `xolotl_vision` | Whitespace-separated `k=v` vision block over `exe`, `python`, `mmproj`, `model`, `reference_dir`, `weights`, `dtype`, `device`, `offload`, `tf32`, `warmup_tokens`, `threads`, `max_tokens`, `min_tokens`, `gpu`. `exe`, `mmproj`, and `model` are required together; `gpu` defaults off. A GPU encoder consumes VRAM outside the row booking, so declare it in `vram_gb`. Rendering the block appends exactly one `--vision`; a duplicate in `xolotl_args` is refused. |
| `xolotl_parallel` | Worker-pool size `1..=16`, rendered as the profile's `parallel`. |
| `xolotl_profile_extra` | One JSON object merged after the typed profile keys. It carries the fork's non-forced keys (for example `conversation_cache`, `thinking`, `request_log`); harness-owned, typed-key, and admission/multi-GPU keys are refused by name. |
| `extra_args` | **Policy-filtered passthrough, not a closed allow-list.** The harness splits the value on whitespace. A long option token is refused when it is a typed key's spelling, a harness-forced word, or a reviewed security/egress word; every other long option passes with its safe value tokens. The reviewed forbidden record and its owner sentences live in `policy.rs`; `--help` is not a passthrough. Inline `--flag=value` is checked by name and value. The harness appends its forced `--host 127.0.0.1`, `--port`, and `cpu_offload` `-ngl 0` after these args, and they win. A new reviewed knob needs a forbidden-record classification, never an adapter hotfix. |
| `ninfer_image` | **Required for ninfer**: selects **template mode, the only mode**. The harness renders the canonical autostart script from your yaml, stages it into the distro, verifies it by distro-side checksum, and launches exactly **that** script. Its required companions are `ninfer_model_name` (the directory that holds the artifact), `ninfer_artifact` (the file inside it), and `ninfer_model_roots` (comma-separated absolute WSL directories, searched in order). Each must be a plain word, and the harness refuses a bad value and names the key. `ninfer_internal_port` (the port the container binds inside its own namespace) is optional and defaults to the harness internal number **8808**. That is the harness's 87xx family plus 100: clear of the manual 80xx world, the 87xx listeners, and the 181xx engine plan. It may not name a `protected_ports`, public-listener, or harness engine port. The manual/harness separation covers container-internal numbers too, so the harness refuses a row that borrows one at load, and the rescan names it. |
| `ninfer_serve_cmd` | The server command inside the container (default `ninfer-serve`). |
| `ninfer_gpu_device` | Comma-separated device selector for `--gpus device=` (default `0`). At launch, the harness rewrites the rendered canonical script's device slot to the target card's physical NVML index. In pool mode a nonzero or multi-device value refuses as an engine placement conflict. |
| `ninfer_serve_args` | Extra flags appended to the serve line, as shell-bare tokens. Both shipped engine parsers reject the `--flag=value` form, so write each option with a space and put the value in its own token, for example `--spec dflash2`. Option tokens must be long options that start with `--`. The canonical script reserves these options: `--host`, `--port`, `--api-key`, `--data-dir`, `--data-dir-permissions`, `--model`, `--model-id`, `--log-level`, `--log-dir`, `--uds`, `--ssl-keyfile`, `--ssl-certfile`, `--max-context`, `--kv-capacity`, `--context-capacity`, `--max-concurrency`, `--kv-dtype`. The harness refuses each of them by exact name and by a strict abbreviation, so `--host` and `--max-cont` refuse while a longer documented option such as `--host-context-mib` or `--host-cache-capacity` passes. Your args can therefore never resize what the cost estimate measured. |
| `ninfer_model_id` | Optional OpenAI-style served id, passed as `--model-id`. |
| `ninfer_env` | Extra container environment as whitespace- or comma-separated `NAME=VALUE` pairs. The admissible names are the uppercase `NINFER_*` family plus `CUDA_MODULE_LOADING=EAGER\|LAZY`; values stay shell-bare, names must be non-empty, and duplicates are refused. The harness refuses `LD_PRELOAD`, `PATH`, and any other arbitrary name by name; a new env family needs a code review. |
| `ninfer_key_file` | The place where `ninfer_key: true` reads the API key. The path is exactly `$HOME/.simpleharn/keys/<file>.key` in the distro, a bare word with no traversal and no subdirectories. The script `cat`s it into `--api-key`, so an arbitrary path would let the yaml export any distro secret. Default: `$HOME/.simpleharn/keys/<ninfer_container>.key`. |
| `ninfer_autostart` | **Removed** (ruling 18b, after a green Wave C). The launch path for operator-written autostart scripts no longer exists. A row that declares it is refused at scan and at launch with the migration message, and is never published: declare `ninfer_image`, `ninfer_model_name`, `ninfer_artifact`, and `ninfer_model_roots` (template mode) and delete the `ninfer_autostart` line. The refusal-only verb `simpleharn import ninfer <legacy-script>` refuses with the same migration message, opens no script, touches no target row, and emits no yaml; harness log sink initialization is normal process startup. |
| `ninfer_container` | **Required for ninfer.** The container name. The harness reaps it with `docker rm -f` on unload, scoped strictly to the name this harness started (claim ledger: `ninfer-claims.json` beside the harness exe). The name must be docker-legal and must not look like a container ID (4+ hex chars). |
| `ninfer_profile` | Template mode: one of the built-in VRAM profiles `a` to `e` (default `b`). The table is the operator's own: `a` 262k ctx/524k kv/2 conc, `b` 262k/262k/1, `c` 131k/131k/1, `d` 16k/32k/2 nvfp4, `e` 64k/64k/1. Or use a custom lowercase name, resolved by a `ninfer_profile_<name> = ctx=... kv=... conc=... kv_dtype=...` line. `kv_dtype` is one of `fp8`/`nvfp4`/`fp16`/`bf16`/`int8`/`rk8v4`, and `kv` must cover `ctx`. The covers-context rule is the legacy rule: a row that declares `ninfer_context_capacity` sizes its pool through that key, so the rule skips the row and its `kv` figure stays legacy bookkeeping. The override line applies to custom names only. The built-in table wins for `a` to `e`, so the harness refuses a `ninfer_profile_b`-style line at launch rather than silently ignoring it. |
| `ninfer_context_capacity` | The context pool for a probed-new image: a byte size using the engine's units (`512MiB`, `15GiB`, `1.5GiB`, `1024B`, or a bare byte count) or the word `auto`, spelled exactly. The engine's help names `B/KiB/MiB/GiB`; a bare `G` or a decimal `MB` is refused here because the engine rejects it. **Required** on a row whose image was probed as the new dialect (`--context-capacity`), and **refused by name** on a row whose image was probed as the legacy fork (`--kv-capacity`). The launch renders `--max-context` from the profile and `--context-capacity` from this key, and never renders `--kv-capacity` for a new image. With `auto` the engine sizes the pool itself: the harness logs a warning, and the pool is not booked as the profile `kv` figure. See "Capacity-dialect probe". |
| `ninfer_key` | A truthy value (`true`/`1`/`yes`/`on`) sends `key` as `$2`; in template mode the script `cat`s the `ninfer_key_file` into `--api-key`. Anything else sends `nokey`. |
| `foreign_exe` | **Required for foreign**: the program the harness launches. It must be an absolute path to an existing file. The adapter runs it directly; no shell stands between the harness and the program. |
| `foreign_cwd` | The working directory. It must be an absolute path to an existing directory (default: the parent directory of `foreign_exe`). |
| `foreign_args` | **Required for foreign**: comma-separated argv tokens; each entry is exactly one word. The harness substitutes the closed placeholder set `{host}`, `{port}`, `{key-file}`, `{model}`, and `{model-dir}`, and refuses any other brace pair by name. The line must carry `{host}` and `{port}` at least once each: `{host}` is always `127.0.0.1`, and `{port}` is the port the harness assigned. The harness refuses `--host`, `--port`, `--api-key`, `--model`, and `--model-id` by exact name and by strict abbreviation, so the line can never move what the harness owns. |
| `foreign_key` | A truthy value (`true`/`1`/`yes`/`on`) grants the key file. `{key-file}` appears in the line only with this key truthy. |
| `foreign_key_file` | The absolute path the `{key-file}` placeholder carries. The file must be named `<word>.key` and sit directly under a `.simpleharn/keys` directory (no traversal, no subdirectory). The harness validates the path and never reads the file. Only the engine reads it. |
| `foreign_model` | The absolute path to an existing file, substituted for `{model}`. Required when the line uses `{model}`. |
| `foreign_model_dir` | The absolute path to an existing directory, substituted for `{model-dir}`. Required when the line uses `{model-dir}`. |
| `foreign_readiness_path` | The HTTP readiness path (default `/health`). One bare path; no placeholder. |
| `foreign_readiness_status` | The HTTP status that means ready (default `200`). |
| `foreign_readiness_flag` | One bare JSON field name. With this key the readiness answer must be JSON, and the named field must not be `false`. |
| `foreign_stop` | **Later slice.** A row that declares it is refused at scan, naming the key: the first slice launches process-mode rows only. |
| `foreign_container` | **Later slice.** Refused like `foreign_stop`. |

The harness renders strata rows; it never hands the row to the engine. At
every load the harness writes the full profile JSON into
`.simpleharn\strata-profiles` beside the exe (content-addressed
`<model>-<hash>.json`, atomic write, keep-N prune) and launches only its own
staged copy. See "Strata engines" below.

The harness renders basalt rows the same way. At every load it writes the
v2 `{"version": 2, "models": [...]}` config the current server requires into
`.simpleharn\basalt-profiles` beside the exe and launches only its own staged
copy. See "Basalt engines" below.

A Maya row keeps the operator's own JSON config as its L1 input. At every
load the harness reads it, validates every path it names, removes `host`,
`port`, `api_key`, `idle_unload_s`, and `cors_origins`, forces
`model_management` to `false`, and stages the scrubbed copy into
`.simpleharn\maya-profiles` beside the exe (content-addressed
`<model>-<hash>.json`, atomic write, keep-N prune). The spawn rewrites
`--config` to exactly that file. The server writes small sidecars beside the
staged config (`vision-memory.json`, the savings ledger,
`<staged>.shared-settings.json`). A sidecar that carries the staged address
prunes with its render inside the keep-N bound, and an orphan sidecar is
removed. `vision-memory.json` and the savings ledger are single shared files
and stay. The harness never renders a sidecar. A sidecar still held open by a
live server can survive the best-effort delete on Windows. See "Maya engines"
below.

The harness renders xolotl rows the strata way: the row owns the fields and
the harness writes the full serve profile at every load into
`.simpleharn\xolotl-profiles` beside the exe (content-addressed
`<model>-<hash>.json`, atomic write, keep-N prune) and rewrites `--config` to
exactly that staged copy. The operator's own JSON is a value source for the
row, never a launch input. `host`, `port`, and key fields are absent from the
render by construction. See "Xolotl engines" below.

The harness keeps unknown keys for reference and reports them as
`unknown_key` warnings. The model still loads. `host` and `port` keys belong
to the harness and are inert: the bind is forced to loopback, and the port
comes from the category config. `fit_gb` is the exception: it is the engine
calculator's projection slot (see below). The harness ignores and strips a
hand-written value and never books it. Two reserved keys are stripped
silently, with no warning: `bak` is the forensic backup key, and a retired
`external:` line is consumed and stripped.

**Cost sources** decide which number binds admission, and the strongest
source wins. The sources are an `engine_report` (the ninfer container's own
startup reservation), an `engine_status` figure (a process engine's own status
endpoint: see the Strata and Basalt sections), and, for llama, a **Fit**
projection. A guarded `engine_report` or `engine_status` figure above the
declared `vram_gb` books instead of it; the declared value stays the floor.
When
`engines.llama.fit_probe` is on, the harness runs the engine's own
`llama-fit-params` calculator before spawn and books that figure when it
exceeds the declared `vram_gb`. One probe attempt must answer within the
deadline. The default deadline is 30 seconds. The key
`engines.llama.fit_probe_timeout_s` sets the deadline (see `CONFIG.md`). The
harness retries a probe that times out exactly once, at the same deadline. A
probe that exits with an error or cannot start gets no retry. A Fit figure is
**never persisted**, so the stale-measurement failure class cannot exist
for it. The harness re-verifies
it against the calculator's exact version on every launch. On the page a Fit
row reads amber "engine-projected" until a witnessed serve confirms it
within the margin, then it turns green. The colour is a confidence signal;
the number never changes between the two.

**Booking precedence for a VRAM row, strongest first:** a guarded
`engine_report`/`engine_status` above the declared `vram_gb`; a Fit projection
above it; the declared `vram_gb`; a bookable measured pair; the GGUF estimate
`file size x 1.15 + 2`. The declared number is a floor, never a ceiling: a
source above it books instead, and a source at or below it leaves the
declaration in force. A `total_diff` measured pair displays but never books.
An `exact` row with no real source is refused. On a `greedy` row a measured
pair never books; a Fit projection still floors the booking, and the launch
floor remains the gate. Because the Fit figure is dynamic, a declared
`vram_gb` is the stable low-risk booking; enable `engines.llama.fit_probe`
when the row's real footprint is likely above the declaration.


**CPU-resident rows price on RAM, not VRAM** (operator ruling 2026-11-05).
A row with `cpu_offload` on books the host RAM ladder, judged against
`ram_total - ram_reserve_gb - observed ram_used`: the declared `ram_gb`
floor, else the GGUF estimate `size x 1.0 + 2`, and the trusted measured
working set above both. The same ladder words the surface: `/har/models`
`cost_basis` names the booked RAM rung, and a `cpu_offload` flip moves the
row to the other ladder at once. A `ram_gb` never moves a VRAM figure, and
`vram_gb` never moves a RAM figure. The observed figure is
`total - available`: Windows takes availability from `GlobalMemoryStatusEx`,
Linux from `MemAvailable`, which counts reclaimable page cache as available
(`MemFree` is the fallback on kernels without `MemAvailable`). A zero total
answers `None`, and the gate refuses rather than guess.

**A greedy admit on an expert-offload engine frees host RAM first** (operator
ruling 2026-11-06). The engines strata, basalt, maya, and xolotl keep expert
layers in host RAM. When the harness admits a `cost: greedy` row on one of these
engines and the gate has said yes, it first drains every CPU-resident row
whose booked host RAM is greater than `expert_offload_evict_cpu_above_gb`,
largest first, through the same confirmed release the VRAM planner uses. The
load then spawns into reclaimed RAM instead of spilling to SSD. A row that
sits exactly at the threshold stays. A holder that the `evictable_by` matrix
protects, or one inside its `min_turn` guard, is skipped and named in the
log; it never refuses the load. GPU residents are never victims of this
drain, and no host-RAM gate exists for GPU rows: the card gate stays exactly
as it was. Set the key to `0` to disable the rule.

### Engine adapter gate: all serving knobs

Operator ruling 2026-11-15: **the harness MUST support serving config with all
available engine knobs.** Clarification, same day: **a supported engine knob
must be usable by editing the row or config alone; hiding a row is fine if
adding it back still gets the job done.** The gate is "no adapter hotfix to use
a supported knob", not "every knob needs a first-class YAML field".

Every non-harness-owned serving knob must be honored through a typed row key or
a policy-filtered passthrough (an operator config map or an open args/env path
with forced-field refusals). A knob may be hidden from the UI and omitted from
the row template; it is still supported when the config path carries it and the
renderer honors it. Only these harness-owned launch decisions are excluded, and
each exclusion is named in the adapter's manifest:

| Excluded class | Why it stays harness-owned |
|---|---|
| Bind host and port | The harness owns the loopback bind, category port, and `--reuse-port` refusal. |
| Key material | Keys ride harness custody; an engine-side key is never obeyed. |
| Which weights serve | The row names the model; the adapter renders it. |
| Executable and config path | The adapter renders the launcher and the staged profile path. |
| Custody, tokenizer, and static roots | Harness-owned locations; an engine-side path could escape custody. |
| Admission/memory policy | `vram_gb`, `cost`, floor, reserve, and eviction are scheduler decisions, not engine config. |

The checked-in manifests live in
[ENGINE_KNOBS.md](ENGINE_KNOBS.md); each engine's table classifies its keys as
`typed`, `passthrough`, or `forced` and is validated by
`scripts/check-engine-knobs.mjs` in the cardless gate. An engine section here
must stay consistent with its manifest.

The Xolotl `vision` block is typed as `xolotl_vision`; the fork's remaining
non-forced profile keys ride `xolotl_profile_extra`. The Strata equivalents are
`strata_vision` and `strata_profile_extra`. No adapter change is needed to add a
non-forced key that those doors already carry.

### Llama engines

Llama rows (`engine: llama`, the default) run a native `llama-server.exe`.
Two sources name that binary:

- The optional global `llama_server_exe` config key is the default for every
  row. First start prefers a `llama-server.exe` found on PATH and records it
  (see `CONFIG.md`).
- A row may set its own `llama_server_exe`. The value must be an absolute
  path to an existing `llama-server.exe`, and the harness uses it only for
  that row. The working directory follows the executable's parent, so the
  engine DLLs sit beside the chosen binary.

A row override selects a different llama.cpp fork. The fit probe groups its
cached projections by the effective executable, so two forks with the same
argv never share one projection. Two rows, two forks (placeholders, not
machine facts):

```yaml
# row-a.yaml
engine: llama
model: <models-dir>\model-a.gguf
category: WORK
vram_gb: 24
cost: fixed
llama_server_exe: <fork-a-dir>\llama-server.exe
```

```yaml
# row-b.yaml
engine: llama
model: <models-dir>\model-b.gguf
category: AUX
vram_gb: 8
cost: fixed
llama_server_exe: <fork-b-dir>\llama-server.exe
```

`simpleharn import llama <config.yaml>` reads a flat llama.cpp launcher config.
It maps the typed launcher keys to the same-named row keys and drops `host` and
`port`. A junk line, a duplicate key, a blank `model:`, and a forbidden
`extra_args` word refuse the import by name. The `extra_args` value passes
through the existing llama policy filter; a refused word names the harness
mechanism that owns it. `cpu_offload` and `llama_server_exe` are row-only keys:
copy those lines from the row you are replacing, and `--apply` preserves them
byte-verbatim. `--apply <row.yaml>` requires a `llama` row, replaces the emitted
keys, deletes stale typed llama policy knobs that the config no longer
declares, and keeps unrelated row fields, comments, and key order. When the
config omits `name` or `model`, `--apply` leaves the row's existing identity
line untouched; when the config declares one, it replaces the line. The row file
stem is the model identity; a `name` key must match the stem.

### Strata engines

Strata models (`engine: strata`) run in **template mode, the supported
path**. The row yaml carries the profile fields (the `strata_*` keys above),
and the harness renders the full profile JSON at every load. It launches
`python -m serve.server --engine strata --host 127.0.0.1 --config <rendered> --port <assigned>`
in `strata_cwd`. The render is staged under `.simpleharn\strata-profiles`
beside the exe (content-addressed `<model>-<hash>.json`, atomic write,
keep-N prune). The spawn rewrites `--config` to exactly that file, so the
child can never point at another profile. The bind is the forced
`--host 127.0.0.1` argv, and the port is the harness-assigned `--port`;
server.py resolves both flags before any profile key. The rendered profile
therefore carries no `host`, `port`, or key at all. Readiness needs `/health`
200 **and** the JSON `loaded` flag not being `false`, because strata answers
200 while weights stream in. A strata engine starts only when you load it,
or when a client request names it. Booting the harness starts nothing.

**Layout since Strata 0.2.19:** the main install's source checkout stays at
`C:\Strata`, but the runtime moved under `C:\Strata\terminal` — the venv,
`engine\strata.exe`, `engine\strata-vision.exe`, `data`, `serve`, and the run
configs. A row on that install that overrides `strata_exe`, `strata_lib_dirs`,
`strata_vision`, or `strata_args` must name the `terminal\` paths. The separate
`nvfp4` fork keeps its own root and its own paths. The harness-side
defaults are the terminal venv and the terminal working directory; the manual
run configs stay under `C:\Strata\terminal`, and the harness reads them only
through the import CLI.

Measurement: after readiness the harness reads the `engine` block of the
engine's own `GET /metrics` snapshot. The card capture of 2026-11-04 proved
the routes the earlier phases assumed do not carry a footprint: `/status`
is liveness only and `/v1/status` reports no engine VRAM field. The parse
sums `expert_cache_mib + conversation_cache_mib + arena_mib`. These are
COMPONENTS, not a footprint, and the capture states the comparison: the
components total 59.9 GiB against a 69.75 GiB measured hold and the
declared 67.8 row - the engine does not itemize weights or KV, so the
figure is a **lower bound**. The figure carries the `engine_status` stamp.
Above the declared `vram_gb` it books instead of it; the declared floor
remains the booking today and the parse only ever books growth above it.
The harness keeps polling `/metrics` while the engine serves, and it
re-books the resident when a cache move crosses the hysteresis band. With
no answer, the witness sums the bytes over the engine's FULL process tree -
the python launcher, its python server child, the `strata.exe` engine, and
its `strata-vision` child, two levels below the harness child on the
captured serve - and books the `per_process` tree sum. Per-process NVML
answers `[N/A]` on the captured driver, so that fallback cannot book on
that machine; it stays the only full-footprint route where the driver does
report per-process bytes. A free-memory `total_diff` reading displays and
never books. The captured bodies are pinned as test fixtures, so a field-set
drift fails the pin instead of widening a guess.

The external-profile mode is superseded (operator ruling 2026-11-02, row
19): a row that declares `strata_config` is refused at scan. The command
`simpleharn import strata <profile.json>` reads a manual profile and
**emits** the yaml knob block. Add `--apply <row.yaml>` (operator ruling
2026-11-03) to merge the block into the live row in one atomic write:
strata-owned keys and `serve_model` are replaced; `strata_config` and stale
`strata_*` keys are deleted; `category`, `vram_gb`, `cost`, `load_timeout`,
`min_turn`, `launch_only_with_at_least_vram_free`, `context`, `name`, `model`,
`strata_python`, comments, and key order are preserved. A missing,
unreadable, duplicate-key, empty, or non-strata target is refused with a
named reason, and nothing is written. The apply summary counts the row lines
the merge actually changed, not the emitted field count. Without `--apply`,
the command only prints; it never touches the row or the profile file.
`C:\Strata\terminal` stays the
manual-launch home that the harness never reads on the serve path. The
import CLI is the one sanctioned reader. The profile keys `aliases` and
`reasoning_budget_tokens` map to `strata_aliases` and
`strata_reasoning_budget`. A non-string or blank entry in the `aliases`
list refuses the import, and unknown nested `vision` keys stay reported as not
mapped.

### Basalt engines

Basalt models (`engine: basalt`) run the Basalt Python server directly. The
harness launches `python -m serve.server` in `basalt_cwd`. It never uses the
source-tree launcher. The row names the three executed paths: the
interpreter (`basalt_python`), the source root (`basalt_cwd`), and the
engine binary (`basalt_exe`). `serve_model` is the served alias: it rides the
rendered config's model entry and is verified at readiness. The child receives
`USERPROFILE` and `HOME` from the harness for Basalt's model cache; no
other parent environment passes.

The harness renders the config itself. It is the v2 shape the current
server requires: `{"version": 2, "models": [<one model entry>]}`. The model
entry always carries the `alias` and the absolute `.basalt` model path; when
`basalt_parallel` is above `1` it also carries `max-running` with that value,
and at the single-slot default the key is omitted. It also carries `vision`
when `basalt_vision` is set, and every `basalt_sampling` default when set. The
render is staged under `.simpleharn\basalt-profiles` beside the exe
(content-addressed `<model>-<hash>.json`, atomic write, keep-N prune). The
spawn rewrites
`--config` to exactly that file, so the child can never point at another
profile. `serve_model` and `basalt_parallel` ride the model entry only. With
a config file, the server refuses `--alias` on the command line, and the
harness also refuses `--max-running` because the command line would win. The profile
carries no `host`, `port`, `api-key`, `gpu`, or `engine-bin`: those decisions
stay harness-forced and ride the argv (`--host 127.0.0.1`, the
harness-assigned `--port`, the staged `--config`, `--engine-bin`,
`--gpu 0`). `basalt_engine_args` entries append after them, and the
server validates each word against the engine binary before load.

Readiness needs `/health` 200 with the JSON `loaded` flag not being `false`,
because Basalt answers HTTP while weights stream. Then `/v1/models` must
report the `serve_model` alias. For the 482B class, `load_timeout: 1200` is
the recommended starting point for the load floor. A basalt engine starts
only when you load it; booting the harness starts nothing.

Cost starts as the declared `vram_gb` with `cost: fixed`. A fixed row
requires both: a `.basalt` pack's bytes never feed the GGUF size estimate,
and the engine offers no Fit projection. A row may instead declare
`cost: greedy` (operator ruling 2026-11-04: Basalt offloads experts to RAM
dynamically and runs well below its nominal footprint). A greedy row may
omit `vram_gb`: a greedy admit never refuses on the nominal size
(`need_deficit = 0`), and the booking takes at most the room at admit; the
launch floor is the gate. A `vram_gb` present on a greedy row is the last
measured figure: it never refuses the admit and books only up to the room
at admit. The measured pair never books or re-books a greedy row, because
it is offloaded by design. Under `cost: fixed` the measured figure books as
follows. After readiness the harness reads the `engine`
block of the engine's own `GET /metrics` snapshot and books
`expert_cache_mib` alone - 59.9 GiB in the 2026-11-04 capture. The earlier
status routes carry no footprint: `/status` is liveness only and
`/v1/status` reports no engine VRAM field. The other components are
excluded on purpose: expert 59.9 + `arena_mib` 19.8 +
`conversation_cache_mib` 4.0 sum to 83.7 GiB, over the 72 GiB card,
because this serve offloads to RAM (`--ple-io ram`; 72.4 of 95.1 GiB RAM
used) - for a spilling engine a component sum is not a VRAM footprint. The
figure carries the `engine_status` stamp. The measured row (67.4) stays the
booking floor; the parse only ever books growth above it. The harness keeps
polling `/metrics` while the engine serves, and it re-books the resident
when the cache moves across the hysteresis band. With no answer, the
witness sums the bytes of the engine's full process tree - the Python
launcher, its serve child, the `basalt.exe` engine two levels down - and
books the `per_process` tree sum. The Python parent's per-process figure
alone never books. A free-memory `total_diff` reading displays and never
books. The captured bodies are pinned as test fixtures, so a field-set drift
fails the pin instead of widening a guess. Set
`launch_only_with_at_least_vram_free` to the declared cost: Basalt needs
the card, and a loaded stranger must refuse before spawn. On a greedy row
the operator ruling sets the floor at 60 GiB; the operator writes
`launch_only_with_at_least_vram_free: 60` after a build that accepts greedy
rows deploys, because a greedy edit ahead of the new binary drops the row
from the catalog. A greedy row without the key gates at the global
`greedy_launch_min_free_gb` (4.0 GiB default), far below what this engine
needs, so on Basalt the key is effectively required. The engine launches
below its nominal size because the experts ride RAM; the floor keeps the
launch off a thrashed card.

Kill: the harness job object terminates the Python server. Basalt's server
puts the engine child in its own kill-on-close job, so a Python death also
terminates the engine and the crash path cannot orphan it. A card run must
prove VRAM release and no orphan.

Example row (placeholders, not machine facts):

```yaml
model: <models-dir>\basalt\model-482b.basalt
engine: basalt
serve_model: basalt-482b
category: WORK
vram_gb: 40
cost: fixed
launch_only_with_at_least_vram_free: 40
load_timeout: 1200
basalt_python: <basalt-dir>\.venv\Scripts\python.exe
basalt_cwd: <basalt-dir>
basalt_exe: <basalt-dir>\bin\basalt.exe
basalt_parallel: 1
basalt_engine_args: --vram-reserve-mib, 700
```

The `vram_gb` figure and its floor here are illustrative only. Basalt fills
the card's free VRAM up to its reserve policy, so the row must declare the
ceiling you intend. Measure your current card and one witnessed serve, then
write the number; do not copy a figure from a note.

`simpleharn import basalt <basalt_server_config.json>` reads a Basalt v2 server
config and emits the row yaml knob block. An explicit `version` must be `2`; an
omitted `version` is treated as v2. A v1 `{"server": ...}` file refuses with
"Basalt requires v2 config"; malformed, unreadable, empty, or unexpected
configs refuse by name. The verb flattens `models[0]` with the engine's key
normalization (`config_name`: trim, lowercase, `_` to `-`, strip a leading
`--`): the model path comes from the exact `model` key, `alias` accepts
normalized spellings such as `Alias` and `--alias` and maps to `serve_model`,
`parallel` or `max-running` maps to `basalt_parallel` (1..8), `vision` maps to
`basalt_vision`, and the sampling and budget keys map to the `basalt_sampling`
JSON map. Duplicate normalized alias or model spellings refuse by name.
`answer-room` accepts only `auto` or a whole number; a foreign sampling key, a
duplicate spelling, or a non-number refuses. `max-context`, `kv`, and verified
engine keys map to `basalt_engine_args` only through verified Basalt engine argv
doors, as long options; a Basalt server option is never an engine door
(server-only options such as `more-samplers` in `engine{}` or `models[0]` refuse
as server options, and model/server options without a row door report `# not
mapped` by name); an engine key with no verified door is refused or reported as
`# not mapped` with its reason. A harness-owned flag in engine args refuses
with the existing policy owner sentence. Harness-owned keys in the server and
model sections (`server.host`, `server.port`, `models[0].gpu`, `idle-unload`,
`fit-max-tokens`, and the server/model keys of the policy owner table) drop by
name and never emit their values; policy-owned flags placed in `engine{}` or
`basalt_engine_args` refuse with the owner sentence. `basalt_python`,
`basalt_cwd`, and `basalt_exe` are row-only keys: copy those lines from the row
you are replacing. `--apply <row.yaml>` requires a `basalt` row, replaces
emitted keys, preserves the row-only paths byte-verbatim, and deletes stale
`basalt_*` keys outside the preserve-list (`basalt_python`, `basalt_cwd`,
`basalt_exe`, `model`, `serve_model`). When the config omits `alias`, the row
keeps its own `serve_model`; scheduling keys, comments, unrelated fields, and
key order survive.

### Maya engines

Maya models (`engine: maya`) run the Project Maya Python server in front of
its native engine. The harness launches
`<maya_python> -m serve.server --engine maya --host 127.0.0.1 --config <staged> --port <assigned> --idle-unload 0`
in `maya_cwd`. It never uses the `maya.py` launcher: that program opens a
browser when the model is ready, and it may rebuild or recalibrate a config
before starting. Both are decisions the harness owns.

The row's `maya_config` is an L1 artifact. The harness parses it and
validates every path it names before the load gesture: the engine `exe`, the
engine `cwd`, the `tokenizer` directory with its `vocab.json`, and, when the
config carries a `vision` block, its `exe`, `mmproj`, and `model` files. The
config's `model_name` must equal the row's `serve_model`, or the scan
refuses the row. The config's `env` carries the engine's documented settings
with scalar values: `MAYA_*` names, engine-specific names such as `HY4_*`,
`DS4_*`, and `IK2_*`, and the older `STRATA_*` fallbacks. The scan refuses the
names the harness owns by name (the process search path and scratch directory,
the Python interpreter setup, the GPU visibility and device order the harness
pins, and the loader-control namespace); every other legal name passes, so a new
upstream setting needs no adapter change. The harness then removes
`host`, `port`, `api_key`, `idle_unload_s`, and `cors_origins`, forces
`model_management` to `false`, stages the scrubbed JSON content-addressed
under `.simpleharn\maya-profiles` beside the exe, and rewrites `--config` to
exactly that file. When the harness pins a card, it normalizes the staged
config's `gpu` selector to the child's visible index `0` (`0` or `[0]`).
The bind is the forced loopback argv, the port is
harness-assigned, and there is no API key. The forced
`model_management: false` lets no client unload, load, or switch the model
on a managed resident, and the removed `cors_origins` lets no config grant
CORS. The
engine binary and the engine `cwd` stay in the staged copy: the server reads
them from the config, not from argv.

The row can also spell the vision block itself (operator ruling 2026-11-17).
`maya_vision` is a whitespace-separated `k=v` overlay over the closed key set
`exe`, `mmproj`, `model`, `gpu`. The three paths are absolute existing-file
paths and are required together; an overlay path may not contain a space,
because the token dialect splits on whitespace. A key spelled twice is
refused. `gpu` is a strict figure from `true`, `false`, `1`, `0`, `yes`, `no`,
`on`, `off` (case-insensitive) and defaults on; any other value is refused
naming `maya_vision.gpu`. The harness checks the overlay's paths at the scan
and at every load, then merges the block into the staged profile as its
`vision` object. `maya_vision` and an engine-side `vision` object are
alternatives: one or the other, never both. A row that spells the overlay
while its config still carries a `vision` object is refused with a named
conflict before the overlay's own paths are judged; the harness never picks a
winner silently. A row that spells no overlay keeps the rule above: the
engine-side block is existence-checked and never managed.

Readiness is `GET /health` with status 200 whose `model` value is exactly
the `serve_model`. The server probes the port once before the load and
serves only after it, so a closed port is NotYet: only the serving bind
answers 200. The load waits inside `load_timeout`. A Maya row requires
`load_timeout` of 300 seconds or more: a big pack loads for minutes, and the
120-second global default would kill a healthy load. A missing key is a scan
refusal.

`cost: greedy` is the honest class: the expert cache fills VRAM and spills
to RAM and SSD. A greedy row may omit `vram_gb`; the row's
`launch_only_with_at_least_vram_free` is the gate. `cost: fixed` is accepted
with a declared `vram_gb`. `cost: exact` is refused: the engine reports no
computed requirement to book.

The harness job object kills the Python server and every descendant, the
engine and the vision children. No conversation is saved across a harness
swap. Host-RAM booking for the expert tier is a follow-up, not today's
behavior. The scan also derives one raw key from the config. It is the
digits-only token after `--max-context` in the config's own `args`,
spelled with a space or with `=`. The last occurrence wins. The scan
captures it once, beside row validation, and carries it on the entry as
`maya_max_context`. `/har/models` reports this figure as the row's
effective served context, and the display never re-reads the config
file. A config with no such figure leaves no key, and the field answers
`null`. The key is not a yaml key. A hand-written `maya_max_context`
line is unknown to the scan: a config figure replaces it, and with no
config figure the scan removes it. The page can therefore only show the
context the staged config actually launches with.

`simpleharn import maya <config.json>` reads the L1 config through the Maya
adapter doors and emits a row envelope. It emits `engine: maya`, `serve_model`
equal to the config `model_name`, `maya_config` as the absolute existing config
path, and `load_timeout: 300` as the floor. It emits `maya_vision` when the
config carries a `vision` object, plus the named conflict warning that the
overlay and the unchanged config-side object cannot both load. The config file
is never rewritten. `maya_python` and `maya_cwd` are row-only keys to copy from
the old row; the config `exe` is the native engine binary. Legal config `env`
names pass, including names outside `MAYA_*`, and harness-owned, illegal, NUL,
and non-scalar entries refuse by name. `--apply <row.yaml>` requires a `maya`
row, replaces the emitted keys, deletes stale `maya_vision` when the config
omits `vision`, preserves `maya_python` and `maya_cwd` byte-verbatim, preserves
an existing valid `load_timeout` of 300 seconds or more, fills an absent,
below-floor, or invalid `load_timeout` with the 300 second floor, and never opens
or writes the config file. A config-side `vision.gpu` accepts a boolean or the
overlay words `true`, `false`, `1`, `0`, `yes`, `no`, `on`, `off` (trimmed, ASCII
case-insensitive); an absent value emits `true`, and any other value refuses
naming `vision.gpu`.

Do not use the dashboard on a managed instance. The managed server still
serves Maya's own dashboard and management doors on the loopback slot port,
and the harness does not disable them. A local client that posts JSON with
no origin can still change the listen port (`POST /api/port`), which breaks
the harness slot mapping; reload the context (`POST /api/context`,
transient: the next harness load re-renders the staged config); or start an
update (`/api/update`). Keep the dashboard for the manual launch only.

Example row (placeholders, not machine facts):

```yaml
engine: maya
category: WORK
serve_model: <served-id>
cost: greedy
launch_only_with_at_least_vram_free: 60
load_timeout: 1800
maya_python: <maya-dir>\.venv\Scripts\python.exe
maya_cwd: <maya-dir>
maya_config: <maya-dir>\maya-<row>.json
```

A Maya engine starts only when you load it; booting the harness starts
nothing.

### Xolotl engines

Xolotl models (`engine: xolotl`) run the `ds41_generate.exe` engine behind the
`serve_ds41.py` shim. The harness launches
`<xolotl_python> -I <xolotl_launcher> --engine strata --host 127.0.0.1 --config <staged> --port <assigned>`
and waits in `load_timeout`. The shim reads the same serve-profile dialect the
strata server does, so the HTTP contract is strata's: readiness is `GET
/health` with status 200 **and** `loaded: true`, and the measured footprint
books from the `engine` block of `GET /metrics` on the strata path. The `-I`
switch keeps the interpreter out of environment-import noise; the shim changes
its own working directory to the tree root and absolutizes `--config`.

The row renders the profile (operator ruling 2026-11-08): the harness builds
the serve JSON from the `xolotl_*` knobs, existence-checks every path the row
names, stages it content-addressed under `.simpleharn\xolotl-profiles`, and
rewrites `--config` to exactly that file. `serve_model` is required and
becomes the profile's served name; `load_timeout` is required with a floor of
600 seconds. The scan runs the same door as the adapter, so a row that names a
path the disk lacks is refused at rescan, before any load gesture can evict a
resident: the engine `exe`, the launcher, the tokenizer, a relative `-m` that
does not resolve against `xolotl_cwd`, an `--engram` entry (the value splits
on `;` on Windows and `:` on Linux), the `--rank` sidecar, or a named DSpark sidecar
(`STRATA_SERVE_DSPARK`, `STRATA_DSPARK_KEEP`). A DSpark value may carry a
`:float` keep-suffix; the path check strips it. Absence of the DSpark keys
means no DSpark. The env allow-list is uppercase `STRATA_*` names plus the
single curated `GGML_NO_BACKTRACE`; `--host` and `--port` in `xolotl_args` are
refused as harness-forced argv.

The memory posture is a greedy resident that fills the card (ruling 3b):
`cost: greedy` with a mandatory launch floor in
`launch_only_with_at_least_vram_free`. The harness evicts nothing for this
load. A request for the row's own slot replaces that occupant. Select the
floor form by host (operator ruling 2026-11-08):

- On a GUI host, use a numeric floor. Set it to the measured footprint plus a
  margin. The 256K row passed at 66 GiB on the test card. Use 67 GiB there.
  `whole` allows foreign residency only up to `vram_reserve_gb`. A desktop
  that holds more than that reserve refuses the load forever.
- On a dedicated card, use `whole`. The load then starts only when the rest
  of the card is free.

The engine also gates host RAM. It refuses a spawn when the arena plus 3 GiB
exceeds `MemAvailable`. A 56 GiB arena needs about 59 GiB free host RAM.
`--arena-adapt` or a lower arena clears that refusal. A lowered arena can
then put zero experts in VRAM. The first token took about 247 s in that run.
The harness adds no host-RAM gate. The engine refusal stays the gate. The
shipped template `examples/engine-xolotl.yaml` sets neither arena flag.

The row carries the `expert_offload` cell: before the spawn the harness drains
large CPU residents as it does for strata, basalt, and maya. Hybrid VRAM+RAM
booking is deferred (the seam is recorded in `DECISIONS.md`); no host-RAM
figure books the card today. One 256K row only (`--ctx 262144` with
`--kv-q8`): the 32K serve and the manual instance on the operator's own port
stay operator-side, and the two never coexist with a harness load (ruling 7).
Harness loads bind only the 181xx engine plan.

Like strata, the launch rides the custody sidecar: a crashed run's orphan
tree is provably the harness's to reap at the next boot. The measured stamp
appears on the page as a lower bound from the `engine` block components, and
a greedy row never books a measured figure.

Example row (placeholders, not machine facts):

```yaml
engine: xolotl
category: WORK
serve_model: <served-id>
cost: greedy
launch_only_with_at_least_vram_free: 67
load_timeout: 900
xolotl_python: <xolotl-dir>\.venv\Scripts\python.exe
xolotl_launcher: <tools-dir>\serve_ds41.py
xolotl_cwd: <model-root>
xolotl_exe: <build-dir>\ds41_generate.exe
xolotl_tokenizer: <model-root>\tokenizer
xolotl_args: --backend cuda, --experts gpu, --ctx 262144, --kv-q8, -m model\<weights>.gguf
xolotl_env: GGML_NO_BACKTRACE=1 STRATA_PRESTAGE_GIB=1.5
xolotl_gpu: 0
xolotl_reasoning_budget: 32768
```

The import lane `simpleharn import xolotl <profile.json>` maps a manual
profile to the `xolotl_*` row keys. The command accepts a UTF-8 profile with a
byte-order mark. A `vision` block without `gpu` imports as `gpu=false`. A
`--vision` token in `args` beside the vision block is refused by name. Unknown
profile keys and unknown nested `vision.*` keys are reported as not mapped.
`--apply <row.yaml>` requires an `xolotl` target row, preserves
`xolotl_python`, `xolotl_launcher`, and `xolotl_profile_extra` byte-verbatim,
and deletes stale `xolotl_*` keys. The profile's non-forced fork extras stay
reported as `# not mapped` and are never merged into `xolotl_profile_extra`.

A Xolotl engine starts only when you load it; booting the harness starts
nothing.

### Ninfer engines

Ninfer models (`engine: ninfer`) are GPU containers in WSL2 on Windows and in
the local distro on Linux, and they run in **template mode, the only mode** (the
row declares `ninfer_image`). The harness launches them as a short-lived
client: `wsl.exe` on Windows, `bash` locally on Linux. The container outlives the client, so unload reaps it by
name (`docker rm -f <ninfer_container>`), and the release evidence is the port
closing, not the client exit. The client runs the harness's own canonical
script. The harness renders it from your yaml, stages it base64
through a stdin driver to
`~/.simpleharn/autostart/<container-slug>-<content-hash>.sh` (an absolute
`$HOME` path on Linux, where a literal `~` never expands), verifies it by
checksum on the distro before and after the atomic publish, and prunes to
the newest renders of that container. The rendered launch carries the
incident-review guarantees: `--restart no` (nothing revives on a distro boot,
WSL or native Linux, without the harness deciding), a loopback-only publish, and bounded
container logs (`json-file`; defaults 25 MiB x 5, set the keys
`ninfer_log_max_size_mib` and `ninfer_log_max_files` in `CONFIG.md` to
change them). It also carries your profile,
key, and serve args. The engine logs a JSON memory summary at startup into
the container log. The harness reads it from the container's own logs and
books it as the `engine_report` measured figure. The booking takes the
larger figure: the startup reserve, or the post-ready resident. After the
weights land, the new engine writes a `weights ready | W GiB` line plus a
split device line: `rank N | node N device N | budget B GiB | runtime R GiB
| startup free F GiB`. The legacy fork writes one `capacity` line that
carries `runtime` and `free`. The harness books the weights plus the runtime
(W + R) from either shape. A host line that merely says `runtime` never
feeds a VRAM booking. A container that never logs one is measured from free
memory instead and labelled `total_diff`:
shown, never booked. The client then waits for `/health` 200 and then for
`/v1/models` 200. The harness
manages every ninfer model the catalog carries. It never registers or
monitors servers you started manually; it only subtracts them from VRAM
through the witness.

If a harness crash orphans a container, the next load of that name
reconciles the state: the harness removes the stale container before
autostart runs. At boot, the harness reclaims an orphan only when it can
prove ownership: the name is declared by a `ninfer` model, the name is
legal, and the claim ledger proves this harness started it. Otherwise the
harness warns and leaves the container alone. A running container that
matches a catalog `ninfer_container` but holds no claim is therefore never
killed, and it is never silent either. Boot and every rescan name it in the
log, in `/har/status.stranded_containers`, and in an amber page badge. Its
VRAM stays occupied, and the harness never reclaims it (report only). The
harness refuses duplicate `ninfer_container` names across models at scan,
because reaping is by name.

#### Capacity-dialect probe

Engine images speak two capacity dialects. The `iamwavecut/ninfer-all` fork
accepts `--kv-capacity` (tokens). NInfer master `22c225b0` and newer accept
`--context-capacity` (a byte size or `auto`) and removed the old name. The
harness never guesses which one a row needs; it asks the image.

- Before every ninfer load the harness runs `docker image inspect` for the
  image ID. A stable ID with a stable `ninfer_serve_cmd` reuses the stored
  verdict, so no repeated container start.
- A new ID, a rebuilt tag, or a changed serve command re-runs
  `docker run --rm <image> <serve_cmd> --help`. The cache keys the verdict
  by image ID, not by tag.
- Help that names `--context-capacity` decides the new dialect. Help that
  names `--kv-capacity` decides the legacy dialect. Help that names neither
  refuses the load and names the image. The probe is bounded (20 s),
  hidden, and starts no engine: no GPU, no port, no volume, no claim.
- The probe runs only at the two load boundaries: the `/har/load` handler
  and the proxy cold load a request triggers. Booting the harness still
  starts nothing. `preflight_spec` stays pure and still refuses before any
  eviction.
- The new-dialect engine writes its post-ready figures on a split device
  line: `rank N | ... | runtime R GiB | startup free F GiB`, beside a
  `weights ready | W GiB` line. The legacy fork keeps both figures on one
  `capacity` line. The booked source is the `rank` device line (new engine)
  or the `capacity` device line (legacy fork). The harness books W + R from
  either shape. A host line with the same words stays inert.

A new-dialect row must declare `ninfer_context_capacity` (see the key
table). Its launch renders `--max-context` from the profile and
`--context-capacity` from the key. It never renders `--kv-capacity`. A
legacy-fork row keeps the historic render byte for byte and must not
declare the key: the harness refuses that pair and names the key. `auto`
is an explicit opt-in: the engine sizes the pool itself, the harness logs
a warning, and admission still books the declared or measured figure,
never the engine-sized pool.

#### autostart.sh template

The authoritative template is compiled into the harness
(`CANONICAL_NINFER_SCRIPT`), and the launch renders and stages that
template. You never edit it. The repository carries an exact copy at
[ninfer-autostart-template.sh](../../ninfer-autostart-template.sh), beside
`README.md`. The copy holds placeholders that the harness fills at load.
A full parity test fails on any drift between the copy and the canonical
template. That copy shows the exact canonical template, not a rendered
launch. The release package does not include the template. The harness
invokes the staged script in the distro
(`bash <staged-script> <profile> <key|nokey> <port>`): the profile and
key choice are already rendered into the script, and `$3` is the **host**
publish port the harness assigned. The script demands it: a missing `$3`
fails the launch instead of borrowing another number. The script exits once
the container is starting, and the
harness then polls `/health` and `/v1/models` itself. The rendered container
name is the model's `ninfer_container`.

Notes:

- `--publish 127.0.0.1:...` keeps the container loopback-only. The rendered
  launch never writes anything else; a wider publish would expose an
  unauthenticated engine to your LAN, and only the `key` mode (with a real
  key file under `$HOME/.simpleharn/keys/`) would make that safe.
- `--restart no` is not a preference. A `--restart` policy revives
  containers on a distro boot outside any harness decision, with no ledger entry
  and no reap path (the NINFER-8004 incident). The rendered script hard-codes
  it.
- R10 namespaces: the container's internal port is a **third namespace**,
  disjoint from the manual (`protected_ports`) and harness (listeners,
  engine plan) sets. The rendered launch binds `ninfer_internal_port`
  (default **8808**, the harness internal number). The harness refuses a row that
  borrows a protected, listener, or engine-plan number at load, and the
  rescan names it.
- The name-scoped `docker rm -f` before `docker run` makes the launch
  idempotent, and it complements the harness's orphan reconciliation.
- The `--log-driver json-file --log-opt` pair bounds container logs.
  Template mode always sets them, so a week of a serving engine never fills
  the distro.
- `serve_model` in the model yaml must match `--model-id`, or the harness
  records a served-id warning.
- The staged script needs no `chmod` for the harness: it is always run with
  `bash`, so the shebang is documentation.

### Foreign engines

An `engine: foreign` row runs a program the harness does not know. The program
serves one model on one port, under the same supervision a typed engine gets:
the harness picks the port, forces the loopback bind, and owns the key, the
weights, and the stop path.

The adapter boots only when the config sets `allow_foreign_engine: true` (see
`CONFIG.md`). Without the grant, the scan accepts the row and the apply step
drops it with the unknown-engine reason, visible on the page. The boot writes a
warning when the grant is on: the operator vouches for every foreign row on
this machine.

The launch uses no shell. The argv is `foreign_exe` followed by the rendered
`foreign_args`. The closed placeholder set is `{host}`, `{port}`, `{key-file}`,
`{model}`, and `{model-dir}`; an unknown brace pair is refused by name. `{host}`
is always `127.0.0.1`, `{port}` is the assigned port, and the line must carry
both. The words `--host`, `--port`, `--api-key`, `--model`, and `--model-id` are
refused by exact name and by strict abbreviation: those decisions are
harness-owned and travel through a placeholder or an owning row key. A longer
engine option that only extends a reserved word (for example
`--host-cache-mib`) passes.

The harness never reads the key file. The row names the path, the harness
validates that it sits directly under a `.simpleharn/keys` directory and is
named `<word>.key`, and the path travels only inside argv.

Readiness is `GET foreign_readiness_path` on the assigned port: `/health` with
status `200` by default. `foreign_readiness_flag` adds one rule: the answer must
be JSON and the named field must not be `false`.

This slice starts and supervises the process; it has no stop hook and no
container mode. `foreign_stop` and `foreign_container` are refused, naming the
key and the later slice. The adapter measures nothing. A `cost: fixed` row books
its declared `vram_gb`, a `cost: greedy` row runs under the launch floor, and
`cost: exact` is refused: the foreign adapter promises no engine-computed
measurement.
