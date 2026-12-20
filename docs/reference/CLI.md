---
title: CLI reference
owner: operator
status: active
audience: [user, operator, agent]
source_of_truth_for: [command-line verbs, exit behavior]
last_reviewed: 2026-12-20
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
version 1.6.0
release 1.6.0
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

## Exit behavior

- A successful print or apply exits with code `0`.
- A refused import names the reason on the tracing stream and exits with a
  non-zero code. A refused `--apply` writes nothing: a missing, unreadable,
  duplicate-key, empty, or wrong-engine target is refused with a named reason.
- A wrong verb, a missing profile path, or an extra argument prints the usage
  line and exits with a non-zero code.
