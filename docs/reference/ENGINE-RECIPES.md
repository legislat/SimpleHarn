---
title: Engine setup recipes
owner: operator
status: active
audience: [user, operator, agent]
source_of_truth_for: [minimal engine setup for the harness]
last_reviewed: 2026-12-21
review_trigger: engine-change, release
---

# Engine setup recipes

Minimal recipes for the engines the harness runs, for an installed engine or a
fresh install. Rows go in `ModelConf/`; restart or rescan after you add one.
The harness forces the bind, the port and the key. The YAML file stem is the
model identity: a `name` key that differs from the stem is refused at scan,
so rename the file or drop the key. Ready rows are in
[examples/README.md](../../examples/README.md).

Use `cost: greedy` with a launch floor for an engine that offloads experts;
`cost: fixed` with `vram_gb` for a fixed resident. `load_timeout` is the
cold-load deadline.

Paths below use Windows spellings. On Linux use POSIX absolute paths, the
virtualenv `bin/python`, and the engine binary without `.exe`. Engine packs and
models may stay on the Windows drives under `/mnt`; the row must name the
host-native path, because the harness does not translate it.

## llama.cpp

Upstream: [llama.cpp](https://github.com/ggml-org/llama.cpp) (README,
releases).

**Already installed.** Use the directory that holds `llama-server.exe` and its
DLLs.

```yaml
name: my-llama
engine: llama
model: <models>\<model>.gguf
context: 16384
vram_gb: 24
cost: fixed
load_timeout: 1200
```

**Not installed.** Download the CUDA x64 archive and the matching `cudart`
archive from the releases page. Extract both into one directory, so the DLLs
sit beside `llama-server.exe`. Then use the row above.

`cpu_offload: true` runs the model on host RAM.

**Fit probe.** When the configuration sets `fit_probe: true`, a source build
or install must also build and place the sibling `llama-fit-params`
(`llama-fit-params.exe` on Windows) next to `llama_server_exe`. On Linux the
pair is `llama-server` and `llama-fit-params`. A server-only build leaves the
probe warning `fit tool not found` and leaves the llama rows on the cost
ladder.

**Which binary.** The `llama_server_exe` key in `simpleharn.json` is an
optional global default. First start detects a `llama-server.exe` on PATH and
records it. A row may set `llama_server_exe` to pick a different llama.cpp
fork for that model only; the path must be an absolute path to an existing
`llama-server.exe` (`llama-server` on Linux). The engine DLLs must sit beside
the chosen binary. Two
rows on two forks (placeholders, not machine facts):

```yaml
name: llama-fork-a
engine: llama
model: <models>\<model-a>.gguf
vram_gb: 24
cost: fixed
llama_server_exe: <fork-a-dir>\llama-server.exe
```

```yaml
name: llama-fork-b
engine: llama
model: <models>\<model-b>.gguf
vram_gb: 8
cost: fixed
llama_server_exe: <fork-b-dir>\llama-server.exe
```

## Strata

