---
title: CLI reference
owner: operator
status: active
audience: [user, operator, agent]
source_of_truth_for: [command-line verbs, exit behavior]
last_reviewed: 2026-12-21
review_trigger: behavior-change, release
---

# CLI reference

Up: `docs/DOCS_README.md`. This file owns the command-line surface of
`simpleharn` (`simpleharn.exe` on Windows). The model-row schema and the
per-engine keys live in
`docs/reference/MODELS.md`.

## Run the harness

A command line that does not start with `import` boots the harness. Boot
runs the single-instance guard, reads the config, binds the listeners, and
starts no engine before a load. Two entry points run it:

- `SimpleHarn.vbs` beside the exe: starts the harness with no console
  window.
- `simpleharn.exe` directly: shows the live tracing console.

Autostart and the file layout live in `docs/reference/OPERATIONS.md`.

## `--version`

`simpleharn --version` prints two lines and exits 0:

```text
version 1.7.0
release 1.7.0
```

`version` is the crate semver. `release` is the exact tag embedded by the
tagged clean build, or `none` for an untagged or dirty tree. `-V` is accepted
as an alias of `--version` and prints the same two lines. The flag reads no
config, writes no file, and binds no listener; release packaging uses it to
prove the artifact's identity.

The embedded release identity has a build-time override: set the
environment variable `SIMPLEHARN_RELEASE_TAG` for the build (`build.rs`).
The override stands first, so a release build names its tag without a
clean checkout. The build embeds the value when it parses as a release
identity: `x.y.z` or `x.y.z.h`, digits only, with one optional leading
`v`. The binary then reports that value as its release identity: on
`--version`, in the `/har/status` `release` field, and in the boot
banner. A value that does not parse falls through to the checkout probe.
The build never fails on an override value.

## `import strata`

The migration verb. It is the migration tool for a manually managed
Strata profile: it reads the profile and emits the model-row YAML knob block.
It is a command, not a serve: no single-instance guard, no config read, and
no listener. It is the only sanctioned reader of a manual Strata profile.

Print the block, write nothing:

```text
simpleharn import strata <profile.json>
```

The YAML knob block goes to stdout. stdout carries only that YAML, with no
log decoration, so you can pipe it. The command touches neither the profile
file nor any model row.

Merge the block into a live row:

```text
simpleharn import strata <profile.json> --apply <row.yaml>
```

`--apply` merges the block into the row file in one atomic write. Strata-owned
keys and `serve_model` are replaced. `strata_config` and stale `strata_*` keys
are deleted. `category`, `vram_gb`, `cost`, `load_timeout`, `min_turn`,
`launch_only_with_at_least_vram_free`, `context`, `name`, `model`,
`strata_python`, comments, and key order are preserved. The reply line counts
the row lines the merge changed. The merge key rules are in
`docs/reference/MODELS.md` (Strata engines).

## `import xolotl`

The migration verb for a manually managed Xolotl profile. It reads the profile
and emits the model-row YAML knob block. It is a command, not a serve: no
single-instance guard, no config read, and no listener. It is the sanctioned
reader of a manual Xolotl profile.

Print the block, write nothing:

```text
simpleharn import xolotl <profile.json>
```

The YAML knob block goes to stdout. stdout carries only that YAML, with no
log decoration, so you can pipe it. The command touches neither the profile
file nor any model row.

Merge the block into a live row:

```text
simpleharn import xolotl <profile.json> --apply <row.yaml>
```

`--apply` merges the block into the row file in one atomic write. The target
row must be an `xolotl` row. Xolotl-owned keys and `serve_model` are replaced.
Stale `xolotl_*` keys are deleted, including a legacy `xolotl_config` line.
`xolotl_python`, `xolotl_launcher`, and `xolotl_profile_extra` are preserved
byte-verbatim: `xolotl_python` and `xolotl_launcher` are row-only keys the
profile does not carry, and the profile's fork extras stay reported as `# not
mapped` and are never merged into `xolotl_profile_extra`. Copy those lines from
the row you are replacing. `category`, `vram_gb`, `cost`, `load_timeout`,
`min_turn`, `launch_only_with_at_least_vram_free`, `name`, `model`, comments,
and key order are preserved. The reply line counts the row lines that changed.
The mapping rules and the vision key set are in `docs/reference/MODELS.md`
(Xolotl engines).

## `import llama`

The migration verb for a flat llama.cpp launcher config. It reads the config
and emits the model-row YAML knob block. It is a command, not a serve: no
single-instance guard, no config read, and no listener. It is the sanctioned
reader of an operator llama config.

Print the block, write nothing:

```text
simpleharn import llama <config.yaml>
```

The YAML knob block goes to stdout. stdout carries only that YAML, with no log
decoration, so you can pipe it. The command touches neither the config file nor
any model row. The verb maps the launcher key set to the same-named row keys,
drops `host` and `port` by name, and refuses junk, duplicate keys, a blank
`model:`, and a forbidden `extra_args` word. A forbidden word names the owning
harness mechanism.

Merge the block into a live row:

```text
simpleharn import llama <config.yaml> --apply <row.yaml>
```

`--apply` merges the block into the row file in one atomic write. The target
row must be a `llama` row. Emitted keys are replaced; stale typed llama policy
knobs the config no longer declares are deleted. `name` and `model` are replaced
when the config declares them and left untouched when it omits them.
`cpu_offload` and `llama_server_exe` are
preserved byte-verbatim: they are row-only keys the config does not carry, so
copy those lines from the row you are replacing. `category`, `vram_gb`, `cost`,
`load_timeout`, `launch_only_with_at_least_vram_free`, comments, unrelated row
fields, and key order are preserved. The reply line counts the row lines that
changed. The row file stem is the model identity; a `name` key must match the
stem. The mapping rules and the policy filter are in `docs/reference/MODELS.md`
(Llama engines).

## `import basalt`

The migration verb for a Basalt v2 server config. It reads the config and emits
the model-row YAML knob block. It is a command, not a serve: no single-instance
guard, no config read, no listener, and no engine start. It is the sanctioned
reader of an operator Basalt config.

Print the block, write nothing:

```text
simpleharn import basalt <basalt_server_config.json>
```

stdout carries only the YAML block, with no log decoration. An explicit
`version` must be `2`; an omitted `version` is treated as v2. A v1
`{"server": ...}` file refuses with "Basalt requires v2 config". Malformed
JSON, an unreadable file, an empty file, a missing or empty `models` list, and
an unexpected top-level key refuse by name.

The mapper flattens `models[0]` with the engine's key normalization
(`config_name`: trim, lowercase, `_` to `-`, strip a leading `--`). The model
path comes from the exact `model` key; `alias` accepts normalized spellings
such as `Alias` and `--alias`, and maps to `serve_model`. Duplicate normalized
alias or model spellings refuse by name. It maps `parallel` or `max-running` to
`basalt_parallel` (whole number `1..=8`), `vision` to `basalt_vision`, and the
sampling and budget keys (`temperature`, `top-p`, `top-k`, `min-p`,
`presence-penalty`, `frequency-penalty`, `repetition-penalty`,
`penalty-last-n`, `seed`, `reasoning-budget-tokens`, `thinking-loop-tokens`,
`answer-room`) to the `basalt_sampling` JSON map. `answer-room` accepts only
`auto` or a whole number; a foreign sampling key, a duplicate spelling, or a
non-number refuses by name. `max-context`, `kv`, and verified engine keys map to
`basalt_engine_args` only through verified Basalt engine argv doors, as long
options with the engine's forms. A Basalt server option is never an engine
door: a server-only option such as `more-samplers` in `engine{}` or `models[0]`
refuses as a server option, and model/server options without a row door are
reported `# not mapped` by name. An engine key with no verified door is refused
or reported as `# not mapped` with its reason. A forbidden harness-owned flag in
engine args refuses with the existing policy owner sentence.

Harness-owned keys in the server and model sections drop by name and are never
emitted: `server.host`, `server.port`, `models[0].gpu`, `idle-unload`,
`fit-max-tokens`, and the server/model keys the Basalt policy owner table owns.
A policy-owned flag placed in `engine{}` or `basalt_engine_args` refuses with
the existing policy owner sentence. A dropped value never reaches stdout or the
row. `basalt_python`, `basalt_cwd`, and `basalt_exe` are row-only keys: copy
those lines from the row you are replacing.

Merge the block into a live row:

```text
simpleharn import basalt <basalt_server_config.json> --apply <row.yaml>
```

`--apply` merges the block into the row file in one atomic write. The target row
must be a `basalt` row. Emitted keys are replaced or appended. Stale `basalt_*`
keys are deleted outside the preserve-list (`basalt_python`, `basalt_cwd`,
`basalt_exe`, `model`, `serve_model`). The three execution paths survive
byte-verbatim; `serve_model` survives when the config omits `alias`; and
`category`, `vram_gb`, `cost`, `load_timeout`,
`launch_only_with_at_least_vram_free`, `min_turn`, `name`, unrelated row
fields, comments, and key order are preserved. The reply line counts the row
lines that changed. A second apply is a fixed point.