Upstream: [Niko1221/Strata](https://github.com/Niko1221/Strata) (README install,
[SOURCE_INSTALL.md](https://github.com/Niko1221/Strata/blob/main/docs/SOURCE_INSTALL.md)).

**Already installed.** Use the root that holds `serve/`, `.venv/`,
`<strata-root>\engine\strata.exe` and the engine pack.

```yaml
name: my-strata
engine: strata
model: strata://<pack-name>
strata_exe: <strata-root>\engine\strata.exe
strata_tokenizer: <pack>\tokenizer
strata_args: --pack, <pack>, --native, <dense>.gguf, --ple-gguf, <ple>.gguf, --expert-profile, <expert-profile.bin>, --max-context, 262144, --kv, int8, --ple-io, direct
strata_lib_dirs: <strata-root>\.venv\Lib\site-packages\nvidia\cu13\bin\x86_64
strata_env: STRATA_ROUTE_PRIOR=0 STRATA_KVA=0
serve_model: <engine model_name>
category: WORK
cost: greedy
launch_only_with_at_least_vram_free: 60
load_timeout: 1800
```

**Not installed.** Run the official Windows installer:

```powershell
irm https://github.com/Niko1221/Strata/releases/latest/download/install.ps1 | iex
```

On Linux install from source. On Windows use the installer above, or build from source per [SOURCE_INSTALL.md](https://github.com/Niko1221/Strata/blob/main/docs/SOURCE_INSTALL.md). The installer prepares the
engine and the Python environment; it can also download a model. Then use the
row above.

On Linux `strata_exe` is `<root>/engine/strata`, the virtualenv is
`<root>/.venv/bin/python`, and `strata_lib_dirs` is usually unnecessary. Keep
engine tuning in `strata_args`.

## Basalt

Upstream: [jesdga95/basalt](https://github.com/jesdga95/basalt) (README quick
start, [model-file.md](https://github.com/jesdga95/basalt/blob/main/docs/model-file.md)).

**Already installed.** Use the root that holds `serve/`, `.venv/`,
`<basalt-root>\bin\basalt.exe` and a `.basalt` pack of the same generation.

```yaml
name: my-basalt
engine: basalt
model: <models>\<pack>.basalt
serve_model: <served id>
basalt_python: <basalt-root>\.venv\Scripts\python.exe
basalt_cwd: <basalt-root>
basalt_exe: <basalt-root>\bin\basalt.exe
category: WORK
cost: greedy
launch_only_with_at_least_vram_free: 60
load_timeout: 1800
```

**Not installed.**

```powershell
git clone https://github.com/jesdga95/basalt && cd basalt
cmake -S . -B build -DCMAKE_BUILD_TYPE=Release
cmake --build build -j
pip install -r requirements.txt
```

Make or copy a `.basalt` pack with [model-file.md](https://github.com/jesdga95/basalt/blob/main/docs/model-file.md); v0.2.x reads pack
version 2. Then use the row above. On Linux the binary is `bin/basalt`, the
virtualenv is `.venv/bin/python`, and the harness renders the v2 profile the
newer server requires.

## Project Maya

Upstream: [mw00/project-maya](https://github.com/mw00/project-maya) (README
quick start and install).

**Already installed.** Use the root that holds `serve/`, `.venv/`,
`<maya-root>\build\maya.exe` and a model JSON config.

```yaml
name: my-maya
engine: maya
maya_python: <maya-root>\.venv\Scripts\python.exe
maya_cwd: <maya-root>
maya_config: <maya-root>\maya-<model>.json
serve_model: <config model_name>
category: WORK
cost: greedy
launch_only_with_at_least_vram_free: 60
load_timeout: 1800
```

**Not installed.**

```powershell
git clone https://github.com/mw00/project-maya.git && cd project-maya
.\START-MAYA.bat
```

On Linux run the setup script (`setup.sh`). The setup builds the engine, downloads a model and
writes the JSON config. Then use the row above.

The harness runs `serve.server` directly, not `maya.py`. Keep the config
`model_name` equal to `serve_model`; the harness ignores `host`, `port`,
`api_key`, `cors_origins` and `idle_unload_s`.

## Xolotl

Upstream: a source install (no public release). The engine is
`ds41_generate.exe` (`ds41_generate` on Linux); the harness drives it through
the `serve_ds41.py` shim, which speaks the Strata serve-profile dialect. Build
the engine per its `WINDOWS.md` on Windows, or from the Linux tree, and place
the tokenizer, the weights and the sidecars under one model root.

**Already installed.** Use the build that holds `ds41_generate.exe`, the
directory that holds `serve_ds41.py` with its Python environment, and the
model root. The relative `-m` cache workaround needs the model root as
`xolotl_cwd`.

```yaml
name: my-xolotl
engine: xolotl
xolotl_python: <xolotl-dir>\.venv\Scripts\python.exe
xolotl_launcher: <tools-dir>\serve_ds41.py
xolotl_cwd: <model-root>
xolotl_exe: <build-dir>\ds41_generate.exe
xolotl_tokenizer: <model-root>\tokenizer
serve_model: <served-id>
xolotl_args: --backend cuda, --experts gpu, --ctx 262144, --kv-q8, -m model\<weights>.gguf
xolotl_env: GGML_NO_BACKTRACE=1 STRATA_PRESTAGE_GIB=1.5
xolotl_gpu: 0
xolotl_reasoning_budget: 32768
category: WORK
cost: greedy
launch_only_with_at_least_vram_free: 67
load_timeout: 900
```

The harness renders its own serve profile from these knobs and stages it; the
operator JSON a manual launch uses is a value source, never a launch input.
`load_timeout` needs 600 seconds or more. On Linux the `--engram` list splits
with `:`, on Windows with `;`. A DSpark sidecar named in
`xolotl_env` must exist on disk, or the scan refuses the row by path. A
harness load and a manual instance on the operator's own port never coexist:
stop the manual serve before loading the row.

Set the launch floor by host (operator ruling 2026-11-08). On a GUI host, use
a numeric floor. Set it to the measured footprint plus a margin. The 256K row
passed at 66 GiB on the test card. Use 67 GiB there. `whole` is the posture
for a dedicated card. It allows foreign residency only up to `vram_reserve_gb`.
A desktop that holds more than that reserve refuses the load forever.

The engine also gates host RAM. It refuses a spawn when the arena plus 3 GiB
exceeds `MemAvailable`. A 56 GiB arena needs about 59 GiB free. `--arena-adapt`
or a lower arena clears that refusal. A lowered arena can put zero experts in
VRAM. The first token took about 247 s in that run. The harness adds no
host-RAM gate. The engine refusal stays the gate. See
[MODELS.md](MODELS.md#xolotl-engines) for the full Xolotl rules.

## NInfer (ninfer)

Upstream (container path): [Neroued/ninfer](https://github.com/Neroued/ninfer)
and [iamwavecut/ninfer-all](https://github.com/iamwavecut/ninfer-all). The native
Windows [NInferno](https://github.com/Brontir/NInferno) build is a separate
manual path; the harness does not launch it.

**Already installed.** The harness path is the container template. Use Docker
in WSL on Windows; on Linux the Docker daemon in the same distro serves it and
no `wsl_*` key is needed. Name the model roots and the `.ninfer` artifact.

```yaml
name: my-ninfer
engine: ninfer
model: ninfer://<container>:8080/<id>
ninfer_image: <image>:local
ninfer_container: <container>
ninfer_model_name: <artifact directory>
ninfer_artifact: <artifact>.ninfer
ninfer_model_roots: <wsl-root-1>,<wsl-root-2>
ninfer_profile: b
serve_model: <id>
category: WORK
vram_gb: 26
load_timeout: 600
```

**Not installed.** Install Docker in WSL and build or pull the `ninfer` or
`ninfer-all` image from those repositories. Put the `.ninfer` artifact under one
of the model roots. Then use the row above.

The native Windows build is a separate manual path; the harness does not launch
it. Use the space form for serve flags (`--flag value`), never `--flag=value`.

## Foreign (foreign)

Upstream: none. The `engine: foreign` row is the door for an
operator-vouched OpenAI-compatible server of your own. The program serves
one model on one port, under the same supervision a typed engine gets. The
harness picks the port and forces the loopback bind. The config key
`allow_foreign_engine` must be `true`, or the row is dropped with the
unknown-engine reason.

**Already installed.** Use the absolute path of the engine program. The
template is `examples/engine-foreign.yaml`; the full rules are in
[MODELS.md](MODELS.md#foreign-engines).

```yaml
name: my-foreign
engine: foreign
category: WORK
vram_gb: 12
foreign_exe: <engine-dir>\my-engine.exe
foreign_args: --model-path, {model}, --listen, {host}, --port-slot, {port}
foreign_model: <models>\<weights>.bin
```

Required keys: `foreign_exe` and `foreign_args`. The argv renders with no
shell, one word per comma-separated entry. The closed placeholder set is
`{host}`, `{port}`, `{key-file}`, `{model}`, and `{model-dir}`. Any other
brace pair is refused by name. The line must carry `{host}` and `{port}`.
`--host`, `--port`, `--api-key`, `--model`, and `--model-id` are refused
by name. `foreign_model` names the weights file that `{model}` carries;
it is required when the line uses `{model}`.

`foreign_cwd` is optional and defaults to the parent directory of
`foreign_exe`. With `foreign_key: true`, the line must carry
`{key-file}`, and the row must name `foreign_key_file`. The key file must
be named `<word>.key` and sit directly under a `.simpleharn/keys`
directory. The harness validates the path and never
reads the file. Readiness is `GET /health` for status 200 on the assigned
port by default. `foreign_readiness_path`, `foreign_readiness_status`,
and `foreign_readiness_flag` override it. `foreign_stop` and
`foreign_container` are refused today, naming the later slice.

## Verify

1. Add the row to `ModelConf/`, then restart the harness or rescan.
2. Load the model and wait for `serving`.
3. Send a chat to the category listener; expect HTTP 200.
4. Unload; the port closes and the card frees.