## `import maya`

The migration verb for a Project Maya L1 JSON config. It reads the config,
validates it through the Maya adapter doors, and emits the model-row YAML
envelope. It is a command, not a serve: no single-instance guard, no config
read, no listener, and no engine start. It is the sanctioned reader of an
operator Maya config. It never rewrites the config file.

Print the envelope, write nothing:

```text
simpleharn import maya <config.json>
```

stdout carries only the YAML block, with no log decoration. The config path
must be an absolute existing file. The command validates the config through the
Maya adapter doors: UTF-8 JSON with an optional BOM and a top-level object;
`model_name`; `exe`, `cwd`, and `tokenizer` with `vocab.json`; `args` as a
string-token list; `log` absolute with an existing parent; `gpu` shape; `env`
rules; and the config-side `vision` paths. It emits `engine: maya`,
`serve_model` equal to the config `model_name`, `maya_config` as the config
path, `load_timeout: 300` (the Maya floor), and `maya_vision` when the config
carries a `vision` object. `maya_python` and `maya_cwd` are row-only keys:
copy those lines from the row you are replacing. The config's `exe` is the
native engine binary, not the Python interpreter.

The config `env` follows the adapter truth. Legal names pass, including names
outside `MAYA_*` such as `HY4_*`, `DS4_*`, `IK2_*`, `STRATA_*`, and new upstream
names. Harness-owned names, the `LD_*` and `DYLD_*` namespaces, illegal names,
NUL values, and non-scalar values refuse by name. The import does not print env
values.

When the config carries a `vision` object, the import emits a `maya_vision`
overlay over `exe`, `mmproj`, `model`, and `gpu`, and reports the named conflict
`maya_vision conflicts with the config's own vision object: remove one; harness
refuses silent precedence`. The config-side `gpu` accepts a boolean or one of
the overlay words `true`, `false`, `1`, `0`, `yes`, `no`, `on`, `off` (trimmed,
ASCII case-insensitive); an absent `gpu` emits `true`, and any other value
refuses naming `vision.gpu`. The config-side `vision` object and the row overlay
are alternatives. Remove one before load. The import never removes or rewrites
the config-side block. A config without `vision` emits no overlay and no
conflict.

Merge the envelope into a live row:

```text
simpleharn import maya <config.json> --apply <row.yaml>
```

`--apply` merges the envelope into the row file in one atomic write. The target
row must be a `maya` row. Emitted keys are replaced or appended. Stale
`maya_vision` is deleted when the config omits `vision`; unrelated keys are
preserved. `maya_python` and `maya_cwd` are preserved byte-verbatim. An existing
`load_timeout` of 300 seconds or more is preserved byte-verbatim; an absent,
below-floor, or invalid value takes the 300 second floor. `category`, `vram_gb`, `cost`,
`load_timeout`, `launch_only_with_at_least_vram_free`, `min_turn`, `name`,
unrelated row fields, comments, and key order are preserved. The `maya_config`
target file is never opened, written, or rewritten. The reply line counts the
row lines that changed. A second apply is a fixed point.

## `import ninfer`

The refusal-only migration door for the removed legacy `ninfer_autostart`
launch path. It is a command, not a serve: no single-instance guard, no config
read, and no listener. It opens no script, touches no target row, and emits no
yaml; harness log sink initialization is normal process startup.

```text
simpleharn import ninfer <legacy-script>
```

Every invocation refuses with the engine migration sentence. The sentence
names `ninfer_autostart` and template mode, and it declares the required keys
`ninfer_image`, `ninfer_model_name`, `ninfer_artifact`, and
`ninfer_model_roots`. The refusal applies to an existing path, an absent path,
a missing or empty path, `--apply <row.yaml>`, and malformed extra arguments.
The command opens no script, touches no target row, emits no yaml, and exits
with a non-zero code; harness log sink initialization is normal process startup.
Template mode requirements and the `ninfer_image` companions are in
`docs/reference/MODELS.md` (Ninfer engines).

## Exit behavior

- A successful print or apply exits with code `0`.
- A refused import names the reason on the tracing stream and exits with a
  non-zero code. A refused `--apply` writes nothing: a missing, unreadable,
  duplicate-key, empty, or wrong-engine target is refused with a named reason.
- `import ninfer` refuses every argument shape with the migration sentence and
  exits with a non-zero code. It opens no script, touches no target row, and
  emits no yaml; harness log sink initialization is normal process startup.
- For every other lane, a wrong verb, a missing profile path, or an extra
  argument prints the usage line and exits with a non-zero code.
