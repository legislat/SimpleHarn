//! The shared engine-config import skeleton (`simpleharn import strata
//! <profile.json>`, `simpleharn import xolotl <profile.json>`,
//! `simpleharn import llama <config.yaml>`,
//! `simpleharn import basalt <basalt_server_config.json>`, and
//! `simpleharn import maya <config.json>`; `--apply`): read a manual profile,
//! flat launcher config, Basalt v2 config, or Maya L1 config through the shared
//! reader, map it to one structured field list, emit the row yaml the harness
//! renders from, and — only under `--apply <row.yaml>` — merge that block into
//! the live row. Each lane is the only sanctioned reader of its engine-side
//! artifact — the serve path never opens one. `simpleharn import ninfer
//! <legacy-script>` is a refusal-only migration door: the legacy launch path is
//! removed, so the door opens no script, touches no target row, emits no yaml,
//! and returns the engine migration sentence naming the `ninfer_autostart` key
//! and the template-mode keys.
//!
//! The output is honest about what a profile cannot carry: the scheduling keys
//! (`category`, `vram_gb`, `cost`, `load_timeout`,
//! `launch_only_with_at_least_vram_free`) live only in the row, so the emit says
//! to merge them from the row being replaced and `--apply` preserves them in
//! place. The strata template header deliberately keeps its historical `context`
//! copy-forward line byte-identical even though `context` is llama-only and inert
//! on strata rows; no other lane emits it. The xolotl header carries the row-only
//! `xolotl_python` and `xolotl_launcher` copy-forward lines and the
//! `xolotl_profile_extra` passthrough copy-forward line instead. The llama lane
//! reads one flat `start.ps1`-shaped YAML launcher config through the scan
//! reader, maps the identity typed keys, drops `host`/`port` by name, filters
//! `extra_args` through the existing llama policy door, and carries the row-only
//! `cpu_offload` and `llama_server_exe` copy-forward lines in its header. The
//! Maya lane reads the operator's L1 JSON config through the Maya adapter doors,
//! emits the row envelope (`engine`, `serve_model`, `maya_config`, the
//! `load_timeout` floor, and `maya_vision` when the config carries `vision`),
//! reports the named vision conflict, never rewrites the config file, and
//! preserves the row-only `maya_python`/`maya_cwd` lines and a valid existing
//! `load_timeout` under `--apply`. The
//! Basalt lane reads a v2 JSON config through the engine's version and comment
//! rules, flattens `models[0]`, maps the typed model, slot, vision, and sampling
//! legs, maps verified engine argv doors into `basalt_engine_args`, drops
//! harness-owned server/model keys by name, and refuses forbidden policy flags
//! with the owner sentence. Harness-forced fields found in a profile (`host`,
//! `port`, key, the `log`
//! home) are reported as dropped, never obeyed; keys the renderer has no knob
//! for are listed as not mapped — nothing is ever silently discarded. The
//! xolotl lane's vision block maps the shim's fork key set, emits an explicit
//! `gpu=false` when the key is absent, and refuses a duplicate `--vision` token
//! in `args` beside the block instead of stripping it.
//!
//! The mapper has exactly one source of row names: the lane mapping table.
//! `import_profile` reads the JSON profile into a structured field list through
//! the shared reader and mapper skeleton; `llama_import` reads the flat YAML
//! config through the scan reader into the same list. `render_yaml` turns that
//! list into the stdout document (with its guidance comments) and
//! `apply_import` turns it into the row merge (without them). Neither command
//! boots a listener, reads the live config, or touches the legacy v3.3 config.

use crate::model::scan::parse_flat_yaml;
use crate::model::writeback;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// One profile key mapped to its typed row key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KnobMap {
    /// The key the engine-side profile carries.
    profile_key: &'static str,
    /// The row key the mapper emits for that profile key.
    row_key: &'static str,
}

/// How one nested `vision` key is shaped in the profile and rendered as a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisionFieldKind {
    /// Required path string; absent or non-string refuses by name.
    RequiredString,
    /// Optional string; a non-string value is reported wrong type.
    String,
    /// Optional unsigned integer; a non-integer value is reported wrong type.
    Unsigned,
    /// Optional boolean; a non-boolean value is reported wrong type.
    Bool,
    /// The GPU switch: non-boolean refuses, absent emits explicit false.
    Gpu,
}

/// One nested `vision` key with its shape and emission position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VisionField {
    /// The nested profile key and emitted `k=v` token name.
    key: &'static str,
    /// The shape the token renderer expects for this key.
    kind: VisionFieldKind,
}

/// The per-lane cells the shared import skeleton reads: the target engine, the
/// profile-to-row mapping table, the harness-owned and launcher-only lists, the
/// row-only keys, the model-name requirement, the vision switch rule, and the
/// nested vision key set.
struct ImportLane {
    /// The row `engine:` id this lane imports for.
    engine: &'static str,
    /// The typed mappings this lane emits; the single source of row names.
    mapped: &'static [KnobMap],
    /// Profile keys the harness forces, dropped and named, never obeyed.
    harness_owned: &'static [&'static str],
    /// Profile keys launcher/setup-only reads use: reported, never emitted.
    launcher_only: &'static [&'static str],
    /// Row keys `--apply` protects from stale-lane deletion; an emitted field
    /// with one of these keys would still be rewritten normally.
    preserve_keys: &'static [&'static str],
    /// Row keys `--apply` owns and deletes when the import no longer emits
    /// them; the prefix-less llama lane names its typed key set here.
    replace_keys: &'static [&'static str],
    /// Row-key prefix `--apply` deletes when the import no longer emits it;
    /// `None` for a lane that names its typed keys in `replace_keys`.
    stale_prefix: Option<&'static str>,
    /// Whether a missing or non-string `model_name` refuses instead of reporting
    /// wrong type or leaving the row's own `serve_model` in place.
    require_model_name: bool,
    /// Whether a `--vision` token beside a renderable vision block refuses
    /// instead of being stripped from the imported args line.
    refuse_vision_conflict: bool,
    /// The closed nested `vision` key set, in emitted token order.
    vision: &'static [VisionField],
    /// Floor for an emitted `load_timeout`: `--apply` keeps an existing valid
    /// row value at or above the floor byte-verbatim, and an absent,
    /// below-floor, or invalid value takes the emitted floor. `None` leaves
    /// other lanes' scheduling key untouched.
    load_timeout_floor: Option<u64>,
}

impl ImportLane {
    /// Whether `key` is a mapped profile key of this lane.
    fn is_mapped(&self, key: &str) -> bool {
        self.mapped.iter().any(|entry| entry.profile_key == key)
    }

    /// The row key this lane emits for `profile_key`.
    ///
    /// # Panics
    ///
    /// If the lane mapping table has no entry for a key its mapper reads.
    fn mapped_row(&self, profile_key: &str) -> &'static str {
        self.mapped
            .iter()
            .find(|entry| entry.profile_key == profile_key)
            .expect("the lane mapping table has an entry for every mapped profile key")
            .row_key
    }
}

/// The strata vision key set: the required path trio, the GPU switch, and the
/// three optional unsigned counts the server contract carries.
const STRATA_VISION: &[VisionField] = &[
    VisionField {
        key: "exe",
        kind: VisionFieldKind::RequiredString,
    },
    VisionField {
        key: "mmproj",
        kind: VisionFieldKind::RequiredString,
    },
    VisionField {
        key: "model",
        kind: VisionFieldKind::RequiredString,
    },
    VisionField {
        key: "gpu",
        kind: VisionFieldKind::Gpu,
    },
    VisionField {
        key: "max_tokens",
        kind: VisionFieldKind::Unsigned,
    },
    VisionField {
        key: "min_tokens",
        kind: VisionFieldKind::Unsigned,
    },
    VisionField {
        key: "threads",
        kind: VisionFieldKind::Unsigned,
    },
];

/// The xolotl vision key set: the shim fork's full contract — the required path
/// trio, the optional path and encoder-setting strings, the boolean switches,
/// the unsigned counts, and the off-by-default GPU switch last.
const XOLOTL_VISION: &[VisionField] = &[
    VisionField {
        key: "exe",
        kind: VisionFieldKind::RequiredString,
    },
    VisionField {
        key: "python",
        kind: VisionFieldKind::String,
    },
    VisionField {
        key: "mmproj",
        kind: VisionFieldKind::RequiredString,
    },
    VisionField {
        key: "model",
        kind: VisionFieldKind::RequiredString,
    },
    VisionField {
        key: "reference_dir",
        kind: VisionFieldKind::String,
    },
    VisionField {
        key: "weights",
        kind: VisionFieldKind::String,
    },
    VisionField {
        key: "dtype",
        kind: VisionFieldKind::String,
    },
    VisionField {
        key: "device",
        kind: VisionFieldKind::String,
    },
    VisionField {
        key: "offload",
        kind: VisionFieldKind::Bool,
    },
    VisionField {
        key: "tf32",
        kind: VisionFieldKind::Bool,
    },
    VisionField {
        key: "warmup_tokens",
        kind: VisionFieldKind::Unsigned,
    },
    VisionField {
        key: "threads",
        kind: VisionFieldKind::Unsigned,
    },
    VisionField {
        key: "max_tokens",
        kind: VisionFieldKind::Unsigned,
    },
    VisionField {
        key: "min_tokens",
        kind: VisionFieldKind::Unsigned,
    },
    VisionField {
        key: "gpu",
        kind: VisionFieldKind::Gpu,
    },
];

/// The strata lane: the profile keys the harness forces or mints itself are
/// dropped into a comment naming the replacement mechanism, and the mapping
/// names every typed knob the lane can emit.
const STRATA_LANE: ImportLane = ImportLane {
    engine: "strata",
    mapped: &[
        KnobMap {
            profile_key: "exe",
            row_key: "strata_exe",
        },
        KnobMap {
            profile_key: "args",
            row_key: "strata_args",
        },
        KnobMap {
            profile_key: "cwd",
            row_key: "strata_cwd",
        },
        KnobMap {
            profile_key: "tokenizer",
            row_key: "strata_tokenizer",
        },
        KnobMap {
            profile_key: "lib_dirs",
            row_key: "strata_lib_dirs",
        },
        KnobMap {
            profile_key: "env",
            row_key: "strata_env",
        },
        KnobMap {
            profile_key: "gpu",
            row_key: "strata_gpu",
        },
        KnobMap {
            profile_key: "parallel",
            row_key: "strata_parallel",
        },
        KnobMap {
            profile_key: "vision",
            row_key: "strata_vision",
        },
        KnobMap {
            profile_key: "sampling",
            row_key: "strata_sampling",
        },
        KnobMap {
            profile_key: "uncensored",
            row_key: "strata_uncensored",
        },
        KnobMap {
            profile_key: "aliases",
            row_key: "strata_aliases",
        },
        KnobMap {
            profile_key: "reasoning_budget_tokens",
            row_key: "strata_reasoning_budget",
        },
        KnobMap {
            profile_key: "model_name",
            row_key: "serve_model",
        },
    ],
    harness_owned: &["host", "port", "key", "api_key", "log"],
    launcher_only: &["gpus_asked"],
    preserve_keys: &["strata_python"],
    replace_keys: &[],
    stale_prefix: Some("strata_"),
    require_model_name: false,
    refuse_vision_conflict: false,
    vision: STRATA_VISION,
    load_timeout_floor: None,
};

/// The xolotl lane: the strata dialect minus `uncensored`, plus the shim fork's
/// vision key set and the adapter's `--vision` conflict rule. The interpreter
/// and shim launcher are row-only keys and `xolotl_profile_extra` is the row
/// passthrough; all are preserved byte-verbatim by `--apply` (the profile's fork
/// extras are reported not mapped, never auto-merged).
const XOLOTL_LANE: ImportLane = ImportLane {
    engine: "xolotl",
    mapped: &[
        KnobMap {
            profile_key: "exe",
            row_key: "xolotl_exe",
        },
        KnobMap {
            profile_key: "args",
            row_key: "xolotl_args",
        },
        KnobMap {
            profile_key: "cwd",
            row_key: "xolotl_cwd",
        },
        KnobMap {
            profile_key: "tokenizer",
            row_key: "xolotl_tokenizer",
        },
        KnobMap {
            profile_key: "lib_dirs",
            row_key: "xolotl_lib_dirs",
        },
        KnobMap {
            profile_key: "env",
            row_key: "xolotl_env",
        },
        KnobMap {
            profile_key: "gpu",
            row_key: "xolotl_gpu",
        },
        KnobMap {
            profile_key: "parallel",
            row_key: "xolotl_parallel",
        },
        KnobMap {
            profile_key: "vision",
            row_key: "xolotl_vision",
        },
        KnobMap {
            profile_key: "sampling",
            row_key: "xolotl_sampling",
        },
        KnobMap {
            profile_key: "aliases",
            row_key: "xolotl_aliases",
        },
        KnobMap {
            profile_key: "reasoning_budget_tokens",
            row_key: "xolotl_reasoning_budget",
        },
        KnobMap {
            profile_key: "model_name",
            row_key: "serve_model",
        },
    ],
    harness_owned: &["host", "port", "key", "api_key", "log"],
    launcher_only: &[],
    preserve_keys: &["xolotl_python", "xolotl_launcher", "xolotl_profile_extra"],
    replace_keys: &[],
    stale_prefix: Some("xolotl_"),
    require_model_name: true,
    refuse_vision_conflict: true,
    vision: XOLOTL_VISION,
    load_timeout_floor: None,
};

/// The llama typed row keys `--apply` owns and deletes when the import no
/// longer emits them: every policy knob the flat config maps, without the two
/// row-only keys (`cpu_offload`, `llama_server_exe`) and without the row
/// identity keys (`name`, `model`) or `engine`.
const LLAMA_TYPED_KEYS: &[&str] = &[
    "mmproj",
    "context",
    "ngl",
    "batch",
    "ubatch",
    "flash_attn",
    "cache_type_k",
    "cache_type_v",
    "parallel",
    "fit",
    "fit_target",
    "fit_ctx",
    "jinja",
    "extra_args",
];

/// The llama row-only keys the import never emits and `--apply` preserves
/// byte-verbatim: the operator copies both lines from the row being replaced.
const LLAMA_PRESERVE_KEYS: &[&str] = &["cpu_offload", "llama_server_exe"];

/// The llama lane: the flat config key set maps identity keys to the
/// same-named row keys, drops the forced bind pair, and filters `extra_args`
/// through the existing llama policy record. Its typed keys carry no prefix,
/// so `--apply` names its replaceable key set explicitly.
const LLAMA_LANE: ImportLane = ImportLane {
    engine: "llama",
    mapped: &[
        KnobMap {
            profile_key: "name",
            row_key: "name",
        },
        KnobMap {
            profile_key: "model",
            row_key: "model",
        },
        KnobMap {
            profile_key: "mmproj",
            row_key: "mmproj",
        },
        KnobMap {
            profile_key: "context",
            row_key: "context",
        },
        KnobMap {
            profile_key: "ngl",
            row_key: "ngl",
        },
        KnobMap {
            profile_key: "batch",
            row_key: "batch",
        },
        KnobMap {
            profile_key: "ubatch",
            row_key: "ubatch",
        },
        KnobMap {
            profile_key: "flash_attn",
            row_key: "flash_attn",
        },
        KnobMap {
            profile_key: "cache_type_k",
            row_key: "cache_type_k",
        },
        KnobMap {
            profile_key: "cache_type_v",
            row_key: "cache_type_v",
        },
        KnobMap {
            profile_key: "jinja",
            row_key: "jinja",
        },
        KnobMap {
            profile_key: "parallel",
            row_key: "parallel",
        },
        KnobMap {
            profile_key: "fit",
            row_key: "fit",
        },
        KnobMap {
            profile_key: "fit_target",
            row_key: "fit_target",
        },
        KnobMap {
            profile_key: "fit_ctx",
            row_key: "fit_ctx",
        },
        KnobMap {
            profile_key: "extra_args",
            row_key: "extra_args",
        },
    ],
    harness_owned: &["host", "port"],
    launcher_only: &[],
    preserve_keys: LLAMA_PRESERVE_KEYS,
    replace_keys: LLAMA_TYPED_KEYS,
    stale_prefix: None,
    require_model_name: false,
    refuse_vision_conflict: false,
    vision: &[],
    load_timeout_floor: None,
};

/// The Basalt sampling and budget keys the `basalt_sampling` knob models, in
/// the server's dash spelling (`SAMPLING_SERVER_OPTIONS` in
/// `src/engine/basalt.rs`).
const BASALT_SAMPLING_KEYS: &[&str] = &[
    "temperature",
    "top-p",
    "top-k",
    "min-p",
    "presence-penalty",
    "frequency-penalty",
    "repetition-penalty",
    "penalty-last-n",
    "seed",
    "reasoning-budget-tokens",
    "thinking-loop-tokens",
    "answer-room",
];

/// Sampling server options Basalt accepts in a config entry but the harness
/// `basalt_sampling` door refuses as foreign keys. They are refused by name,
/// never silently emitted.
const BASALT_FOREIGN_SAMPLING_KEYS: &[&str] = &[
    "tfs",
    "typical",
    "top-a",
    "xtc-threshold",
    "xtc-probability",
    "dynatemp-min",
    "dynatemp-max",
    "dynatemp-exponent",
    "smoothing-factor",
    "smoothing-curve",
    "thinking-temperature",
    "reasoning-effort",
    "reasoning-wrap-up",
    "thinking-max-codeblocks",
];

/// Basalt engine argv flag forms, read from the pinned Basalt `data/flags.toml`
/// `[engine]` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BasaltArgForm {
    Switch,
    Optional,
    Value,
    List,
    Two,
}

/// The value shape an engine flag accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BasaltArgKind {
    String,
    Int32,
    Int64,
    CountI32,
    CountMib,
    F64,
    Custom,
    Choice(&'static [&'static str]),
}

/// One verified Basalt engine argv door.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BasaltArgDoor {
    name: &'static str,
    form: BasaltArgForm,
    kind: BasaltArgKind,
}

/// Every `[engine]` flag in the pinned Basalt `data/flags.toml`, with the form
/// and value type the engine parser declares. No short options are carried.
const BASALT_ARG_DOORS: &[BasaltArgDoor] = &[
    BasaltArgDoor {
        name: "help",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "model",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "expert-profile",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "tokens",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "tokens-file",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "ple-io",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "ple-row-cache",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "ple-inflight",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "ple-delay-us",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::F64,
    },
    BasaltArgDoor {
        name: "kv",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "kv-resident",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "serve",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "exp",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "gpu",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "gpu-mode",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "gpu-share",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "gpu-plan",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "plan-reclaim-mib",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "mtp-window",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "stop-eos",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "eos-ids",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "prompt-cache-root",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "stall-seconds",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "max-new",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "max-context",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "rope-scaling",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "rope-scale",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::F64,
    },
    BasaltArgDoor {
        name: "rope-freq-base",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::F64,
    },
    BasaltArgDoor {
        name: "rope-freq-scale",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::F64,
    },
    BasaltArgDoor {
        name: "yarn-orig-ctx",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::F64,
    },
    BasaltArgDoor {
        name: "yarn-ext-factor",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::F64,
    },
    BasaltArgDoor {
        name: "yarn-attn-factor",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::F64,
    },
    BasaltArgDoor {
        name: "yarn-beta-fast",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::F64,
    },
    BasaltArgDoor {
        name: "yarn-beta-slow",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::F64,
    },
    BasaltArgDoor {
        name: "greedy",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "seed",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "top-k",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "top-p",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "temperature",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "dump-residual",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "dump-routing",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "no-capture",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "vision",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "vision-external",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "no-prompt-skip",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "prompt-cache",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "checkpoint-pool-mib",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::CountMib,
    },
    BasaltArgDoor {
        name: "conversation-cache-mib",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::CountMib,
    },
    BasaltArgDoor {
        name: "conversation-cache-prefault-mib",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::CountMib,
    },
    BasaltArgDoor {
        name: "conversation-cache-slots",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::CountI32,
    },
    BasaltArgDoor {
        name: "conversation-cache-min-free-mib",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::CountMib,
    },
    BasaltArgDoor {
        name: "ram-reserve-mib",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::CountMib,
    },
    BasaltArgDoor {
        name: "conversation-cache-min-tokens",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::CountI32,
    },
    BasaltArgDoor {
        name: "conversation-idle-seconds",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "conversation-cache-disk-min-tokens",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::CountI32,
    },
    BasaltArgDoor {
        name: "conversation-cache-disk-mib",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::CountMib,
    },
    BasaltArgDoor {
        name: "conversation-cache-disk-queue-mib",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::CountMib,
    },
    BasaltArgDoor {
        name: "conversation-cache-eviction",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Choice(&["lru", "value"]),
    },
    BasaltArgDoor {
        name: "conversation-cache-dir",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "vram-elastic",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "vram-segment-mib",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "max-running",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "prompt-cache-every",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "turn-token",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "tail-role-token",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "short-read",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "suffix-draft",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "spec",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "drafter",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Choice(&["mtp", "dflash2", "dmtp"]),
    },
    BasaltArgDoor {
        name: "dmtp-weights",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Choice(&["bf16", "nvfp4"]),
    },
    BasaltArgDoor {
        name: "draft-vocab",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "draft-experts",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "relaxed-drafting",
        form: BasaltArgForm::Optional,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "route-tail-skip",
        form: BasaltArgForm::Optional,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "route-prior",
        form: BasaltArgForm::Optional,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "grammar",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Choice(&["on", "off"]),
    },
    BasaltArgDoor {
        name: "script-filter",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Choice(&["auto", "ban-cjk", "ban-latin", "off"]),
    },
    BasaltArgDoor {
        name: "more-samplers",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Choice(&["on", "off"]),
    },
    BasaltArgDoor {
        name: "kv-pool",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "mtp-max-t",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "control-vector-scaled",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "control-vector",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "control-vector-layer-range",
        form: BasaltArgForm::Two,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "cvec-mode",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Choice(&["project", "add"]),
    },
    BasaltArgDoor {
        name: "cvec-dir",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "prefill",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "no-pool",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "dump-mixed",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "dump-final-r",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "stage-timing",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "graph-only",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "gpu-only-full",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "stats",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "profile",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "wait-stats",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "gap-warnings",
        form: BasaltArgForm::Optional,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "trace-ring",
        form: BasaltArgForm::Optional,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "trace-dir",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "trace-gap-ms",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "decode-timing",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "draft-log",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "reproducible",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "force-zero-doorbell",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "ppl-base",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "ppl-out",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "gpu-stages",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "expert-profile-save",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "expert-profile-save-every",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::F64,
    },
    BasaltArgDoor {
        name: "expert-cache",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "vram-reserve-mib",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "peer-exclusive",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "no-prompt-split",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "peer-reserve-mib",
        form: BasaltArgForm::List,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "adapt-every",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "adapt-decay",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::F64,
    },
    BasaltArgDoor {
        name: "prefill-cpu-share",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::F64,
    },
    BasaltArgDoor {
        name: "adapt-swaps",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "peer-adapt-swaps",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "pool-workers",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "pool-affinity",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Choice(&["auto", "p-cores", "all"]),
    },
    BasaltArgDoor {
        name: "mmap-experts",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "shared-expert-arena",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "resident-cpu-experts",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "resident-experts",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "resident-budget-gib",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "diag-batch-check",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "diag-drafter-gpu",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "diag-dump",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "diag-fixed-experts",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "diag-gpu-check",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "diag-gpu-cut",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "diag-gpu-ref",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "diag-gpu-same",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "diag-gpu-trace",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "diag-logits",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "diag-main-card-bits",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "diag-rows",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "diag-serial-prompt",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "diag-teacher",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "diag-tier-frozen",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "diag-sleep-refuse",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "diag-tier-ram",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "diag-tier-vram",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "diag-tree-verify",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "image",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "image-at",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "image-pad-id",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "prefill-until",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int64,
    },
    BasaltArgDoor {
        name: "spec-corrupt",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::Int32,
    },
    BasaltArgDoor {
        name: "spec-oracle",
        form: BasaltArgForm::Value,
        kind: BasaltArgKind::String,
    },
    BasaltArgDoor {
        name: "version",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
    BasaltArgDoor {
        name: "list-flags",
        form: BasaltArgForm::Switch,
        kind: BasaltArgKind::Custom,
    },
];

/// Basalt server options (`flags.toml` `[server]`) whose names are also
/// engine doors. `serve/config.py` classifies them before `engine_words`, so
/// they must never be mapped as engine argv doors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BasaltServerOptionScope {
    /// `model`, `alias`: accepted in a model entry; refused in `engine{}`.
    ModelEntry,
    /// `scope = "entry"`: server options accepted in `engine{}` and model entries.
    Entry,
    /// Scope `server` (default) or `command-line`: refused in `engine{}` and model entries.
    ServerOnly,
}

/// `flags.toml` `[server]` entries with `scope = "model-entry"`.
const BASALT_SERVER_MODEL_ENTRY_OPTIONS: &[&str] = &["model", "alias"];

/// `flags.toml` `[server]` entries with `scope = "entry"`.
const BASALT_SERVER_ENTRY_OPTIONS: &[&str] = &[
    "answer-room",
    "fit-max-tokens",
    "frequency-penalty",
    "gpu",
    "gpu-mode",
    "gpu-share",
    "grammar",
    "idle-sleep",
    "idle-unload",
    "kv-pool",
    "max-running",
    "media-cache",
    "min-free-vram-mib",
    "min-p",
    "penalty-last-n",
    "presence-penalty",
    "reasoning-budget-tokens",
    "reasoning-effort",
    "reasoning-wrap-up",
    "repetition-penalty",
    "seed",
    "temperature",
    "thinking-loop-tokens",
    "thinking-max-codeblocks",
    "top-k",
    "top-p",
    "video-max-tokens",
    "vision",
    "vision-exe",
];

/// `flags.toml` `[server]` entries that are server-only (scope `server`/default)
/// or command-line only.
const BASALT_SERVER_ONLY_OPTIONS: &[&str] = &[
    "allowed-host",
    "api-key",
    "api-key-file",
    "config",
    "cors-origin",
    "cost-cache-hit",
    "cost-cache-write",
    "cost-in",
    "cost-out",
    "debug",
    "dynatemp-exponent",
    "dynatemp-max",
    "dynatemp-min",
    "engine-bin",
    "force-call-on-reopen",
    "gbnf-grammar",
    "health-loading",
    "host",
    "image-dir",
    "image-remote-only",
    "image-url-host",
    "lazy",
    "max-loaded-models",
    "max-payload-mib",
    "max-queue",
    "mock-engine",
    "model-cache-mib",
    "more-samplers",
    "open",
    "pool-spread",
    "port",
    "queue-timeout",
    "request-lines",
    "script",
    "session-headers",
    "smoothing-curve",
    "smoothing-factor",
    "thinking-temperature",
    "tokenizer",
    "top-a",
    "totals-file",
    "totals-reset",
    "tfs",
    "typical",
    "web-host",
    "web-port",
    "xtc-probability",
    "xtc-threshold",
];

/// Where `serve/config.py` classifies one normalized config key from its
/// `[server]` table: model-entry option, entry-scoped server option, or
/// server-only option. `None` means the key is an engine flag.
fn basalt_server_option(name: &str) -> Option<BasaltServerOptionScope> {
    if BASALT_SERVER_MODEL_ENTRY_OPTIONS.contains(&name) {
        Some(BasaltServerOptionScope::ModelEntry)
    } else if BASALT_SERVER_ENTRY_OPTIONS.contains(&name) {
        Some(BasaltServerOptionScope::Entry)
    } else if BASALT_SERVER_ONLY_OPTIONS.contains(&name) {
        Some(BasaltServerOptionScope::ServerOnly)
    } else {
        None
    }
}

/// The Basalt row-only keys the import never emits and `--apply` preserves
/// byte-verbatim; `model` and `serve_model` are also preserved when the config
/// omits them and are excluded from stale `basalt_*` deletion.
const BASALT_PRESERVE_KEYS: &[&str] = &[
    "basalt_python",
    "basalt_cwd",
    "basalt_exe",
    "model",
    "serve_model",
];

/// The Basalt lane: the v2 config's `models[0]` typed legs map to `model`, `serve_model`,
/// `basalt_parallel`, `basalt_vision`, `basalt_sampling`, and verified engine
/// flags map to `basalt_engine_args`. Harness-owned server/model keys drop by name;
/// stale `basalt_*` keys delete outside the preserve-list.
const BASALT_LANE: ImportLane = ImportLane {
    engine: "basalt",
    mapped: &[
        KnobMap {
            profile_key: "engine",
            row_key: "basalt_engine_args",
        },
        KnobMap {
            profile_key: "model",
            row_key: "model",
        },
        KnobMap {
            profile_key: "alias",
            row_key: "serve_model",
        },
        KnobMap {
            profile_key: "parallel",
            row_key: "basalt_parallel",
        },
        KnobMap {
            profile_key: "max-running",
            row_key: "basalt_parallel",
        },
        KnobMap {
            profile_key: "vision",
            row_key: "basalt_vision",
        },
        KnobMap {
            profile_key: "max-context",
            row_key: "basalt_engine_args",
        },
        KnobMap {
            profile_key: "kv",
            row_key: "basalt_engine_args",
        },
        KnobMap {
            profile_key: "temperature",
            row_key: "basalt_sampling",
        },
        KnobMap {
            profile_key: "top-p",
            row_key: "basalt_sampling",
        },
        KnobMap {
            profile_key: "top-k",
            row_key: "basalt_sampling",
        },
        KnobMap {
            profile_key: "min-p",
            row_key: "basalt_sampling",
        },
        KnobMap {
            profile_key: "presence-penalty",
            row_key: "basalt_sampling",
        },
        KnobMap {
            profile_key: "frequency-penalty",
            row_key: "basalt_sampling",
        },
        KnobMap {
            profile_key: "repetition-penalty",
            row_key: "basalt_sampling",
        },
        KnobMap {
            profile_key: "penalty-last-n",
            row_key: "basalt_sampling",
        },
        KnobMap {
            profile_key: "seed",
            row_key: "basalt_sampling",
        },
        KnobMap {
            profile_key: "reasoning-budget-tokens",
            row_key: "basalt_sampling",
        },
        KnobMap {
            profile_key: "thinking-loop-tokens",
            row_key: "basalt_sampling",
        },
        KnobMap {
            profile_key: "answer-room",
            row_key: "basalt_sampling",
        },
    ],
    harness_owned: &["host", "port", "gpu", "idle-unload", "fit-max-tokens"],
    launcher_only: &[],
    preserve_keys: BASALT_PRESERVE_KEYS,
    replace_keys: &[],
    stale_prefix: Some("basalt_"),
    require_model_name: false,
    refuse_vision_conflict: false,
    vision: &[],
    load_timeout_floor: None,
};

/// The Maya row-only keys the import never emits and `--apply` preserves
/// byte-verbatim: the operator copies both lines from the row being replaced.
/// The config's `exe` is the native engine binary, not `maya_python`.
const MAYA_PRESERVE_KEYS: &[&str] = &["maya_python", "maya_cwd"];

/// The Maya row keys `--apply` owns and deletes when the import no longer emits
/// them: `maya_config` is always emitted, and `maya_vision` is deleted when the
/// config omits its `vision` object. Unknown `maya_*` keys stay unrelated.
const MAYA_REPLACE_KEYS: &[&str] = &["maya_config", "maya_vision"];

/// The Maya lane: the L1 JSON config is externally referenced and never
/// rewritten, so the import emits only the row envelope. The config-side doors
/// come from the Maya adapter; `maya_python` and `maya_cwd` stay row-only, and
/// the emitted `load_timeout` floor never lowers an existing valid row value.
const MAYA_LANE: ImportLane = ImportLane {
    engine: "maya",
    mapped: &[],
    harness_owned: &[],
    launcher_only: &[],
    preserve_keys: MAYA_PRESERVE_KEYS,
    replace_keys: MAYA_REPLACE_KEYS,
    stale_prefix: None,
    require_model_name: true,
    refuse_vision_conflict: false,
    vision: &[],
    load_timeout_floor: Some(crate::engine::maya::MAYA_MIN_LOAD_TIMEOUT_S),
};

const DROPPED_NOTE_DEFAULT: &str = "bind, port, key and log home are harness-forced";
const DROPPED_NOTE_BASALT: &str =
    "bind, port, GPU, residency, memory budget, and harness-owned server flags are harness-forced";

/// One profile read into the shared skeleton's structured field list: the row
/// fields the profile can carry, in render order, plus the honesty notes. The
/// emit path prints all of it; the apply path merges only
/// [`fields`](Self::fields) — the comments are stdout guidance, never row bytes.
struct ImportReport {
    /// The `key: value` pairs the profile declares, in the order they render.
    fields: Vec<(String, String)>,
    /// Harness-owned profile keys found and dropped (named, never obeyed).
    dropped: Vec<String>,
    /// Keys the renderer has no knob for, each one reported on stdout.
    unmapped: Vec<String>,
    /// True when the profile carries no `model_name` at all: stdout says the
    /// row must supply `serve_model`; apply then simply leaves the row's own.
    serve_model_absent: bool,
    /// The profile setting that supplies `serve_model` when present: `model_name`
    /// for strata/xolotl, `alias` for Basalt.
    serve_model_source: &'static str,
    /// The dropped-line reason sentence for this lane.
    dropped_note: &'static str,
    /// A named conflict warning that stdout prints beside the fields; `--apply`
    /// merges the emitted keys and leaves the warning as guidance only.
    conflict: Option<String>,
}

/// Reads one JSON profile through the shared reader: a BOM is ignored, the same
/// shape the engine itself tolerates, and only a top-level object is accepted.
///
/// # Arguments
///
/// * `profile_path` - the manual profile JSON to read.
///
/// # Errors
///
/// The refusal sentence naming an unreadable file or JSON that is not a
/// top-level object.
fn read_profile_json(
    profile_path: &Path,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let text = std::fs::read_to_string(profile_path)
        .map_err(|e| format!("cannot read {}: {e}", profile_path.display()))?;
    let json = text.strip_prefix('\u{feff}').unwrap_or(&text);
    serde_json::from_str(json).map_err(|e| {
        format!(
            "{} is not a JSON object profile: {e}",
            profile_path.display()
        )
    })
}

/// The lane's harness-owned profile keys that are present in `root`, named in
/// lane-table order and never obeyed.
fn harness_owned_present(
    lane: &ImportLane,
    root: &serde_json::Map<String, serde_json::Value>,
) -> Vec<&'static str> {
    lane.harness_owned
        .iter()
        .copied()
        .filter(|key| root.contains_key(*key))
        .collect()
}

/// Appends every root key the lane does not map, drop, or report launcher-only,
/// in sorted map order, to the honesty list.
fn add_unmapped_root_keys(
    lane: &ImportLane,
    root: &serde_json::Map<String, serde_json::Value>,
    owned: &[&'static str],
    unmapped: &mut Vec<String>,
) {
    unmapped.extend(
        root.keys()
            .filter(|key| {
                !lane.is_mapped(key.as_str())
                    && !owned.contains(&key.as_str())
                    && !lane.launcher_only.contains(&key.as_str())
            })
            .cloned(),
    );
}

/// The unmapped note for a present launcher-only profile key: the historical
/// strata wording for `gpus_asked`, and generic wording for every other lane.
fn launcher_only_note(key: &str) -> String {
    if key == "gpus_asked" {
        "gpus_asked (launcher-only; serve.server does not read it)".to_string()
    } else {
        format!("{key} (launcher-only; the serve path does not read it)")
    }
}

/// The first `args` token whose option name is a prefix of `--vision` — the
/// same spelling the adapter refuses beside a vision block, including the
/// `--vision=off` eq form. `None` when no such token is present.
fn vision_arg_conflict_token(args: &[&str]) -> Option<String> {
    args.iter()
        .flat_map(|entry| entry.split_whitespace())
        .find(|token| {
            let name = token.split_once('=').map_or(*token, |(name, _)| name);
            "--vision".starts_with(name)
        })
        .map(str::to_string)
}

/// Reads one profile into the [`ImportReport`] field list through `lane` — the
/// one writer of the profile→row mapping, shared by both command paths.
///
/// # Arguments
///
/// * `lane` - the lane whose mapping, drops, and vision key set govern the read.
/// * `profile_path` - the manual profile JSON to read.
///
/// # Errors
///
/// The refusal sentence naming what made the file unusable as an import
/// source: unreadable file, JSON that is not a top-level object, or a required
/// key in an unusable shape.
fn import_profile(lane: &ImportLane, profile_path: &Path) -> Result<ImportReport, String> {
    let root = read_profile_json(profile_path)?;
    let mapped = |key: &str| lane.mapped_row(key).to_string();
    let str = |key: &str| -> Option<&str> { root.get(key).and_then(serde_json::Value::as_str) };
    // The honesty channel: a MAPPED key the renderer's shape
    // cannot carry is reported like an unmapped one — never dropped without a
    // line — and nested unmapped keys are audited one level down ([1]), since
    // a live profile turned out to carry `vision.threads` through the gap.
    let mut wrong_type: Vec<&str> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let mut fields: Vec<(String, String)> = Vec::new();
    let mut serve_model_absent = false;
    fields.push(("engine".to_string(), lane.engine.to_string()));
    match str("model_name") {
        Some(name) if name.trim().is_empty() => {
            return Err(format!(
                "{} declares an empty `model_name`: fix the profile before importing",
                profile_path.display()
            ));
        }
        Some(name) => fields.push((mapped("model_name"), name.to_string())),
        None => {
            if root.contains_key("model_name") {
                if lane.require_model_name {
                    return Err(format!(
                        "{} declares a `model_name` that is not a string: nothing to render",
                        profile_path.display()
                    ));
                }
                wrong_type.push("model_name");
            } else if lane.require_model_name {
                return Err(format!(
                    "{} declares no `model_name`: nothing to render",
                    profile_path.display()
                ));
            } else {
                serve_model_absent = true;
            }
        }
    }
    // `exe` is the one required key, so each unusable shape is refused under
    // its own true name: "declares no exe" must not accuse a
    // value that is present but misshapen, and an empty exe must not import to
    // an empty knob line that only refuses at load.
    match str("exe") {
        Some(exe) if !exe.trim().is_empty() => {
            fields.push((mapped("exe"), exe.to_string()));
        }
        Some(_) => {
            return Err(format!(
                "{} declares an empty `exe`: nothing to render",
                profile_path.display()
            ));
        }
        None if root.contains_key("exe") => {
            return Err(format!(
                "{} declares an `exe` that is not a string: nothing to render",
                profile_path.display()
            ));
        }
        None => {
            return Err(format!(
                "{} declares no `exe`: nothing to render",
                profile_path.display()
            ));
        }
    }
    // The block ONCE rule needs the block itself, not the key: a `vision`
    // that is not an object can never render, so its args switch must survive
    // in the imported line rather than be silently turned off.
    let vision_block = root.get("vision").and_then(serde_json::Value::as_object);
    if root.contains_key("vision") && vision_block.is_none() {
        wrong_type.push("vision");
    }
    if let Some(value) = root.get("args") {
        match value.as_array() {
            None => wrong_type.push("args"),
            Some(args) => {
                let spelled: Vec<&str> =
                    args.iter().filter_map(serde_json::Value::as_str).collect();
                if spelled.len() != args.len() {
                    return Err(format!(
                        "{} `args` holds a token that is not a string: fix the profile \
                         before importing",
                        profile_path.display()
                    ));
                }
                if spelled.iter().any(|token| token.trim().is_empty()) {
                    return Err(format!(
                        "{} carries an empty `args` token: fix the profile before importing",
                        profile_path.display()
                    ));
                }
                let has_vision = vision_block.is_some();
                if has_vision && lane.refuse_vision_conflict {
                    if let Some(banned) = vision_arg_conflict_token(&spelled) {
                        return Err(format!(
                            "{} `args` carries `{banned}` beside the `vision` block: \
                             `xolotl_vision` already appends `--vision`; drop the token from `args`",
                            profile_path.display()
                        ));
                    }
                }
                // The canonical row spells vision ONCE, in the block: the
                // renderer re-appends the switch, so a block that WILL render
                // owns the token; a block that cannot leaves it in the data.
                let tokens: Vec<&str> = if has_vision && !lane.refuse_vision_conflict {
                    spelled
                        .iter()
                        .copied()
                        .filter(|token| *token != "--vision")
                        .collect()
                } else {
                    spelled
                };
                fields.push((mapped("args"), tokens.join(", ")));
            }
        }
    }
    if let Some(value) = root.get("cwd") {
        match value.as_str() {
            Some(cwd) if cwd.trim().is_empty() => {
                return Err(format!(
                    "{} declares an empty `cwd`: fix the profile before importing",
                    profile_path.display()
                ));
            }
            Some(cwd) => fields.push((mapped("cwd"), cwd.to_string())),
            None => wrong_type.push("cwd"),
        }
    }
    if let Some(value) = root.get("tokenizer") {
        match value.as_str() {
            Some(tokenizer) if tokenizer.trim().is_empty() => {
                return Err(format!(
                    "{} declares an empty `tokenizer`: fix the profile before importing",
                    profile_path.display()
                ));
            }
            Some(tokenizer) => fields.push((mapped("tokenizer"), tokenizer.to_string())),
            None => wrong_type.push("tokenizer"),
        }
    }
    if let Some(value) = root.get("lib_dirs") {
        match value.as_array() {
            None => wrong_type.push("lib_dirs"),
            Some(dirs) => {
                let entries: Vec<&str> =
                    dirs.iter().filter_map(serde_json::Value::as_str).collect();
                if entries.len() != dirs.len() {
                    return Err(format!(
                        "{} `lib_dirs` holds a non-string entry",
                        profile_path.display()
                    ));
                }
                fields.push((mapped("lib_dirs"), entries.join(", ")));
            }
        }
    }
    if let Some(value) = root.get("env") {
        match value.as_object() {
            None => wrong_type.push("env"),
            Some(env) => {
                if env.values().any(|v| v.as_str().is_none()) {
                    return Err(format!(
                        "{} `env` holds a non-string value",
                        profile_path.display()
                    ));
                }
                let tokens: Vec<String> = env
                    .iter()
                    .map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or_default()))
                    .collect();
                fields.push((mapped("env"), tokens.join(" ")));
            }
        }
    }
    for key in ["gpu", "parallel"] {
        if let Some(value) = root.get(key) {
            match value.as_u64() {
                Some(number) => fields.push((mapped(key), number.to_string())),
                None => wrong_type.push(key),
            }
        }
    }
    let owned = harness_owned_present(lane, &root);
    for &key in lane.launcher_only {
        if root.contains_key(key) {
            notes.push(launcher_only_note(key));
        }
    }
    if let Some(vision) = vision_block {
        let mut tokens: Vec<String> = Vec::new();
        for field in lane.vision {
            match field.kind {
                VisionFieldKind::RequiredString => {
                    match vision.get(field.key).and_then(serde_json::Value::as_str) {
                        Some(value) => tokens.push(format!("{}={value}", field.key)),
                        None => {
                            return Err(format!(
                                "{} vision block lacks `{}`",
                                profile_path.display(),
                                field.key
                            ))
                        }
                    }
                }
                VisionFieldKind::String => {
                    if let Some(value) = vision.get(field.key) {
                        match value.as_str() {
                            Some(text) => tokens.push(format!("{}={text}", field.key)),
                            None => {
                                notes.push(format!("vision.{} (present, wrong type)", field.key))
                            }
                        }
                    }
                }
                VisionFieldKind::Unsigned => {
                    if let Some(value) = vision.get(field.key) {
                        match value.as_u64() {
                            Some(n) => tokens.push(format!("{}={n}", field.key)),
                            None => {
                                notes.push(format!("vision.{} (present, wrong type)", field.key))
                            }
                        }
                    }
                }
                VisionFieldKind::Bool => {
                    if let Some(value) = vision.get(field.key) {
                        match value.as_bool() {
                            Some(on) => tokens.push(format!("{}={on}", field.key)),
                            None => {
                                notes.push(format!("vision.{} (present, wrong type)", field.key))
                            }
                        }
                    }
                }
                VisionFieldKind::Gpu => match vision.get(field.key) {
                    Some(serde_json::Value::Bool(on)) => tokens.push(format!("gpu={on}")),
                    Some(_) => {
                        return Err(format!(
                            "{} vision `gpu` must be a boolean",
                            profile_path.display()
                        ))
                    }
                    // The engine reads an absent gpu as falsy, while the
                    // renderer's token-absent default is true — an omitted key
                    // imported silently would flip the encoder CPU→GPU. The
                    // faithful token for an absent key is the explicit false.
                    None => tokens.push("gpu=false".to_string()),
                },
            }
        }
        for key in vision.keys() {
            if !lane.vision.iter().any(|field| field.key == key.as_str()) {
                notes.push(format!("vision.{key}"));
            }
        }
        fields.push((mapped("vision"), tokens.join(" ")));
    }
    if let Some(value) = root.get("sampling") {
        match value.as_object() {
            None => wrong_type.push("sampling"),
            Some(sampling) => {
                let mut tokens: Vec<String> = Vec::new();
                for (key, value) in sampling {
                    // `Value`'s Display keeps the source's numeric form (int stays
                    // int, 1.0 stays 1.0), which is what the renderer re-parses.
                    if value.as_u64().is_none()
                        && value.as_f64().is_none()
                        && value.as_bool().is_none()
                    {
                        return Err(format!(
                            "{} `sampling` value for `{key}` is neither number nor bool",
                            profile_path.display()
                        ));
                    }
                    tokens.push(format!("{key}={value}"));
                }
                fields.push((mapped("sampling"), tokens.join(" ")));
            }
        }
    }
    if lane.is_mapped("uncensored") {
        if let Some(on) = root.get("uncensored") {
            match on.as_bool() {
                Some(on) => fields.push((mapped("uncensored"), on.to_string())),
                None => {
                    return Err(format!(
                        "{} `uncensored` must be a boolean",
                        profile_path.display()
                    ))
                }
            }
        }
    }
    if let Some(value) = root.get("aliases") {
        match value.as_array() {
            None => wrong_type.push("aliases"),
            Some(names) => {
                let entries: Vec<&str> =
                    names.iter().filter_map(serde_json::Value::as_str).collect();
                if entries.len() != names.len() {
                    return Err(format!(
                        "{} `aliases` holds a non-string entry",
                        profile_path.display()
                    ));
                }
                if entries.iter().any(|entry| entry.trim().is_empty()) {
                    return Err(format!(
                        "{} carries an empty `aliases` entry: fix the profile before importing",
                        profile_path.display()
                    ));
                }
                fields.push((mapped("aliases"), entries.join(", ")));
            }
        }
    }
    if let Some(value) = root.get("reasoning_budget_tokens") {
        match value.as_u64() {
            Some(number) => fields.push((mapped("reasoning_budget_tokens"), number.to_string())),
            None => wrong_type.push("reasoning_budget_tokens"),
        }
    }
    let mut unmapped: Vec<String> = wrong_type
        .iter()
        .map(|key| format!("{key} (present, wrong type)"))
        .chain(notes)
        .collect();
    add_unmapped_root_keys(lane, &root, &owned, &mut unmapped);
    Ok(ImportReport {
        fields,
        dropped: owned.iter().map(|name| (*name).to_string()).collect(),
        unmapped,
        serve_model_absent,
        serve_model_source: "model_name",
        dropped_note: DROPPED_NOTE_DEFAULT,
        conflict: None,
    })
}

/// Reads one strata profile through the shared lane reader.
///
/// # Errors
///
/// The lane refusal sentence; see [`import_profile`].
fn strata_import(profile_path: &Path) -> Result<ImportReport, String> {
    import_profile(&STRATA_LANE, profile_path)
}

/// Reads one xolotl profile through the shared lane reader.
///
/// # Errors
///
/// The lane refusal sentence; see [`import_profile`].
fn xolotl_import(profile_path: &Path) -> Result<ImportReport, String> {
    import_profile(&XOLOTL_LANE, profile_path)
}

/// Reads one flat llama launcher config through the scan reader contract: one
/// `key: value` document, every problem line refused by name, and an empty or
/// comment-only document refused instead of importing zero keys.
///
/// # Arguments
///
/// * `config_path` - the operator's flat YAML llama launcher config to read.
///
/// # Errors
///
/// The refusal sentence naming an unreadable file, its problem lines, or a
/// document that carries no keys.
fn read_flat_config(config_path: &Path) -> Result<BTreeMap<String, String>, String> {
    let text = std::fs::read_to_string(config_path)
        .map_err(|error| format!("cannot read {}: {error}", config_path.display()))?;
    let (map, problems) = parse_flat_yaml(&text);
    if !problems.is_empty() {
        return Err(format!(
            "{} is not a clean flat config: {}",
            config_path.display(),
            problems.join("; ")
        ));
    }
    if map.is_empty() {
        return Err(format!(
            "{} holds no `key: value` lines: nothing to import",
            config_path.display()
        ));
    }
    Ok(map)
}

/// Reads one flat llama launcher config into the shared [`ImportReport`] field
/// list through [`LLAMA_LANE`] — the one writer of the config-to-row mapping,
/// shared by both command paths.
///
/// # Arguments
///
/// * `config_path` - the operator's flat YAML llama launcher config to read.
///
/// # Errors
///
/// The refusal sentence naming an unreadable file, a scan problem line
/// (junk, duplicate or invalid key), a present but blank `model:`, or a
/// forbidden `extra_args` word refused by the llama policy record.
fn llama_import(config_path: &Path) -> Result<ImportReport, String> {
    let lane = &LLAMA_LANE;
    let map = read_flat_config(config_path)?;
    if map
        .get("model")
        .is_some_and(|value| value.trim().is_empty())
    {
        return Err(format!(
            "{} declares an empty `model`: fix the config before importing",
            config_path.display()
        ));
    }
    // A passthrough word enters through the same policy check the scan and the
    // render use; a word the record refuses is refused here by name, never
    // filtered out silently and never allowed to reach a row.
    if let Some(extra) = map
        .get("extra_args")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    {
        let name = map
            .get("name")
            .map(String::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .or_else(|| config_path.file_stem().and_then(|stem| stem.to_str()))
            .unwrap_or("llama");
        crate::engine::llama::check_extra_words_value("llama", name, extra)
            .map_err(|error| format!("{} refuses `extra_args`: {error}", config_path.display()))?;
    }
    let mut fields: Vec<(String, String)> = Vec::new();
    fields.push(("engine".to_string(), lane.engine.to_string()));
    for entry in lane.mapped {
        if let Some(value) = map.get(entry.profile_key) {
            fields.push((entry.row_key.to_string(), value.clone()));
        }
    }
    let owned: Vec<&'static str> = lane
        .harness_owned
        .iter()
        .copied()
        .filter(|key| map.contains_key(*key))
        .collect();
    let mut unmapped: Vec<String> = Vec::new();
    if !map.contains_key("model") {
        unmapped.push("model (absent; the row must supply it)".to_string());
    }
    for key in map.keys() {
        if !lane.is_mapped(key)
            && !owned.contains(&key.as_str())
            && !lane.launcher_only.contains(&key.as_str())
        {
            unmapped.push(key.clone());
        }
    }
    Ok(ImportReport {
        fields,
        dropped: owned.iter().map(|name| (*name).to_string()).collect(),
        unmapped,
        serve_model_absent: false,
        serve_model_source: "model_name",
        dropped_note: DROPPED_NOTE_DEFAULT,
        conflict: None,
    })
}

/// The strata lane's guidance header: the migration command, the row-rendered
/// statement, and the copy-forward keys. This byte sequence is pinned.
fn strata_header(profile_path: &Path) -> String {
    format!(
        "# strata template row rendered by `simpleharn import strata {}` (ruling 2026-11-02).\n\
         # The harness now RENDERS this profile from the row: the strata_* keys below are\n\
         # the whole engine config. Copy the scheduling keys (`category`, `vram_gb`,\n\
         # `cost`, `load_timeout`, `launch_only_with_at_least_vram_free`, `context`)\n\
         # and `name`/`model` from the row you are replacing; `serve_model` rides the\n\
         # `model_name` the profile already declares. If the old row carried\n\
         # `strata_python:`, copy that line too \u{2014} the interpreter is a row key, never a\n\
         # profile field.\n",
        profile_path.display()
    )
}

/// The xolotl lane's guidance header: the migration command, the row-rendered
/// statement, and the row-only interpreter, launcher, and passthrough lines.
/// Unlike the strata header, it carries no llama-only `context` line.
fn xolotl_header(profile_path: &Path) -> String {
    format!(
        "# xolotl template row rendered by `simpleharn import xolotl {}`.\n\
         # The harness now RENDERS this profile from the row: the xolotl_* keys below are\n\
         # the whole engine config. Copy the scheduling keys (`category`, `vram_gb`,\n\
         # `cost`, `load_timeout`, `min_turn`, `launch_only_with_at_least_vram_free`)\n\
         # and `name`/`model` from the row you are replacing; `serve_model` rides the\n\
         # `model_name` the profile already declares. If the old row carried\n\
         # `xolotl_python:` or `xolotl_launcher:`, copy those lines too \u{2014} the\n\
         # interpreter and the shim launcher are row keys, never profile fields. If the\n\
         # old row carried `xolotl_profile_extra:`, copy that line too \u{2014} it is the\n\
         # row passthrough for the profile's non-forced fork keys (which are reported as\n\
         # not mapped); `--apply` preserves the line and the harness does not auto-merge\n\
         # the profile's extras into it.\n",
        profile_path.display()
    )
}

/// The llama lane's guidance header: the migration command, the row-rendered
/// statement, the row-only copy-forward lines, and the stem rule. The bind
/// pair is harness-forced and never emitted; `host`/`port` drop into the shared
/// dropped line instead.
fn llama_header(config_path: &Path) -> String {
    format!(
        "# llama template row rendered by `simpleharn import llama {}`.\n\
         # The harness maps the typed keys below to llama-server flags and renders\n\
         # the row into the launch argv; the bind host and port are harness-forced.\n\
         # Copy the scheduling keys (`category`, `vram_gb`, `cost`, `load_timeout`,\n\
         # `launch_only_with_at_least_vram_free`) from the row you are replacing.\n\
         # The row file stem is the model identity; a `name` key must match it.\n\
         # If the old row carried `cpu_offload:` or `llama_server_exe:`, copy those\n\
         # lines from the row you are replacing; they are row-only keys, never config\n\
         # fields. `cpu_offload: true` forces `-ngl 0` and suppresses `ngl:`, and the\n\
         # launcher hard-codes its own binary path. `--apply` preserves both lines\n\
         # byte-verbatim.\n",
        config_path.display()
    )
}

/// The config-name normalization `serve/config.py` uses: trim, lowercase,
/// underscore to dash, drop a leading `--`.
fn basalt_config_name(key: &str) -> String {
    key.trim()
        .to_ascii_lowercase()
        .replace('_', "-")
        .trim_start_matches("--")
        .to_string()
}

/// Looks up one verified Basalt engine argv door by its normalized name.
fn basalt_arg_door(name: &str) -> Option<&'static BasaltArgDoor> {
    BASALT_ARG_DOORS.iter().find(|door| door.name == name)
}

/// The integer payload of a JSON number only when it is an integer.
fn basalt_json_whole(number: &serde_json::Number) -> Option<i128> {
    number
        .as_i64()
        .map(i128::from)
        .or_else(|| number.as_u64().map(i128::from))
}

/// Parses a decimal integer word the engine accepts (`-?[0-9]+`).
fn basalt_parse_decimal(text: &str) -> Option<i128> {
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let start = usize::from(bytes[0] == b'-');
    if start == bytes.len() || !bytes[start..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    text.parse::<i128>().ok()
}

/// Rejects an engine-arg value that cannot ride one `basalt_engine_args` entry.
fn basalt_word(text: &str, key: &str) -> Result<String, String> {
    if text.trim().is_empty() {
        return Err(format!("`{key}` expects a non-empty value"));
    }
    if text.chars().any(|c| c.is_whitespace()) {
        return Err(format!(
            "`{key}` value contains whitespace; `basalt_engine_args` entries carry one word each"
        ));
    }
    if text.contains(',') {
        return Err(format!(
            "`{key}` value contains a comma and cannot ride comma-separated `basalt_engine_args`"
        ));
    }
    if text.starts_with("--") {
        return Err(format!(
            "`{key}` value starts with `--` and would be read as an engine flag"
        ));
    }
    Ok(text.to_string())
}

/// Splits a flag and value into `basalt_engine_args` entries: separate entries
/// normally, and the `--flag=value` form when the value starts with a single
/// dash (`-1`), because a bare single-dash entry is refused as short-option
/// shape.
fn basalt_flag_value(flag: &str, text: String) -> Vec<String> {
    if text.starts_with('-') {
        vec![format!("{flag}={text}")]
    } else {
        vec![flag.to_string(), text]
    }
}

/// Validates one engine-flag value against its flags.toml type and returns the
/// word the engine parser expects.
fn basalt_scalar_text(
    kind: BasaltArgKind,
    key: &str,
    value: &serde_json::Value,
) -> Result<String, String> {
    match value {
        serde_json::Value::String(text) => {
            let text = basalt_word(text, key)?;
            match kind {
                BasaltArgKind::String | BasaltArgKind::Custom => Ok(text),
                BasaltArgKind::Int32 => {
                    let Some(number) = basalt_parse_decimal(&text) else {
                        return Err(format!("`{key}` needs an integer within range"));
                    };
                    if !(i32::MIN as i128..=i32::MAX as i128).contains(&number) {
                        return Err(format!("`{key}` needs an integer within range"));
                    }
                    Ok(text)
                }
                BasaltArgKind::Int64 => {
                    let Some(number) = basalt_parse_decimal(&text) else {
                        return Err(format!("`{key}` needs an integer within range"));
                    };
                    if !(i64::MIN as i128..=i64::MAX as i128).contains(&number) {
                        return Err(format!("`{key}` needs an integer within range"));
                    }
                    Ok(text)
                }
                BasaltArgKind::CountI32 => {
                    let Some(number) = basalt_parse_decimal(&text) else {
                        return Err(format!("`{key}` needs a nonnegative integer within range"));
                    };
                    if !(0..=i32::MAX as i128).contains(&number) {
                        return Err(format!("`{key}` needs a nonnegative integer within range"));
                    }
                    Ok(text)
                }
                BasaltArgKind::CountMib => {
                    let Some(number) = basalt_parse_decimal(&text) else {
                        return Err(format!("`{key}` needs a nonnegative integer within range"));
                    };
                    let limit = ((i64::MAX as u64) / (1024 * 1024)) as i128;
                    if !(0..=limit).contains(&number) {
                        return Err(format!("`{key}` needs a nonnegative integer within range"));
                    }
                    Ok(text)
                }
                BasaltArgKind::F64 => {
                    let Ok(number) = text.parse::<f64>() else {
                        return Err(format!("`{key}` needs a finite number"));
                    };
                    if !number.is_finite() {
                        return Err(format!("`{key}` needs a finite number"));
                    }
                    Ok(text)
                }
                BasaltArgKind::Choice(choices) => {
                    if choices.contains(&text.as_str()) {
                        Ok(text)
                    } else {
                        Err(format!(
                            "`{key}` must be one of {}: {text}",
                            choices.join(", ")
                        ))
                    }
                }
            }
        }
        serde_json::Value::Number(number) => {
            let text = number.to_string();
            match kind {
                BasaltArgKind::String | BasaltArgKind::Custom => Ok(text),
                BasaltArgKind::Int32 => {
                    let Some(whole) = basalt_json_whole(number) else {
                        return Err(format!("`{key}` needs an integer within range"));
                    };
                    if !(i32::MIN as i128..=i32::MAX as i128).contains(&whole) {
                        return Err(format!("`{key}` needs an integer within range"));
                    }
                    Ok(text)
                }
                BasaltArgKind::Int64 => {
                    let Some(whole) = basalt_json_whole(number) else {
                        return Err(format!("`{key}` needs an integer within range"));
                    };
                    if !(i64::MIN as i128..=i64::MAX as i128).contains(&whole) {
                        return Err(format!("`{key}` needs an integer within range"));
                    }
                    Ok(text)
                }
                BasaltArgKind::CountI32 => {
                    let Some(whole) = number.as_u64() else {
                        return Err(format!("`{key}` needs a nonnegative integer within range"));
                    };
                    if whole > i32::MAX as u64 {
                        return Err(format!("`{key}` needs a nonnegative integer within range"));
                    }
                    Ok(text)
                }
                BasaltArgKind::CountMib => {
                    let Some(whole) = number.as_u64() else {
                        return Err(format!("`{key}` needs a nonnegative integer within range"));
                    };
                    if whole > (i64::MAX as u64) / (1024 * 1024) {
                        return Err(format!("`{key}` needs a nonnegative integer within range"));
                    }
                    Ok(text)
                }
                BasaltArgKind::F64 => {
                    let Some(number) = number.as_f64() else {
                        return Err(format!("`{key}` needs a finite number"));
                    };
                    if !number.is_finite() {
                        return Err(format!("`{key}` needs a finite number"));
                    }
                    Ok(text)
                }
                BasaltArgKind::Choice(choices) => Err(format!(
                    "`{key}` must be one of {}: {text}",
                    choices.join(", ")
                )),
            }
        }
        _ => Err(format!("`{key}` expects a string or number")),
    }
}

/// Converts one verified engine flag value to engine argv words, following
/// `serve/config.py::engine_words`: switches are true/false, optional flags
/// take a bare flag or one value, two-value flags take a list of two, and list
/// flags take one scalar value (a comma-bearing list cannot ride
/// `basalt_engine_args` and is refused by name).
fn basalt_door_words(
    door: &BasaltArgDoor,
    key: &str,
    value: &serde_json::Value,
) -> Result<Vec<String>, String> {
    let flag = format!("--{}", door.name);
    match door.form {
        BasaltArgForm::Switch => match value {
            serde_json::Value::Bool(true) => Ok(vec![flag]),
            serde_json::Value::Bool(false) => Ok(Vec::new()),
            _ => Err(format!("`{key}` expects true or false (a switch)")),
        },
        BasaltArgForm::Optional => match value {
            serde_json::Value::Bool(true) => Ok(vec![flag]),
            serde_json::Value::Bool(false) => Ok(Vec::new()),
            _ => Ok(basalt_flag_value(
                &flag,
                basalt_scalar_text(door.kind, key, value)?,
            )),
        },
        BasaltArgForm::Value => match value {
            serde_json::Value::Bool(_) => Err(format!("`{key}` takes a value, not true/false")),
            serde_json::Value::Array(_) => Err(format!("`{key}` takes one value, not a list")),
            _ => Ok(basalt_flag_value(
                &flag,
                basalt_scalar_text(door.kind, key, value)?,
            )),
        },
        BasaltArgForm::List => match value {
            serde_json::Value::Bool(_) => Err(format!("`{key}` takes a value, not true/false")),
            serde_json::Value::Array(items) => {
                if items.is_empty() {
                    return Err(format!(
                        "`{key}` expects a nonnegative integer or a list of nonnegative integers"
                    ));
                }
                let mut parts = Vec::with_capacity(items.len());
                for item in items {
                    let Some(number) = item.as_u64() else {
                        return Err(format!("`{key}` expects a list of nonnegative integers"));
                    };
                    parts.push(number.to_string());
                }
                Err(format!(
                    "`{key}` list value `{}` contains commas and cannot ride comma-separated `basalt_engine_args`; give one integer or do not map it",
                    parts.join(",")
                ))
            }
            serde_json::Value::Null | serde_json::Value::Object(_) => {
                Err(format!("`{key}` expects a string or number"))
            }
            _ => Ok(basalt_flag_value(
                &flag,
                basalt_scalar_text(door.kind, key, value)?,
            )),
        },
        BasaltArgForm::Two => match value {
            serde_json::Value::Array(items) if items.len() == 2 => {
                let first = basalt_scalar_text(BasaltArgKind::Custom, key, &items[0])?;
                let second = basalt_scalar_text(BasaltArgKind::Custom, key, &items[1])?;
                if second.starts_with('-') {
                    return Err(format!(
                        "`{key}` second value starts with a single dash and cannot ride `basalt_engine_args`"
                    ));
                }
                if first.starts_with('-') {
                    Ok(vec![format!("{flag}={first}"), second])
                } else {
                    Ok(vec![flag, first, second])
                }
            }
            _ => Err(format!("`{key}` must be a list of two values [start, end]")),
        },
    }
}

/// Validates one `basalt_sampling` value with the same accept/refuse rules as
/// `src/engine/basalt.rs::sampling_object`: `answer-room` is `auto` or a whole
/// number; every other key is a JSON number.
fn basalt_sampling_value(
    qualified: &str,
    key: &str,
    name: &str,
    value: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    if !BASALT_SAMPLING_KEYS.contains(&name) {
        return Err(format!(
            "{qualified}: `basalt_sampling` `{key}` is not a sampling default; the knob models only {}",
            BASALT_SAMPLING_KEYS.join(", ")
        ));
    }
    if name == "answer-room" {
        let whole = value.as_u64().is_some();
        let auto = matches!(value.as_str(), Some("auto"));
        if !whole && !auto {
            return Err(format!(
                "{qualified}: `basalt_sampling` `{key}` must map to `auto` or a whole number of tokens: {value}"
            ));
        }
    } else if !matches!(value, serde_json::Value::Number(_)) {
        return Err(format!(
            "{qualified}: `basalt_sampling` `{key}` must map to a number: {value}"
        ));
    }
    Ok(value.clone())
}

/// Refuses a known foreign sampling option the harness door cannot carry.
fn basalt_foreign_sampling(qualified: &str, key: &str) -> String {
    format!(
        "{qualified}: `basalt_sampling` `{key}` is not a sampling default; the knob models only {}",
        BASALT_SAMPLING_KEYS.join(", ")
    )
}

/// Validates a `basalt_parallel` slot count (whole number 1..=8).
fn basalt_slot_value(qualified: &str, value: &serde_json::Value) -> Result<u32, String> {
    let whole = match value {
        serde_json::Value::Number(number) => {
            let Some(number) = number.as_u64() else {
                return Err(format!(
                    "{qualified}: `basalt_parallel` must be a whole number {}..={}: {value}",
                    crate::engine::basalt::MAX_RUNNING_MIN,
                    crate::engine::basalt::MAX_RUNNING_MAX
                ));
            };
            number
        }
        serde_json::Value::String(text) => {
            let text = text.trim();
            if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(format!(
                    "{qualified}: `basalt_parallel` must be a whole number {}..={}: {value}",
                    crate::engine::basalt::MAX_RUNNING_MIN,
                    crate::engine::basalt::MAX_RUNNING_MAX
                ));
            }
            text.parse::<u64>().map_err(|_| {
                format!(
                    "{qualified}: `basalt_parallel` must be a whole number {}..={}: {value}",
                    crate::engine::basalt::MAX_RUNNING_MIN,
                    crate::engine::basalt::MAX_RUNNING_MAX
                )
            })?
        }
        _ => {
            return Err(format!(
                "{qualified}: `basalt_parallel` must be a whole number {}..={}: {value}",
                crate::engine::basalt::MAX_RUNNING_MIN,
                crate::engine::basalt::MAX_RUNNING_MAX
            ));
        }
    };
    if !(u64::from(crate::engine::basalt::MAX_RUNNING_MIN)
        ..=u64::from(crate::engine::basalt::MAX_RUNNING_MAX))
        .contains(&whole)
    {
        return Err(format!(
            "{qualified}: `basalt_parallel` must be a whole number {}..={}: {value}",
            crate::engine::basalt::MAX_RUNNING_MIN,
            crate::engine::basalt::MAX_RUNNING_MAX
        ));
    }
    Ok(whole as u32)
}

/// Validates a Basalt `vision` mode: off, dynamic, cpu, or a GPU number.
fn basalt_vision_value(qualified: &str, value: &serde_json::Value) -> Result<String, String> {
    match value {
        serde_json::Value::String(text) => {
            let text = text.trim().to_ascii_lowercase();
            if matches!(text.as_str(), "off" | "dynamic" | "cpu") {
                return Ok(text);
            }
            if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) {
                let number = text.parse::<u64>().map_err(|_| {
                    format!(
                        "{qualified}: `basalt_vision` vision mode must be off, dynamic, cpu, or a GPU number (got {value})"
                    )
                })?;
                return Ok(number.to_string());
            }
            Err(format!(
                "{qualified}: `basalt_vision` vision mode must be off, dynamic, cpu, or a GPU number (got {value})"
            ))
        }
        serde_json::Value::Number(number) => {
            let Some(number) = number.as_u64() else {
                return Err(format!(
                    "{qualified}: `basalt_vision` vision mode must be off, dynamic, cpu, or a GPU number (got {value})"
                ));
            };
            Ok(number.to_string())
        }
        _ => Err(format!(
            "{qualified}: `basalt_vision` vision mode must be off, dynamic, cpu, or a GPU number (got {value})"
        )),
    }
}

/// Blanks `//` comments outside quoted strings, matching
/// `serve/util/config_json.py`, so Basalt config files with comments read.
fn basalt_strip_comments(text: &str) -> Result<String, String> {
    if !text.contains("//") {
        return Ok(text.to_string());
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut quoted = false;
    while i < bytes.len() {
        let byte = bytes[i];
        if quoted && byte == b'\\' {
            out.push(byte);
            i += 1;
            if i < bytes.len() {
                out.push(bytes[i]);
                i += 1;
            }
            continue;
        }
        if byte == b'"' {
            quoted = !quoted;
            out.push(byte);
            i += 1;
            continue;
        }
        if !quoted && byte == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let end = bytes[i..]
                .iter()
                .position(|&c| c == b'\n')
                .map_or(bytes.len(), |offset| i + offset);
            out.resize(out.len() + (end - i), b' ');
            i = end;
            continue;
        }
        out.push(byte);
        i += 1;
    }
    String::from_utf8(out).map_err(|error| format!("config comments are not valid UTF-8: {error}"))
}

/// Reads one Basalt v2 config object through the engine's rules: BOM ignored,
/// `//` comments blanked, version and top-level keys checked by name.
fn read_basalt_config(
    config_path: &Path,
) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    let text = std::fs::read_to_string(config_path)
        .map_err(|error| format!("cannot read {}: {error}", config_path.display()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let text = basalt_strip_comments(text)?;
    let value: serde_json::Value = serde_json::from_str(&text)
        .map_err(|error| format!("{} is not valid JSON: {error}", config_path.display()))?;
    let root = value.as_object().cloned().ok_or_else(|| {
        format!(
            "{} is not a JSON object config: expected {{\"version\": 2, \"models\": [...]}}",
            config_path.display()
        )
    })?;
    if let Some(version) = root.get("version") {
        let serde_json::Value::Number(number) = version else {
            return Err(format!(
                "{}: `version` must be a whole number",
                config_path.display()
            ));
        };
        let whole = if number.is_u64() {
            number.as_u64().unwrap_or(0)
        } else if number.is_i64() {
            let signed = number.as_i64().unwrap_or(0);
            if signed > 2 {
                return Err(format!(
                    "{}: this is a v{signed} config; this Basalt reads v2",
                    config_path.display()
                ));
            }
            return Err(format!(
                "{}: Basalt requires v2 config",
                config_path.display()
            ));
        } else {
            return Err(format!(
                "{}: `version` must be a whole number",
                config_path.display()
            ));
        };
        if whole > 2 {
            return Err(format!(
                "{}: this is a v{whole} config; this Basalt reads v2",
                config_path.display()
            ));
        }
        if whole < 2 {
            return Err(format!(
                "{}: Basalt requires v2 config",
                config_path.display()
            ));
        }
    }
    if root.contains_key("v") || !root.contains_key("models") {
        return Err(format!(
            "{}: Basalt requires v2 config",
            config_path.display()
        ));
    }
    for key in root.keys() {
        if !matches!(key.as_str(), "version" | "server" | "engine" | "models") {
            return Err(format!(
                "{}: unexpected top-level key `{key}`",
                config_path.display()
            ));
        }
    }
    Ok(root)
}

/// Reads one Basalt v2 server config into the shared [`ImportReport`] field
/// list through [`BASALT_LANE`]: flattens `models[0]`, maps the typed legs and
/// verified engine argv doors, drops harness-owned keys by name, and reports
/// what has no door.
fn basalt_import(config_path: &Path) -> Result<ImportReport, String> {
    let lane = &BASALT_LANE;
    let root = read_basalt_config(config_path)?;
    let path = config_path.display();
    let mut fields: Vec<(String, String)> = Vec::new();
    fields.push(("engine".to_string(), lane.engine.to_string()));
    let mut dropped: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();

    let models = root
        .get("models")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| {
            format!("{path}: `models` must be a list of at least one object with a `model` key")
        })?;
    if models.is_empty() || !models.iter().all(serde_json::Value::is_object) {
        return Err(format!(
            "{path}: `models` must be a list of at least one object with a `model` key"
        ));
    }
    for index in 1..models.len() {
        notes.push(format!("models[{index}] (import maps models[0] only)"));
    }
    let entry = models[0].as_object().expect("checked above");

    let model = entry
        .get("model")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            format!("{path}: models[0]: `model` must be a non-empty string naming the model file")
        })?;
    let model_spellings: Vec<&str> = entry
        .keys()
        .map(String::as_str)
        .filter(|key| basalt_config_name(key) == "model")
        .collect();
    if model_spellings.len() > 1 {
        return Err(format!(
            "{path}: models[0]: `model` is spelled twice ({:?} and {:?}); one normalized `model` key",
            model_spellings[0], model_spellings[1]
        ));
    }
    fields.push((lane.mapped_row("model").to_string(), model.to_string()));
    let alias_spellings: Vec<&str> = entry
        .keys()
        .map(String::as_str)
        .filter(|key| basalt_config_name(key) == "alias")
        .collect();
    if alias_spellings.len() > 1 {
        return Err(format!(
            "{path}: models[0]: `alias` is spelled twice ({:?} and {:?}); one normalized `alias` key",
            alias_spellings[0], alias_spellings[1]
        ));
    }
    let mut serve_model_absent = true;
    if let Some(alias_key) = alias_spellings.first() {
        let alias = entry
            .get(*alias_key)
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| format!("{path}: models[0].{alias_key} must be a non-empty string"))?;
        fields.push((lane.mapped_row("alias").to_string(), alias.to_string()));
        serve_model_absent = false;
    }

    let mut sampling_shared: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    let mut sampling_entry: BTreeMap<String, serde_json::Value> = BTreeMap::new();
    let mut args_shared: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    let mut args_entry: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    let mut slot_shared: Option<(String, u32)> = None;
    let mut slot_entry: Option<(String, u32)> = None;
    let mut vision_shared: Option<String> = None;
    let mut vision_entry: Option<String> = None;

    if let Some(server) = root.get("server") {
        let server = server
            .as_object()
            .ok_or_else(|| format!("{path}: `server` must be an object"))?;
        for key in server.keys() {
            let qualified = format!("server.{key}");
            let name = basalt_config_name(key);
            if name.is_empty() {
                notes.push(format!("{qualified} (empty key)"));
                continue;
            }
            if name == "host" || name == "port" {
                dropped.push(qualified);
                continue;
            }
            let flag = format!("--{name}");
            if crate::engine::policy::forbidden_basalt_server_flag(&flag).is_some() {
                dropped.push(qualified);
                continue;
            }
            notes.push(format!("{qualified} (server option has no row door)"));
        }
    }

    if let Some(engine) = root.get("engine") {
        let engine = engine
            .as_object()
            .ok_or_else(|| format!("{path}: `engine` must be an object"))?;
        let mut slot_origin: Option<String> = None;
        let mut vision_seen = false;
        for (key, value) in engine {
            let qualified = format!("engine.{key}");
            let name = basalt_config_name(key);
            if name.is_empty() {
                notes.push(format!("{qualified} (empty key)"));
                continue;
            }
            if matches!(
                name.as_str(),
                "host" | "port" | "gpu" | "idle-unload" | "fit-max-tokens"
            ) {
                dropped.push(qualified);
                continue;
            }
            if BASALT_SAMPLING_KEYS.contains(&name.as_str()) {
                let checked = basalt_sampling_value(&qualified, key, &name, value)?;
                if sampling_shared.insert(name.clone(), checked).is_some() {
                    return Err(format!(
                        "{qualified}: `basalt_sampling` `{name}` is spelled twice: one server option, one value"
                    ));
                }
                continue;
            }
            if BASALT_FOREIGN_SAMPLING_KEYS.contains(&name.as_str()) {
                return Err(basalt_foreign_sampling(&qualified, key));
            }
            if name == "vision" {
                if vision_seen {
                    return Err(format!(
                        "{qualified}: `basalt_vision` `vision` is spelled twice"
                    ));
                }
                vision_seen = true;
                vision_shared = Some(basalt_vision_value(&qualified, value)?);
                continue;
            }
            if name == "parallel" || name == "max-running" {
                let count = basalt_slot_value(&qualified, value)?;
                if let Some(previous) = &slot_origin {
                    if previous != &name {
                        return Err(format!(
                            "{qualified}: engine declares both slot keys (`{previous}` and `{name}`)"
                        ));
                    }
                    return Err(format!(
                        "{qualified}: `basalt_parallel` slot key is spelled twice"
                    ));
                }
                slot_origin = Some(name.clone());
                slot_shared = Some((qualified, count));
                continue;
            }
            let flag = format!("--{name}");
            if crate::engine::policy::forbidden_basalt_server_flag(&flag).is_some() {
                let owner = crate::engine::policy::basalt_server_arg_owner(&flag)
                    .unwrap_or("the harness writes it");
                return Err(format!(
                    "{qualified}: `basalt_engine_args` refuses `{flag}` - harness-owned flag: {owner}; remove it from the config"
                ));
            }
            match basalt_server_option(&name) {
                Some(BasaltServerOptionScope::ModelEntry) => {
                    return Err(format!(
                        "{qualified}: a model-entry option, set it in a model entry"
                    ));
                }
                Some(BasaltServerOptionScope::Entry) => {
                    notes.push(format!("{qualified} (server option has no row door)"));
                    continue;
                }
                Some(BasaltServerOptionScope::ServerOnly) => {
                    return Err(format!(
                        "{qualified}: a server option, set it under \"server\""
                    ));
                }
                None => {}
            }
            if let Some(door) = basalt_arg_door(&name) {
                if args_shared.contains_key(&name) {
                    return Err(format!(
                        "{qualified}: engine flag `--{name}` is spelled twice"
                    ));
                }
                let words = basalt_door_words(door, &qualified, value)?;
                args_shared.insert(name, (qualified, words));
                continue;
            }
            notes.push(format!("{qualified} (no verified Basalt engine argv flag)"));
        }
    }

    let mut slot_origin: Option<String> = None;
    let mut vision_seen = false;
    for (key, value) in entry {
        let qualified = format!("models[0].{key}");
        let name = basalt_config_name(key);
        if name.is_empty() {
            notes.push(format!("{qualified} (empty key)"));
            continue;
        }
        if name == "model" || name == "alias" {
            continue;
        }
        if matches!(name.as_str(), "gpu" | "idle-unload" | "fit-max-tokens") {
            dropped.push(qualified);
            continue;
        }
        if BASALT_SAMPLING_KEYS.contains(&name.as_str()) {
            let checked = basalt_sampling_value(&qualified, key, &name, value)?;
            if sampling_entry.insert(name.clone(), checked).is_some() {
                return Err(format!(
                    "{qualified}: `basalt_sampling` `{name}` is spelled twice: one server option, one value"
                ));
            }
            continue;
        }
        if BASALT_FOREIGN_SAMPLING_KEYS.contains(&name.as_str()) {
            return Err(basalt_foreign_sampling(&qualified, key));
        }
        if name == "vision" {
            if vision_seen {
                return Err(format!(
                    "{qualified}: `basalt_vision` `vision` is spelled twice"
                ));
            }
            vision_seen = true;
            vision_entry = Some(basalt_vision_value(&qualified, value)?);
            continue;
        }
        if name == "parallel" || name == "max-running" {
            let count = basalt_slot_value(&qualified, value)?;
            if let Some(previous) = &slot_origin {
                if previous != &name {
                    return Err(format!(
                        "{qualified}: models[0] declares both slot keys (`{previous}` and `{name}`)"
                    ));
                }
                return Err(format!(
                    "{qualified}: `basalt_parallel` slot key is spelled twice"
                ));
            }
            slot_origin = Some(name.clone());
            slot_entry = Some((qualified, count));
            continue;
        }
        let flag = format!("--{name}");
        if crate::engine::policy::forbidden_basalt_server_flag(&flag).is_some() {
            dropped.push(qualified);
            continue;
        }
        match basalt_server_option(&name) {
            Some(BasaltServerOptionScope::ModelEntry) => continue,
            Some(BasaltServerOptionScope::Entry) => {
                notes.push(format!("{qualified} (server option has no row door)"));
                continue;
            }
            Some(BasaltServerOptionScope::ServerOnly) => {
                return Err(format!(
                    "{qualified}: a server option, set it under \"server\""
                ));
            }
            None => {}
        }
        if let Some(door) = basalt_arg_door(&name) {
            if args_entry.contains_key(&name) {
                return Err(format!(
                    "{qualified}: engine flag `--{name}` is spelled twice"
                ));
            }
            let words = basalt_door_words(door, &qualified, value)?;
            args_entry.insert(name, (qualified, words));
            continue;
        }
        notes.push(format!("{qualified} (no verified Basalt engine argv flag)"));
    }

    if let Some((_, count)) = slot_entry.or(slot_shared) {
        fields.push((lane.mapped_row("parallel").to_string(), count.to_string()));
    }
    if let Some(mode) = vision_entry.or(vision_shared) {
        fields.push((lane.mapped_row("vision").to_string(), mode));
    }
    sampling_shared.extend(sampling_entry);
    if !sampling_shared.is_empty() {
        let mut map = serde_json::Map::new();
        for (name, value) in sampling_shared {
            map.insert(name, value);
        }
        let json = serde_json::to_string(&serde_json::Value::Object(map))
            .map_err(|error| format!("{path}: cannot render `basalt_sampling`: {error}"))?;
        fields.push((lane.mapped_row("temperature").to_string(), json));
    }
    args_shared.extend(args_entry);
    let mut engine_words: Vec<String> = Vec::new();
    for (_, (qualified, words)) in args_shared {
        if words.is_empty() {
            notes.push(format!(
                "{qualified} (false switch emits no engine argument)"
            ));
        } else {
            engine_words.extend(words);
        }
    }
    if !engine_words.is_empty() {
        let value = engine_words.join(", ");
        crate::engine::basalt::check_engine_args_value("basalt", model, &value)
            .map_err(|error| format!("{path} refuses basalt_engine_args: {error}"))?;
        fields.push((lane.mapped_row("engine").to_string(), value));
    }

    dropped.sort();
    dropped.dedup();
    notes.sort();
    notes.dedup();
    Ok(ImportReport {
        fields,
        dropped,
        unmapped: notes,
        serve_model_absent,
        serve_model_source: "alias",
        dropped_note: DROPPED_NOTE_BASALT,
        conflict: None,
    })
}

/// The Basalt lane's guidance header: the migration command, the v2 model-entry
/// statement, the row-only copy-forward lines, and the stale-key rule.
fn basalt_header(config_path: &Path) -> String {
    format!(
        "# basalt template row rendered by `simpleharn import basalt {}`.\n\
         # The harness renders the v2 config's models[0] entry into the basalt_* keys\n\
         # below; the bind host and port, GPU placement, idle unload, fit max tokens\n\
         # and harness-owned server flags are harness-forced and never emitted.\n\
         # Copy the scheduling keys (`category`, `vram_gb`, `cost`, `load_timeout`,\n\
         # `launch_only_with_at_least_vram_free`, `min_turn`) and `name` from\n\
         # the row you are replacing; `model` is emitted from the config's\n\
         # `models[0].model` and replaced by `--apply`. `serve_model` rides the\n\
         # config `alias`, and when the config omits `alias` the row's own\n\
         # `serve_model` stays.\n\
         # Copy `basalt_python:`, `basalt_cwd:` and `basalt_exe:` from the row you\n\
         # are replacing; they are required row-only keys, never config fields, and\n\
         # `--apply` preserves them byte-verbatim. `model` names the .basalt weights\n\
         # file. Verified engine flags map to `basalt_engine_args:` as long options.\n\
         # `--apply` deletes stale basalt_* keys outside `basalt_python`, `basalt_cwd`,\n\
         # `basalt_exe`, `model` and `serve_model`.\n",
        config_path.display()
    )
}

/// Renders the row yaml for one Basalt v2 server config file (emit-only:
/// stdout bytes, nothing written anywhere).
///
/// # Arguments
///
/// * `config_path` - the Basalt v2 server config to read.
///
/// # Returns
///
/// The yaml text (with its guidance comments), or the refusal sentence naming
/// what made the file unusable as an import source.
///
/// # Errors
///
/// Unreadable file, invalid JSON, a v1/other-version config, a missing or
/// malformed models entry, an invalid typed leg, a foreign sampling option,
/// a forbidden or malformed engine flag, or a key with no verified door.
pub fn basalt_yaml(config_path: &Path) -> Result<String, String> {
    Ok(render_yaml(
        &basalt_header(config_path),
        &basalt_import(config_path)?,
    ))
}

/// The Maya vision conflict sentence printed beside an emitted overlay when the
/// unchanged L1 config still carries its own `vision` object.
const MAYA_VISION_CONFLICT: &str =
    "maya_vision conflicts with the config's own vision object: remove one; harness refuses silent precedence";

/// The Maya adapter refusal in its engine voice.
fn maya_refusal(error: crate::engine::maya::MayaRowError) -> String {
    error.into_engine_error().to_string()
}

/// The words the Maya overlay door accepts for `gpu`, in refusal voice; the
/// import validates config-side `vision.gpu` against the same word table and
/// never normalizes an unknown value silently to false.
const MAYA_VISION_GPU_WORDS: &str = "true, false, 1, 0, yes, no, on, off";

/// Reads config-side `vision.gpu`: absent defaults on, boolean true/false
/// carries its value, and a string must be one of the overlay GPU words
/// (trimmed, ASCII case-insensitive). Any other value refuses naming
/// `vision.gpu` and the accepted words.
fn maya_vision_gpu(
    model: &crate::model::ModelEntry,
    vision: &serde_json::Map<String, serde_json::Value>,
) -> Result<bool, String> {
    match vision.get("gpu") {
        None => Ok(true),
        Some(serde_json::Value::Bool(on)) => Ok(*on),
        Some(serde_json::Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Ok(true),
            "false" | "0" | "no" | "off" => Ok(false),
            _ => Err(maya_refusal(crate::engine::maya::MayaRowError::Bad {
                model: model.name.clone(),
                key: "vision.gpu".to_string(),
                reason: format!("must be one of {MAYA_VISION_GPU_WORDS}: {text}"),
            })),
        },
        Some(_) => Err(maya_refusal(crate::engine::maya::MayaRowError::Bad {
            model: model.name.clone(),
            key: "vision.gpu".to_string(),
            reason: format!("must be a boolean or one of {MAYA_VISION_GPU_WORDS}"),
        })),
    }
}

/// Reads the config's BOM/UTF-8/JSON/object preview. `validate_row` owns the
/// refusal voice for a bad config; the preview supplies the model id and vision
/// block only after that door accepts the file.
fn maya_config_preview(config_path: &Path) -> Option<serde_json::Map<String, serde_json::Value>> {
    let bytes = std::fs::read(config_path).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let text = text.trim_start_matches('\u{feff}');
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    value.as_object().cloned()
}

/// One probe row for the Maya adapter's config-side doors. The probe carries
/// existing harness paths only to pass the row-only key doors; it never becomes
/// emitted row data.
fn maya_probe_model(
    alias: &str,
    config_path: &Path,
    name: &str,
) -> Result<crate::model::ModelEntry, String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("cannot resolve the import probe executable: {error}"))?;
    let cwd = std::env::current_dir()
        .map_err(|error| format!("cannot resolve the import probe working directory: {error}"))?;
    let mut keys = BTreeMap::new();
    keys.insert("engine".to_string(), "maya".to_string());
    keys.insert("serve_model".to_string(), alias.to_string());
    keys.insert(
        "maya_python".to_string(),
        exe.to_string_lossy().into_owned(),
    );
    keys.insert("maya_cwd".to_string(), cwd.to_string_lossy().into_owned());
    keys.insert(
        "maya_config".to_string(),
        config_path.to_string_lossy().into_owned(),
    );
    keys.insert(
        "load_timeout".to_string(),
        crate::engine::maya::MAYA_MIN_LOAD_TIMEOUT_S.to_string(),
    );
    keys.insert("cost".to_string(), "greedy".to_string());
    crate::model::ModelEntry::from_flat(&keys, name).map_err(|error| error.to_string())
}

/// Derives the `maya_vision` overlay from the config-side object: the closed
/// key set in its contract order, config-side `gpu` validated against the
/// overlay word table (absent defaults on, boolean or accepted word maps to
/// `true`/`false`, unknown values refuse by name), and the adapter's own
/// overlay door judging the line.
fn maya_vision_line(
    model: &crate::model::ModelEntry,
    vision: &serde_json::Map<String, serde_json::Value>,
) -> Result<String, String> {
    let mut tokens = Vec::new();
    for key in ["exe", "mmproj", "model"] {
        let raw = vision
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| {
                maya_refusal(crate::engine::maya::MayaRowError::Bad {
                    model: model.name.clone(),
                    key: key.to_string(),
                    reason: "must be a non-empty string".to_string(),
                })
            })?;
        if raw.chars().any(char::is_whitespace) {
            return Err(maya_refusal(crate::engine::maya::MayaRowError::Bad {
                model: model.name.clone(),
                key: format!("maya_vision.{key}"),
                reason: format!(
                    "path contains whitespace and cannot ride the k=v overlay token dialect: {raw}"
                ),
            }));
        }
        tokens.push(format!("{key}={raw}"));
    }
    let on = maya_vision_gpu(model, vision)?;
    tokens.push(format!("gpu={on}"));
    let line = tokens.join(" ");
    crate::engine::maya::vision_overlay(model, &line).map_err(maya_refusal)?;
    Ok(line)
}

/// Reads one Maya L1 config into the shared [`ImportReport`] field list: the
/// config-side doors run through [`crate::engine::maya::validate_row`] on a
/// probe row without an overlay, the overlay dialect runs through
/// [`crate::engine::maya::vision_overlay`], and the config remains external.
fn maya_import(config_path: &Path) -> Result<ImportReport, String> {
    let preview = maya_config_preview(config_path);
    let file_stem = config_path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or("maya-config");
    let alias_hint = preview
        .as_ref()
        .and_then(|config| config.get("model_name"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let probe_alias = alias_hint.as_deref().unwrap_or(file_stem);
    let probe = maya_probe_model(probe_alias, config_path, probe_alias)?;
    crate::engine::maya::validate_row(&probe).map_err(maya_refusal)?;
    let config = match preview {
        Some(config) => config,
        None => maya_config_preview(config_path).ok_or_else(|| {
            format!(
                "engine `maya` rejected model `{file_stem}`: `maya_config`: must hold a readable JSON object"
            )
        })?,
    };
    let alias = config
        .get("model_name")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            maya_refusal(crate::engine::maya::MayaRowError::Bad {
                model: file_stem.to_string(),
                key: "model_name".to_string(),
                reason: "must be a non-empty string".to_string(),
            })
        })?
        .to_string();
    let mut fields: Vec<(String, String)> = vec![
        ("engine".to_string(), "maya".to_string()),
        ("serve_model".to_string(), alias.clone()),
        (
            "maya_config".to_string(),
            config_path.to_string_lossy().into_owned(),
        ),
        (
            "load_timeout".to_string(),
            crate::engine::maya::MAYA_MIN_LOAD_TIMEOUT_S.to_string(),
        ),
    ];
    let mut unmapped: Vec<String> = Vec::new();
    let conflict = if let Some(vision) = config.get("vision") {
        let vision_object = vision.as_object().ok_or_else(|| {
            maya_refusal(crate::engine::maya::MayaRowError::Bad {
                model: alias.clone(),
                key: "vision".to_string(),
                reason: "must be an object".to_string(),
            })
        })?;
        for key in vision_object.keys() {
            if !matches!(key.as_str(), "exe" | "mmproj" | "model" | "gpu") {
                unmapped.push(format!(
                    "vision.{key} (not in the maya_vision overlay closed set exe, mmproj, model, gpu)"
                ));
            }
        }
        let line = maya_vision_line(&probe, vision_object)?;
        fields.push(("maya_vision".to_string(), line));
        Some(MAYA_VISION_CONFLICT.to_string())
    } else {
        None
    };
    Ok(ImportReport {
        fields,
        dropped: Vec::new(),
        unmapped,
        serve_model_absent: false,
        serve_model_source: "model_name",
        dropped_note: DROPPED_NOTE_DEFAULT,
        conflict,
    })
}

/// The Maya lane's guidance header: the migration command, the external L1
/// statement, the row-only copy-forward lines, the timeout floor, and the
/// vision-conflict alternative.
fn maya_header(config_path: &Path) -> String {
    format!(
        "# maya template row rendered by `simpleharn import maya {}`.\n\
         # The harness keeps the operator's JSON config as the L1 input: it reads,\n\
         # validates, scrubs, and stages a copy at every load. Import never rewrites\n\
         # the config file. Copy the scheduling keys (`category`, `vram_gb`, `cost`,\n\
         # `load_timeout`, `launch_only_with_at_least_vram_free`, `min_turn`) and `name`\n\
         # from the row you are replacing; `serve_model` rides the config's `model_name`\n\
         # and must match it. Copy `maya_python:` and `maya_cwd:` from the row you are\n\
         # replacing; they are required row-only keys, never config fields, and `--apply`\n\
         # preserves them byte-verbatim. The config's `exe` is the native engine binary,\n\
         # not the Python interpreter. `load_timeout` is emitted at the 300 second floor;\n\
         # `--apply` keeps an existing valid value at or above 300 seconds and fills an\n\
         # absent, below-floor, or invalid value with the floor.\n\
         # A config `vision` block emits a `maya_vision` overlay and a named conflict:\n\
         # the config-side `vision` object and the row overlay are alternatives, so\n\
         # remove one before load.\n",
        config_path.display()
    )
}

/// Renders the row yaml for one Maya L1 config file (emit-only: stdout bytes,
/// nothing written anywhere, and the config file is never rewritten).
///
/// # Arguments
///
/// * `config_path` - the operator's absolute Maya JSON config to read.
///
/// # Returns
///
/// The yaml envelope text (with its guidance comments), or the refusal sentence
/// naming what made the config unusable as an import source.
///
/// # Errors
///
/// Unreadable or relative config, non-UTF-8 or non-JSON config, a non-object
/// config, a bad config-side door, an invalid overlay gpu or path token, or a
/// config vision object whose overlay cannot reproduce its paths.
pub fn maya_yaml(config_path: &Path) -> Result<String, String> {
    Ok(render_yaml(
        &maya_header(config_path),
        &maya_import(config_path)?,
    ))
}

/// Renders the shared stdout document: the lane's guidance header, the field
/// block (with the `serve_model` guidance line right after `engine` when the
/// profile cannot carry one), then the honesty notes. The `--apply` path never
/// calls this — its row carries bytes, not advice.
fn render_yaml(header: &str, import: &ImportReport) -> String {
    let mut out = String::new();
    out.push_str(header);
    for (key, value) in &import.fields {
        out.push_str(&format!("{key}: {value}\n"));
        if key == "engine" && import.serve_model_absent {
            out.push_str(&format!(
                "# not mapped: {} is absent - `serve_model` must come from the row\n",
                import.serve_model_source
            ));
        }
    }
    if !import.dropped.is_empty() {
        out.push_str(&format!(
            "# harness-owned, dropped ({}): {}\n",
            import.dropped_note,
            import.dropped.join(", ")
        ));
    }
    if let Some(conflict) = &import.conflict {
        out.push_str(&format!("# conflict: {conflict}\n"));
    }
    if !import.unmapped.is_empty() {
        out.push_str(&format!("# not mapped: {}\n", import.unmapped.join(", ")));
    }
    out
}

/// Renders the row yaml for one strata profile file (emit-only: stdout bytes,
/// nothing written anywhere).
///
/// # Arguments
///
/// * `profile_path` - the manual profile JSON to read (a BOM is ignored, the
///   same shape the engine itself tolerates).
///
/// # Returns
///
/// The yaml text (with its guidance comments), or the refusal sentence naming
/// what made the file unusable as an import source.
///
/// # Errors
///
/// Unreadable file, or JSON that is not a top-level object.
pub fn strata_yaml(profile_path: &Path) -> Result<String, String> {
    Ok(render_yaml(
        &strata_header(profile_path),
        &strata_import(profile_path)?,
    ))
}

/// Renders the row yaml for one xolotl profile file (emit-only: stdout bytes,
/// nothing written anywhere).
///
/// # Arguments
///
/// * `profile_path` - the manual profile JSON to read (a UTF-8 BOM is accepted,
///   the shape the shim tolerates).
///
/// # Returns
///
/// The yaml text (with its guidance comments), or the refusal sentence naming
/// what made the file unusable as an import source.
///
/// # Errors
///
/// Unreadable file, JSON that is not a top-level object, a missing or unusable
/// required key, a malformed vision block, or a `--vision` token in `args`
/// beside the vision block.
pub fn xolotl_yaml(profile_path: &Path) -> Result<String, String> {
    Ok(render_yaml(
        &xolotl_header(profile_path),
        &xolotl_import(profile_path)?,
    ))
}

/// Renders the row yaml for one flat llama launcher config file (emit-only:
/// stdout bytes, nothing written anywhere).
///
/// # Arguments
///
/// * `config_path` - the operator's flat YAML llama launcher config to read.
///
/// # Returns
///
/// The yaml text (with its guidance comments), or the refusal sentence naming
/// what made the file unusable as an import source.
///
/// # Errors
///
/// Unreadable file, a scan problem line (junk, duplicate or invalid key), a
/// blank `model:`, or a forbidden `extra_args` word refused by name.
pub fn llama_yaml(config_path: &Path) -> Result<String, String> {
    Ok(render_yaml(
        &llama_header(config_path),
        &llama_import(config_path)?,
    ))
}

/// What a successful [`apply_strata_row`] / [`apply_xolotl_row`] reports —
/// counts, a truth flag and a guidance note, never values: the row may hold
/// paths the operator keeps private, and the summary must be loggable beside
/// the profile's dropped key material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyOutcome {
    /// How many key lines the merge actually changed (appended or rewritten).
    /// A field re-emitted with the value the line already publishes is NOT
    /// counted: the write-back keeps such a line byte-verbatim, and a partial
    /// re-apply must not be reported as a full rewrite.
    pub changed: usize,
    /// How many stale lane-owned row keys (prefix-matched for strata and
    /// xolotl; the named typed key list for llama; including a legacy
    /// `*_config` line) the merge deleted.
    pub removed: usize,
    /// True when the profile declares no `model_name`, so the row's own
    /// `serve_model` was kept: surfaced as a summary note, never silently
    /// skipped. Only the strata lane can surface this flag.
    pub serve_model_absent: bool,
    /// True when the row already carried the block byte-for-byte: the commit
    /// short-circuited and nothing reached the disk.
    pub unchanged: bool,
    /// The profile setting that names the served id: `model_name` for the
    /// profile lanes, `alias` for Basalt.
    pub identity_key: &'static str,
}

impl std::fmt::Display for ApplyOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.unchanged {
            write!(f, "row already carries the imported block: nothing written")?;
        } else {
            write!(
                f,
                "merged {} {}, deleted {} stale {}",
                self.changed,
                if self.changed == 1 { "key" } else { "keys" },
                self.removed,
                if self.removed == 1 { "key" } else { "keys" }
            )?;
        }
        if self.serve_model_absent {
            if self.identity_key == "model_name" {
                write!(
                    f,
                    " \u{2014} note: profile declared no model_name; serve_model was not replaced"
                )?;
            } else {
                write!(
                    f,
                    " - note: profile declared no {}; serve_model was not replaced",
                    self.identity_key
                )?;
            }
        }
        Ok(())
    }
}

/// Merges the emitted template block into the live row file
/// (`simpleharn import strata <profile.json> --apply <row.yaml>`).
///
/// The merge contract:
///
/// - preserved byte-verbatim or in place: `name`, `model`, `category`,
///   `vram_gb`, `cost`, `load_timeout`, `launch_only_with_at_least_vram_free`,
///   `context`, `strata_python`, and every other unrelated line — comments,
///   blank lines, inline notes and key order included;
/// - replaced or added: `engine`, `serve_model` and every emitted `strata_*`
///   key, each rewritten in place when the row already carries it, appended in
///   field order when it does not;
/// - deleted: `strata_config` and every `strata_*` key the import no longer
///   emits (any `strata_config` line is gone only when the whole merge
///   validated — a refused merge deletes nothing);
/// - refused, with a named reason and no partial write: missing or unreadable
///   target, a target the scan reader would not publish (junk or duplicate
///   key), an empty target, a target that is not a strata row, and a value no
///   single yaml line could round-trip. No guessing.
///
/// The write goes through the write-back module's machine under its gate: one
/// temp + rename publish, revalidated after write, the original bytes restored
/// and forensically copied if the revalidation fails.
///
/// # Errors
///
/// The refusal sentence naming what refused the merge. On every refusal the
/// target's bytes are exactly what they were — the edits are computed in memory
/// and only a fully validated document is ever committed.
pub fn apply_strata_row(profile_path: &Path, row_path: &Path) -> Result<ApplyOutcome, String> {
    let import = strata_import(profile_path)?;
    apply_import(&STRATA_LANE, &import, row_path)
}

/// Merges the emitted xolotl template block into the live row file
/// (`simpleharn import xolotl <profile.json> --apply <row.yaml>`).
///
/// The merge contract:
///
/// - preserved byte-verbatim or in place: `name`, `model`, `category`,
///   `vram_gb`, `cost`, `load_timeout`, `min_turn`,
///   `launch_only_with_at_least_vram_free`, `xolotl_python`, `xolotl_launcher`,
///   `xolotl_profile_extra`, and every other unrelated line — comments, blank
///   lines, inline notes and key order included. `xolotl_profile_extra` is the
///   row passthrough JSON: the profile's non-forced fork extras are reported as
///   not mapped and are never auto-merged into it;
/// - replaced or added: `engine`, `serve_model` and every emitted `xolotl_*`
///   key, each rewritten in place when the row already carries it, appended in
///   field order when it does not;
/// - deleted: every stale `xolotl_*` key the import no longer emits outside the
///   preserve-list (a legacy `xolotl_config` line included; gone only when the
///   whole merge validated — a refused merge deletes nothing);
/// - refused, with a named reason and no partial write: missing or unreadable
///   target, a target the scan reader would not publish (junk or duplicate
///   key), an empty target, a target that is not an xolotl row, and a value no
///   single yaml line could round-trip. No guessing.
///
/// The write goes through the write-back module's machine under its gate: one
/// temp + rename publish, revalidated after write, the original bytes restored
/// and forensically copied if the revalidation fails.
///
/// # Errors
///
/// The refusal sentence naming what refused the merge. On every refusal the
/// target's bytes are exactly what they were — the edits are computed in memory
/// and only a fully validated document is ever committed.
pub fn apply_xolotl_row(profile_path: &Path, row_path: &Path) -> Result<ApplyOutcome, String> {
    let import = xolotl_import(profile_path)?;
    apply_import(&XOLOTL_LANE, &import, row_path)
}

/// Merges the emitted llama template block into the live row file
/// (`simpleharn import llama <config.yaml> --apply <row.yaml>`).
///
/// The merge contract:
///
/// - preserved byte-verbatim or in place: `category`, `vram_gb`, `cost`,
///   `load_timeout`, `launch_only_with_at_least_vram_free`, `cpu_offload`,
///   `llama_server_exe`, `name` and `model` when the config omits them, and
///   every other unrelated line — comments, blank lines, inline notes and key
///   order included;
/// - replaced or added: `engine`, `name`, `model`, and every emitted typed key,
///   each rewritten in place when the row already carries it, appended in field
///   order when it does not;
/// - deleted: every stale typed llama key named in `LLAMA_TYPED_KEYS` that
///   the config no longer emits (`cpu_offload` and `llama_server_exe` are
///   preserved; keys outside the named replace list are never collateral, and
///   a refused merge deletes nothing);
/// - refused, with a named reason and no partial write: missing or unreadable
///   source config or target, a source config the scan reader does not
///   publish, a blank `model:`, a forbidden `extra_args` word, a target the
///   scan reader would not publish (junk or duplicate key), an empty target, a
///   target that is not a llama row, and a value no single yaml line could
///   round-trip. No guessing.
///
/// The write goes through the write-back module's machine under its gate: one
/// temp + rename publish, revalidated after write, the original bytes restored
/// and forensically copied if the revalidation fails.
///
/// # Errors
///
/// The refusal sentence naming what refused the merge. On every refusal the
/// target's bytes are exactly what they were — the edits are computed in memory
/// and only a fully validated document is ever committed.
pub fn apply_llama_row(config_path: &Path, row_path: &Path) -> Result<ApplyOutcome, String> {
    let import = llama_import(config_path)?;
    apply_import(&LLAMA_LANE, &import, row_path)
}

/// Merges the emitted Basalt template block into the live row file
/// (`simpleharn import basalt <basalt_server_config.json> --apply <row.yaml>`).
///
/// The merge contract:
///
/// - preserved byte-verbatim or in place: `basalt_python`, `basalt_cwd`,
///   `basalt_exe`, `model` when the config omits it, `serve_model` when the
///   config omits `alias`, scheduling keys, and every unrelated line - comments,
///   blank lines, inline notes and key order included;
/// - replaced or added: `engine`, `model`, `serve_model`, and every emitted
///   `basalt_parallel`, `basalt_vision`, `basalt_sampling`, and
///   `basalt_engine_args` line, rewritten in place or appended in field order;
/// - deleted: every stale `basalt_*` key outside the preserve-list
///   (`basalt_python`, `basalt_cwd`, `basalt_exe`, `model`, `serve_model`); a
///   refused merge deletes nothing;
/// - refused, with a named reason and no partial write: missing or unreadable
///   source or target, a v1/other-version or malformed config, a forbidden or
///   malformed engine flag, a target the scan reader would not publish, an empty
///   target, a target that is not a Basalt row, and a value no single yaml line
///   could round-trip.
///
/// # Errors
///
/// The refusal sentence naming what refused the merge; on every refusal the
/// target's bytes remain exactly what they were.
pub fn apply_basalt_row(config_path: &Path, row_path: &Path) -> Result<ApplyOutcome, String> {
    let import = basalt_import(config_path)?;
    apply_import(&BASALT_LANE, &import, row_path)
}

/// Merges the emitted Maya envelope into the live row file
/// (`simpleharn import maya <config.json> --apply <row.yaml>`).
///
/// The merge contract:
///
/// - preserved byte-verbatim or in place: `maya_python`, `maya_cwd`, an
///   existing valid `load_timeout` of 300 seconds or more, scheduling keys,
///   and every unrelated line including comments, blank lines, inline notes,
///   and key order;
/// - replaced or added: `engine`, `serve_model`, `maya_config`, the emitted
///   `load_timeout` floor when the row lacks a valid value, and `maya_vision`
///   when the config carries a `vision` object;
/// - deleted: stale Maya-owned keys named in `MAYA_REPLACE_KEYS` that the
///   import does not emit (`maya_vision` when the config omits `vision`);
///   unknown keys outside that named list stay unrelated;
/// - refused, with a named reason and no partial write: unreadable or invalid
///   config, a bad Maya config-side door, a target the scan reader would not
///   publish, an empty target, or a target that is not a Maya row.
///
/// The config file at `config_path` is never opened for writing, staged, or
/// rewritten by this merge. The write goes through the write-back module's
/// gate: one temp and rename publish, revalidated after write.
///
/// # Errors
///
/// The refusal sentence naming what refused the merge. On every refusal the
/// target's bytes are exactly what they were.
pub fn apply_maya_row(config_path: &Path, row_path: &Path) -> Result<ApplyOutcome, String> {
    let import = maya_import(config_path)?;
    apply_import(&MAYA_LANE, &import, row_path)
}

/// Escapes ASCII control characters in a refusal script argument so the log
/// cannot carry raw newlines, ANSI escapes, or other controls.
fn sanitize_ninfer_script(script: &str) -> String {
    let mut out = String::with_capacity(script.len());
    for ch in script.chars() {
        if ch.is_ascii_control() {
            out.push_str(&format!("\\x{:02x}", ch as u32));
        } else {
            out.push(ch);
        }
    }
    out
}

/// Returns the engine migration sentence for the removed legacy ninfer autostart
/// launch path. Escapes ASCII control characters in `script`; normal paths stay
/// byte-identical to the engine sentence. Reads no script, touches no target
/// row, and emits no yaml.
pub fn ninfer_refusal(script: &str) -> String {
    crate::engine::ninfer::legacy_removed_sentence(&sanitize_ninfer_script(script))
}

/// The refusal-only `simpleharn import ninfer <legacy-script>` emit door.
///
/// The legacy launch path is removed, so this returns the migration sentence and
/// never opens the script path, emits no yaml, and touches no target row.
///
/// # Errors
///
/// Always returns the migration sentence naming `ninfer_autostart` and the
/// template-mode keys.
pub fn ninfer_yaml(script_path: &Path) -> Result<String, String> {
    Err(ninfer_refusal(&script_path.display().to_string()))
}

/// The refusal-only `simpleharn import ninfer <legacy-script> --apply <row.yaml>`
/// door. It never reads the script, emits no yaml, and never touches the target
/// row.
///
/// # Errors
///
/// Always returns the migration sentence naming `ninfer_autostart` and the
/// template-mode keys.
pub fn apply_ninfer_row(script_path: &Path, _row_path: &Path) -> Result<ApplyOutcome, String> {
    Err(ninfer_refusal(&script_path.display().to_string()))
}

/// Shared row merge used by every lane: `lane` names the target engine, the
/// preserved row keys and the stale-key rule; `import` carries the emitted
/// fields and the absent-`serve_model` flag.
fn apply_import(
    lane: &ImportLane,
    import: &ImportReport,
    row_path: &Path,
) -> Result<ApplyOutcome, String> {
    let target = row_path.display();
    // One writer at a time: the merge joins the write-back critical section so
    // it cannot race a harness flag edit against the same file.
    let _gate = writeback::acquire_write_gate();
    let original = match std::fs::read_to_string(row_path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "target row {target} does not exist: nothing to merge into"
            ));
        }
        Err(e) => return Err(format!("cannot read target row {target}: {e}")),
    };
    let (map, problems) = parse_flat_yaml(&original);
    if !problems.is_empty() {
        return Err(format!(
            "target row {target} is not a clean single row: {}",
            problems.join("; ")
        ));
    }
    if map.is_empty() {
        return Err(format!(
            "target row {target} holds no keys: nothing to merge into"
        ));
    }
    match map.get("engine").map(String::as_str) {
        Some(engine) if engine == lane.engine => {}
        Some(other) => {
            return Err(format!(
                "target row {target} is not a {} row: its engine is `{other}`",
                lane.engine
            ));
        }
        None => {
            return Err(format!(
                "target row {target} carries no `engine:` key: not a {} row",
                lane.engine
            ));
        }
    }
    let emitted: BTreeSet<&str> = import.fields.iter().map(|(key, _)| key.as_str()).collect();
    let load_timeout_kept = lane.load_timeout_floor.is_some_and(|floor| {
        map.get("load_timeout")
            .and_then(|raw| raw.trim().parse::<u64>().ok())
            .is_some_and(|seconds| seconds >= floor)
    });
    let mut text = original.clone();
    for (key, value) in &import.fields {
        if key == "load_timeout" && load_timeout_kept {
            continue;
        }
        text = writeback::set_key_in_text(&text, key, Some(value.as_str()))
            .map_err(|e| format!("cannot merge `{key}` into target row {target}: {e}"))?;
    }
    let mut removed = 0;
    for stale in map.keys() {
        let name = stale.as_str();
        let stale_owned = lane
            .stale_prefix
            .is_some_and(|prefix| name.starts_with(prefix))
            || lane.replace_keys.contains(&name);
        if stale_owned && !lane.preserve_keys.contains(&name) && !emitted.contains(&name) {
            text = writeback::set_key_in_text(&text, name, None).map_err(|e| {
                format!("cannot delete stale `{name}` from target row {target}: {e}")
            })?;
            removed += 1;
        }
    }
    writeback::commit_verified(row_path, &original, &text)
        .map_err(|e| format!("cannot apply to target row {target}: {e}"))?;
    // The honest count: a field whose emitted value is exactly the
    // value the row's line already publishes was kept byte-verbatim by the
    // write-back, so its line did not change and it is not counted.
    let changed = import
        .fields
        .iter()
        .filter(|(key, value)| {
            !(key == "load_timeout" && load_timeout_kept)
                && map.get(key.as_str()).map(String::as_str) != Some(value.as_str())
        })
        .count();
    Ok(ApplyOutcome {
        changed,
        removed,
        serve_model_absent: import.serve_model_absent,
        unchanged: text == original,
        identity_key: import.serve_model_source,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn temp_profile(tag: &str, body: &str) -> std::path::PathBuf {
        let path = crate::testutil::temp_dir("import").join(format!("{tag}.json"));
        std::fs::write(&path, body).expect("write fixture");
        path
    }

    #[test]
    fn a_manual_profile_imports_to_the_knobs_it_can_carries() {
        let profile = temp_profile(
            "full",
            r#"{
                "exe": "C:\\Strata\\engine\\strata.exe",
                "args": ["--pack", "D:\\Models\\pack", "--max-context", "262144", "--vision"],
                "cwd": "C:\\Strata",
                "tokenizer": "D:\\Models\\pack\\tokenizer",
                "model_name": "qwen3.8-flash-next-iq3_s",
                "log": "C:\\Strata\\strata-iq3_s.log",
                "lib_dirs": ["C:\\Strata\\.venv\\Lib\\x"],
                "port": 8003,
                "gpu": 0,
                "parallel": 1,
                "gpus_asked": true,
                "host": "0.0.0.0",
                 "env": {"STRATA_KVA": "0"},
                 "sampling": {"temperature": 1.0, "top_p": 0.95, "top_k": 20},
                 "uncensored": false,
                 "aliases": ["qwen-fast", "qwen-exact"],
                 "reasoning_budget_tokens": 32768,
                 "vision": {"exe": "C:\\Strata\\engine\\strata-vision.exe",
                           "mmproj": "D:\\Models\\mmproj.gguf",
                           "model": "D:\\Models\\m.gguf",
                           "gpu": true, "max_tokens": 1024}
            }"#,
        );
        let yaml = strata_yaml(&profile).expect("imports");
        assert!(
            yaml.contains("serve_model: qwen3.8-flash-next-iq3_s"),
            "{yaml}"
        );
        assert!(
            yaml.contains("strata_exe: C:\\Strata\\engine\\strata.exe"),
            "{yaml}"
        );
        assert!(
            yaml.contains("strata_args: --pack, D:\\Models\\pack, --max-context, 262144"),
            "the canonical line spells vision ONCE, in the block: {yaml}"
        );
        assert!(
            yaml.contains("strata_lib_dirs: C:\\Strata\\.venv\\Lib\\x"),
            "{yaml}"
        );
        assert!(yaml.contains("strata_env: STRATA_KVA=0"), "{yaml}");
        assert!(
            yaml.contains("strata_sampling: temperature=1.0 top_k=20 top_p=0.95"),
            "the sampling defaults ride the row in source type: {yaml}"
        );
        assert!(yaml.contains("strata_uncensored: false"), "{yaml}");
        assert!(
            yaml.contains("strata_aliases: qwen-fast, qwen-exact"),
            "{yaml}"
        );
        assert!(yaml.contains("strata_reasoning_budget: 32768"), "{yaml}");
        assert!(yaml.contains("strata_gpu: 0"), "{yaml}");
        assert!(yaml.contains("strata_parallel: 1"), "{yaml}");
        assert!(
            !yaml.contains("strata_gpus_asked"),
            "gpus_asked is launcher-only and must not become a row knob: {yaml}"
        );
        assert!(
            yaml.contains("gpus_asked (launcher-only; serve.server does not read it)"),
            "the launcher-only key is reported: {yaml}"
        );
        assert!(yaml.contains("strata_vision: exe=C:\\Strata\\engine\\strata-vision.exe mmproj=D:\\Models\\mmproj.gguf model=D:\\Models\\m.gguf gpu=true max_tokens=1024"), "{yaml}");
        assert!(
            yaml.contains("# harness-owned, dropped")
                && yaml.contains("host, port")
                && yaml.contains("log"),
            "policy fields are reported as dropped: {yaml}"
        );
        let _ = std::fs::remove_file(profile);
    }

    #[test]
    fn an_empty_args_token_is_refused_not_dropped_silently() {
        let profile = temp_profile(
            "empty-token",
            r#"{"exe": "C:\\e.exe", "args": ["--pack", " "], "tokenizer": "C:\\t"}"#,
        );
        let error = strata_yaml(&profile).expect_err("an empty token is not importable");
        assert!(error.contains("empty `args` token"), "{error}");
        let _ = std::fs::remove_file(profile);
    }

    #[test]
    fn a_non_string_alias_entry_is_refused_not_dropped_silently() {
        let profile = temp_profile(
            "aliases-non-string",
            r#"{"exe": "C:\\e.exe", "aliases": ["good", 7]}"#,
        );
        let error = strata_yaml(&profile).expect_err("a non-string alias is not importable");
        assert!(
            error.contains("`aliases` holds a non-string entry"),
            "{error}"
        );
        let _ = std::fs::remove_file(profile);
    }

    #[test]
    fn an_empty_alias_entry_is_refused_not_dropped_silently() {
        for (tag, body) in [
            ("aliases-empty", r#"{"exe": "C:\\e.exe", "aliases": [""]}"#),
            (
                "aliases-blank",
                r#"{"exe": "C:\\e.exe", "aliases": ["good", " "]}"#,
            ),
        ] {
            let profile = temp_profile(tag, body);
            let error = strata_yaml(&profile).expect_err("a blank alias entry must refuse");
            assert!(
                error
                    .contains("carries an empty `aliases` entry: fix the profile before importing"),
                "{body}: {error}"
            );
            let _ = std::fs::remove_file(profile);
        }
        let non_empty = temp_profile(
            "aliases-non-empty",
            r#"{"exe": "C:\\e.exe", "aliases": ["good", "qwen-fast"]}"#,
        );
        let yaml = strata_yaml(&non_empty).expect("a non-empty alias list imports");
        assert!(yaml.contains("strata_aliases: good, qwen-fast"), "{yaml}");
        let _ = std::fs::remove_file(non_empty);
        let empty = temp_profile(
            "aliases-empty-list",
            r#"{"exe": "C:\\e.exe", "aliases": []}"#,
        );
        let yaml = strata_yaml(&empty).expect("an empty alias list stays accepted");
        assert!(
            yaml.contains("strata_aliases: \n") && !yaml.contains("# not mapped: aliases"),
            "an empty alias list emits the unchanged blank line: {yaml}"
        );
        let _ = std::fs::remove_file(empty);
    }

    #[test]
    fn an_unmapped_key_is_reported_never_invented_into_a_knob() {
        let profile = temp_profile(
            "unmapped",
            r#"{"exe": "C:\\e.exe", "tokenizer": "C:\\t", "mystery": {"a": 1}}"#,
        );
        let yaml = strata_yaml(&profile).expect("imports");
        assert!(yaml.contains("# not mapped: mystery"), "{yaml}");
        let _ = std::fs::remove_file(profile);
    }

    /// Every MAPPED key whose JSON shape the renderer cannot
    /// carry is reported on the not-mapped line — the module promise is that
    /// the operator can merge the output blind, so a present-but-wrong-type
    /// key may never simply vanish.
    #[test]
    fn a_mapped_key_of_the_wrong_shape_is_reported_not_dropped() {
        let profile = temp_profile(
            "wrong-type",
            r#"{
                "exe": "C:\\e.exe",
                "model_name": 7,
                "cwd": 5,
                "lib_dirs": "C:\\x",
                "env": "STRATA_KVA=0",
                "gpu": "0",
                "parallel": 1.5,
                "gpus_asked": "yes",
                "sampling": 5,
                "aliases": 5,
                "reasoning_budget_tokens": "32768"
            }"#,
        );
        let yaml = strata_yaml(&profile).expect("imports");
        for key in [
            "model_name",
            "cwd",
            "lib_dirs",
            "env",
            "gpu",
            "parallel",
            "sampling",
            "aliases",
            "reasoning_budget_tokens",
        ] {
            assert!(
                yaml.contains(&format!("{key} (present, wrong type)")),
                "{key} must be reported, not dropped: {yaml}"
            );
        }
        assert!(
            !yaml.contains("strata_cwd")
                && !yaml.contains("strata_env")
                && !yaml.contains("strata_sampling")
                && !yaml.contains("strata_aliases")
                && !yaml.contains("strata_reasoning_budget"),
            "a key the renderer cannot carry never becomes a half-knob: {yaml}"
        );
        let _ = std::fs::remove_file(profile);
    }

    /// The worse-than-silent arm: a non-object `vision` that
    /// strips `--vision` from the args line AND renders no block switches
    /// vision off with nothing printed. The token must survive the import.
    #[test]
    fn a_vision_that_cannot_render_leaves_the_switch_in_the_args_line() {
        let profile = temp_profile(
            "vision-scalar",
            r#"{"exe": "C:\\e.exe", "args": ["--pack", "P", "--vision"], "vision": true}"#,
        );
        let yaml = strata_yaml(&profile).expect("imports");
        assert!(
            yaml.contains("strata_args: --pack, P, --vision"),
            "no block can carry the switch, so the data keeps it: {yaml}"
        );
        assert!(yaml.contains("vision (present, wrong type)"), "{yaml}");
        let _ = std::fs::remove_file(profile);
    }

    /// Server.py reads an absent `vision.gpu` as falsy, the
    /// renderer's token-absent default is true — the import must spell the
    /// false the engine ran, never leave the default to materialize a GPU.
    #[test]
    fn a_vision_block_without_gpu_imports_the_explicit_false_the_engine_ran() {
        let profile = temp_profile(
            "vision-nogpu",
            r#"{"exe": "C:\\e.exe", "vision": {"exe": "C:\\v.exe", "mmproj": "M", "model": "D"}}"#,
        );
        let yaml = strata_yaml(&profile).expect("imports");
        assert!(
            yaml.contains("strata_vision: exe=C:\\v.exe mmproj=M model=D gpu=false"),
            "an absent gpu must import as the explicit false: {yaml}"
        );
        assert!(
            !yaml.contains("vision."),
            "the contract-carrying block must leave nothing not mapped: {yaml}"
        );
        let _ = std::fs::remove_file(profile);
    }

    /// `exe` is required, and each unusable shape meets its own
    /// true refusal — "declares no exe" must not misname a present value.
    #[test]
    fn an_unusable_exe_is_refused_under_its_own_true_name() {
        for (body, needle) in [
            (r#"{"exe": "C:\\e.exe"}"#, "nothing to render"), // control: not this door
            (r#"{"exe": 5}"#, "not a string"),
            (r#"{"exe": " "}"#, "empty"),
            (r#"{"tokenizer": "C:\\t"}"#, "declares no `exe`"),
        ] {
            let profile = temp_profile("exe-shape", body);
            let outcome = strata_yaml(&profile);
            if body.contains("C:\\\\e.exe") {
                assert!(outcome.is_ok(), "control row must import");
            } else {
                let error = outcome.expect_err("an unusable exe must refuse");
                assert!(error.contains(needle), "{body}: {error}");
            }
            let _ = std::fs::remove_file(profile);
        }
    }

    /// `threads` and `min_tokens`
    /// are tokens now — a live profile's `vision.threads` imports faithful —
    /// while a nested key the server contract does not carry, and a nested
    /// number of the wrong shape, are still reported one level down.
    #[test]
    fn a_nested_vision_key_without_a_knob_is_named_one_level_down() {
        let profile = temp_profile(
            "vision-nested",
            r#"{
                "exe": "C:\\e.exe",
                "vision": {"exe": "C:\\v.exe", "mmproj": "M", "model": "D",
                           "gpu": false, "max_tokens": 300, "min_tokens": 4,
                           "threads": "16", "quality": 2,
                           "aliases": ["nested"], "reasoning_budget_tokens": 5}
            }"#,
        );
        let yaml = strata_yaml(&profile).expect("imports");
        assert!(
            yaml.contains("strata_vision: exe=C:\\v.exe mmproj=M model=D gpu=false max_tokens=300 min_tokens=4"),
            "{yaml}"
        );
        assert!(
            yaml.contains("vision.threads (present, wrong type)"),
            "a nested number spelled as text is reported, not dropped: {yaml}"
        );
        assert!(
            yaml.contains("vision.quality")
                && yaml.contains("vision.aliases")
                && yaml.contains("vision.reasoning_budget_tokens"),
            "a nested key the server contract lacks must be named: {yaml}"
        );
        assert!(
            !yaml.contains("strata_aliases:") && !yaml.contains("strata_reasoning_budget:"),
            "a nested key must never become a guessed row key: {yaml}"
        );
        let _ = std::fs::remove_file(profile);
    }

    /// The full-shape profile every apply test imports: it carries every mapped
    /// key plus harness-owned `log`/`port`/`host`, so one merge exercises the
    /// whole field list.
    const FULL_PROFILE: &str = r#"{
        "exe": "C:\\Strata\\engine\\strata.exe",
        "args": ["--pack", "D:\\Models\\pack", "--max-context", "262144", "--vision"],
        "cwd": "C:\\Strata",
        "tokenizer": "D:\\Models\\pack\\tokenizer",
        "model_name": "qwen3.8-flash-next-iq3_s",
        "log": "C:\\Strata\\strata-iq3_s.log",
        "lib_dirs": ["C:\\Strata\\.venv\\Lib\\x"],
        "port": 8003,
        "gpu": 0,
        "parallel": 1,
        "gpus_asked": true,
        "host": "0.0.0.0",
        "env": {"STRATA_KVA": "0"},
        "sampling": {"temperature": 1.0, "top_p": 0.95, "top_k": 20},
        "uncensored": false,
        "vision": {"exe": "C:\\Strata\\engine\\strata-vision.exe",
                   "mmproj": "D:\\Models\\mmproj.gguf",
                   "model": "D:\\Models\\m.gguf",
                   "gpu": true, "max_tokens": 1024}
    }"#;

    fn write_fixture(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, body).expect("write fixture");
        path
    }

    fn dir_entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("read dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn publish_residues(dir: &Path) -> Vec<String> {
        dir_entries(dir)
            .into_iter()
            .filter(|name| name.ends_with(".sh.tmp") || name.ends_with(".bak"))
            .collect()
    }

    /// The non-goals pin: without `--apply` the command is still emit-only —
    /// stdout bytes only, the directory holds nothing but the profile.
    #[test]
    fn the_emit_only_command_writes_nothing() {
        let dir = crate::testutil::temp_dir("import-emit-only");
        let profile = write_fixture(&dir, "profile.json", FULL_PROFILE);
        let yaml = strata_yaml(&profile).expect("imports");
        assert!(
            yaml.contains("serve_model: qwen3.8-flash-next-iq3_s"),
            "{yaml}"
        );
        assert_eq!(
            dir_entries(&dir),
            vec!["profile.json".to_string()],
            "emit-only created a file next to the profile"
        );
    }

    /// The acceptance core: the merge replaces the strata-owned keys and
    /// `serve_model`, deletes `strata_config` and the stale knob, preserves the
    /// scheduling keys, `strata_python`, comments, the blank line and the key
    /// order, and a second apply is a byte fixed point that never reaches disk.
    #[test]
    fn apply_merges_the_block_into_the_live_row_and_keeps_the_operators_bytes() {
        let dir = crate::testutil::temp_dir("import-apply");
        let profile = write_fixture(&dir, "profile.json", FULL_PROFILE);
        let row = write_fixture(
            &dir,
            "row.yaml",
            "# operator header note\n\
             name: qwen3.8-flash-next-iq3_s\n\
             model: D:/Models/pack/qwen3.gguf\n\
             engine: strata # rendered from the row\n\
             category: WORK\n\
             vram_gb: 24.0\n\
             cost: greedy\n\
             load_timeout: 900\n\
             launch_only_with_at_least_vram_free: 26.0\n\
             context: 262144 # long ctx\n\
             serve_model: old-name\n\
             \n\
             strata_python: C:/Strata/.venv/Scripts/python.exe\n\
             strata_config: C:/Strata/manual.json\n\
             strata_exe: C:/Strata/old/strata.exe\n\
             strata_retired_knob: 7\n",
        );
        let outcome = apply_strata_row(&profile, &row).expect("applies");
        assert!(!outcome.unchanged);
        assert_eq!(outcome.changed, 12, "{outcome:?}");
        assert!(!outcome.serve_model_absent, "{outcome:?}");
        assert!(
            !outcome.to_string().contains("serve_model was not replaced"),
            "a profile that declares model_name gets no note: {outcome}"
        );
        assert_eq!(
            outcome.removed, 2,
            "strata_config and the retired knob are the only deletions: {outcome:?}"
        );
        let text = std::fs::read_to_string(&row).expect("read back");
        assert!(
            text.starts_with("# operator header note\n"),
            "header lost: {text}"
        );
        assert!(
            text.contains("engine: strata # rendered from the row"),
            "an identical-value key keeps its inline note byte-verbatim: {text}"
        );
        assert!(
            text.contains("serve_model: qwen3.8-flash-next-iq3_s"),
            "{text}"
        );
        assert_eq!(
            text.matches("serve_model:").count(),
            1,
            "replaced in place, never appended beside: {text}"
        );
        assert!(!text.contains("old-name"), "the old value survived: {text}");
        assert!(
            text.contains("strata_exe: C:\\Strata\\engine\\strata.exe"),
            "{text}"
        );
        assert_eq!(
            text.matches("strata_exe:").count(),
            1,
            "the old exe line was rewritten in place: {text}"
        );
        assert!(!text.contains("old/strata"), "the old exe survived: {text}");
        for kept in [
            "name: qwen3.8-flash-next-iq3_s",
            "model: D:/Models/pack/qwen3.gguf",
            "category: WORK",
            "vram_gb: 24.0",
            "cost: greedy",
            "load_timeout: 900",
            "launch_only_with_at_least_vram_free: 26.0",
            "context: 262144 # long ctx",
            "strata_python: C:/Strata/.venv/Scripts/python.exe",
        ] {
            assert!(text.contains(kept), "preserved key lost: `{kept}`: {text}");
        }
        for gone in ["strata_config", "strata_retired_knob"] {
            assert!(!text.contains(gone), "{gone} must be deleted: {text}");
        }
        assert!(
            text.contains("\n\nstrata_python"),
            "the operator's blank line survived the deletions: {text:?}"
        );
        for added in [
            "strata_args: --pack, D:\\Models\\pack, --max-context, 262144",
            "strata_cwd: C:\\Strata",
            "strata_tokenizer: D:\\Models\\pack\\tokenizer",
            "strata_lib_dirs: C:\\Strata\\.venv\\Lib\\x",
            "strata_env: STRATA_KVA=0",
            "strata_gpu: 0",
            "strata_parallel: 1",
            "strata_uncensored: false",
            "strata_sampling: temperature=1.0 top_k=20 top_p=0.95",
            "strata_vision: exe=C:\\Strata\\engine\\strata-vision.exe",
        ] {
            assert!(
                text.contains(added),
                "emitted key not merged: `{added}`: {text}"
            );
        }
        let tail: Vec<usize> = ["strata_vision:", "strata_sampling:", "strata_uncensored:"]
            .iter()
            .map(|key| text.find(key).expect("appended key present"))
            .collect();
        assert!(
            tail.windows(2).all(|pair| pair[0] < pair[1]),
            "appended keys ride the field order: {text}"
        );
        let (map, problems) = parse_flat_yaml(&text);
        assert!(
            problems.is_empty(),
            "the merged row must rescan clean: {problems:?}"
        );
        assert_eq!(map.get("category").map(String::as_str), Some("WORK"));
        assert_eq!(
            map.get("serve_model").map(String::as_str),
            Some("qwen3.8-flash-next-iq3_s")
        );
        // The merge is a fixed point: a second apply writes no byte, no temp,
        // and no incident copy.
        let again = apply_strata_row(&profile, &row).expect("re-apply");
        assert!(again.unchanged, "the second apply must report a no-op");
        assert_eq!(
            again.changed, 0,
            "a no-op re-apply must not claim any merged key"
        );
        assert_eq!(
            std::fs::read_to_string(&row).expect("read back"),
            text,
            "the re-apply churned the row"
        );
        assert!(
            publish_residues(&dir).is_empty(),
            "clean applies leave no temp and no .bak"
        );
    }

    /// Every refusal names its reason and its target, and the target's bytes
    /// never change — a refused merge deletes and writes nothing, not even a
    /// temp or an incident copy.
    #[test]
    fn a_refused_target_keeps_its_bytes_exactly() {
        let dir = crate::testutil::temp_dir("import-apply-refuse");
        let profile = write_fixture(&dir, "profile.json", FULL_PROFILE);
        for (name, body, needle) in [
            (
                "dup.yaml",
                "name: q\nengine: strata\ncontext: 1\ncontext: 2\n",
                "duplicate key `context`",
            ),
            (
                "junk.yaml",
                "name: q\nthis is not a row line\nengine: strata\n",
                "not a `key: value`",
            ),
            (
                "other-engine.yaml",
                "name: q\nengine: llama\n",
                "not a strata row: its engine is `llama`",
            ),
            (
                "no-engine.yaml",
                "name: q\ncategory: WORK\n",
                "carries no `engine:` key",
            ),
            ("empty.yaml", "# only a comment, no keys\n", "holds no keys"),
        ] {
            let row = write_fixture(&dir, name, body);
            let error = apply_strata_row(&profile, &row).expect_err("{name} must refuse");
            assert!(error.contains(needle), "{name}: {error}");
            assert!(
                error.contains(name),
                "the reason must name the target: {error}"
            );
            assert_eq!(
                std::fs::read_to_string(&row).expect("read back"),
                body,
                "{name} bytes changed"
            );
        }
        // A missing target is its own named door, not a bare io code.
        let missing = dir.join("never-written.yaml");
        let error = apply_strata_row(&profile, &missing).expect_err("a missing target must refuse");
        assert!(error.contains("does not exist"), "{error}");
        assert!(error.contains("never-written.yaml"), "{error}");
        // An unreadable target (a directory wearing the row's name) is named too.
        let wedged = dir.join("wedged.yaml");
        std::fs::create_dir(&wedged).expect("dir as row");
        let error =
            apply_strata_row(&profile, &wedged).expect_err("an unreadable target must refuse");
        assert!(error.contains("cannot read target row"), "{error}");
        assert!(
            publish_residues(&dir).is_empty(),
            "a refusal creates no temp and no incident copy"
        );
    }

    /// The atomic-publish failure door, driven through the write-back module's
    /// own seam: the rename commits, the post-write validation is poisoned, and
    /// the restore must put the original bytes back exactly while the refusal
    /// names the failure.
    #[test]
    fn a_failed_publish_leaves_the_original_bytes_unchanged() {
        let dir = crate::testutil::temp_dir("import-apply-fail");
        let profile = write_fixture(&dir, "profile.json", FULL_PROFILE);
        let body = "# header\nname: q\nengine: strata\n";
        let row = write_fixture(&dir, "row.yaml", body);
        writeback::arm_post_write_corrupt(&row, false);
        let error =
            apply_strata_row(&profile, &row).expect_err("the armed seam must fail the publish");
        assert!(error.contains("post-write validation failed"), "{error}");
        assert!(
            error.contains("row.yaml"),
            "the reason must name the target: {error}"
        );
        assert_eq!(
            std::fs::read_to_string(&row).expect("read back"),
            body,
            "the restore must leave the original bytes exactly"
        );
        let temps: Vec<String> = dir_entries(&dir)
            .into_iter()
            .filter(|name| name.ends_with(".sh.tmp"))
            .collect();
        assert!(temps.is_empty(), "no temp survives the failure: {temps:?}");
    }

    /// The 15[9] posture through the new door: a profile's `key` value is a
    /// harness-forced secret-shaped field — emit reports it as dropped by NAME,
    /// apply never lets its VALUE reach the row, the summary, or stdout.
    #[test]
    fn the_import_never_carries_key_material_into_the_row_or_the_summary() {
        let dir = crate::testutil::temp_dir("import-apply-secret");
        let profile = write_fixture(
            &dir,
            "profile.json",
            r#"{"exe": "C:\\e.exe", "model_name": "m", "key": "sk-secret-value", "port": 8003}"#,
        );
        let row = write_fixture(&dir, "row.yaml", "name: m\nengine: strata\n");
        let yaml = strata_yaml(&profile).expect("imports");
        assert!(
            yaml.contains("harness-owned, dropped") && yaml.contains("key"),
            "the forced key must be reported dropped by name: {yaml}"
        );
        let outcome = apply_strata_row(&profile, &row).expect("applies");
        let text = std::fs::read_to_string(&row).expect("read back");
        for (where_, haystack) in [
            ("stdout yaml", yaml.as_str()),
            ("merged row", text.as_str()),
            ("summary", outcome.to_string().as_str()),
        ] {
            assert!(
                !haystack.contains("sk-secret-value"),
                "key material leaked into {where_}"
            );
        }
        assert!(
            !text.contains("8003"),
            "the harness-assigned port is no row key: {text}"
        );
    }

    /// A mapped string key that is PRESENT but blank meets the same
    /// door as an empty `exe` — refused under its own name, never merged as an
    /// empty knob. An absent optional key is NOT this door (the fixed-point
    /// profile applies without `cwd`/`tokenizer` happily).
    #[test]
    fn a_present_but_blank_mapped_string_is_refused_not_merged() {
        let dir = crate::testutil::temp_dir("import-apply-blank");
        let profile_path = dir.join("profile.json");
        let row = write_fixture(
            &dir,
            "row.yaml",
            "# keep\nname: m\nengine: strata\nserve_model: keep-me\n",
        );
        let before = std::fs::read_to_string(&row).expect("row");
        for (key, json) in [
            ("model_name", r#"{"exe": "C:\\e.exe", "model_name": " "}"#),
            ("cwd", r#"{"exe": "C:\\e.exe", "cwd": ""}"#),
            ("tokenizer", r#"{"exe": "C:\\e.exe", "tokenizer": "   "}"#),
        ] {
            std::fs::write(&profile_path, json).expect("profile");
            let error = apply_strata_row(&profile_path, &row)
                .expect_err("a present-but-blank key must refuse");
            assert!(
                error.contains(&format!("declares an empty `{key}`")),
                "{key}: {error}"
            );
            assert_eq!(
                std::fs::read_to_string(&row).expect("row"),
                before,
                "the {key} refusal must leave the row bytes unchanged"
            );
            // The refusal is also true of emit-only: the door is the import,
            // not the apply.
            let error = strata_yaml(&profile_path).expect_err("emit meets the same door");
            assert!(
                error.contains(&format!("declares an empty `{key}`")),
                "{key}: {error}"
            );
        }
        assert!(
            publish_residues(&dir).is_empty(),
            "a blank-key refusal creates no residues"
        );
    }

    /// A profile that declares no `model_name` must say so on the
    /// apply path — the flag rides the outcome and the summary names it —
    /// because the row keeps its own `serve_model` and silence reads like a
    /// replacement.
    #[test]
    fn the_summary_notes_a_profile_without_model_name() {
        let dir = crate::testutil::temp_dir("import-apply-noname");
        let profile = write_fixture(&dir, "profile.json", r#"{"exe": "C:\\e.exe"}"#);
        let row = write_fixture(
            &dir,
            "row.yaml",
            "name: m\nengine: strata\nserve_model: the rows own\n",
        );
        let outcome = apply_strata_row(&profile, &row).expect("applies");
        assert!(outcome.serve_model_absent, "{outcome:?}");
        let summary = outcome.to_string();
        assert!(
            summary.contains("profile declared no model_name; serve_model was not replaced"),
            "the summary must state the kept key: {summary}"
        );
        let text = std::fs::read_to_string(&row).expect("read back");
        assert!(
            text.contains("serve_model: the rows own"),
            "the row keeps its own serve_model: {text}"
        );
    }

    /// A partial re-apply counts only the lines that actually moved.
    /// The old shape reported the emitted field count, so a one-knob re-apply
    /// claimed a full rewrite; and an `engine: strata` line beside a strata row
    /// is kept byte-verbatim, so it is not counted either.
    #[test]
    fn a_partial_reapply_counts_only_the_keys_that_actually_changed() {
        let dir = crate::testutil::temp_dir("import-apply-count");
        let profile = write_fixture(
            &dir,
            "profile.json",
            r#"{"exe": "C:\\e.exe", "model_name": "m", "gpu": 0}"#,
        );
        let row = write_fixture(&dir, "row.yaml", "name: m\nengine: strata\n");
        let first = apply_strata_row(&profile, &row).expect("first applies");
        assert_eq!(
            first.changed, 3,
            "serve_model, exe and gpu land; the row already reads engine: strata: {first:?}"
        );
        let moved = write_fixture(
            &dir,
            "profile-moved.json",
            r#"{"exe": "C:\\e.exe", "model_name": "m", "gpu": 1}"#,
        );
        let second = apply_strata_row(&moved, &row).expect("second applies");
        assert_eq!(
            second.changed, 1,
            "only strata_gpu moved on the re-apply: {second:?}"
        );
        assert!(!second.unchanged);
        let summary = second.to_string();
        assert!(
            summary.contains("merged 1 key"),
            "the singular count reads true: {summary}"
        );
    }

    const ENGINE_KNOBS_MANIFEST: &str = include_str!("../docs/reference/ENGINE_KNOBS.md");

    fn manifest_section(manifest: &str, heading: &str) -> String {
        let target = format!("## {heading}");
        let start = manifest
            .lines()
            .position(|line| line.trim() == target)
            .unwrap_or_else(|| panic!("ENGINE_KNOBS.md has no `{target}` section"));
        let section: Vec<&str> = manifest
            .lines()
            .skip(start + 1)
            .take_while(|line| !line.starts_with("## "))
            .collect();
        section.join("\n")
    }

    fn manifest_strata_typed(section: &str) -> Result<BTreeMap<String, String>, String> {
        let mut typed = BTreeMap::new();
        for line in section.lines() {
            if !line.starts_with('|') {
                continue;
            }
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            if cells.len() < 4 {
                continue;
            }
            let key_cell = cells[1];
            if key_cell.is_empty() || key_cell == "Key/flag" || key_cell.starts_with('-') {
                continue;
            }
            if cells[2].to_lowercase() != "typed" {
                continue;
            }
            if key_cell.contains("other non-forced profile keys") {
                continue;
            }
            let keys: Vec<String> = key_cell
                .split(',')
                .map(|key| key.trim().trim_matches('`').to_string())
                .collect();
            let row_token = cells[3]
                .split('`')
                .skip(1)
                .step_by(2)
                .find(|token| token.ends_with(':'))
                .ok_or_else(|| format!("typed manifest row `{key_cell}` has no row key"))?;
            let row_key = row_token.trim_end_matches(':');
            if let Some(prefix) = row_key.strip_suffix('*') {
                for key in keys {
                    let row_key = format!("{prefix}{key}");
                    typed.insert(key, row_key);
                }
            } else if let [key] = keys.as_slice() {
                typed.insert(key.clone(), row_key.to_string());
            } else {
                return Err(format!(
                    "typed manifest row `{key_cell}` names one row key for {} profile keys",
                    keys.len()
                ));
            }
        }
        Ok(typed)
    }

    fn strata_mapper_drift(
        entries: &[KnobMap],
        manifest: &str,
        policy_knobs: &[&str],
    ) -> Vec<String> {
        let mut errors = Vec::new();
        let section = manifest_section(manifest, "strata");
        let fork_note = manifest_section(manifest, "Fork note");
        let typed = match manifest_strata_typed(&section) {
            Ok(typed) => typed,
            Err(error) => return vec![error],
        };
        for entry in entries {
            if entry.profile_key == "model_name" {
                if entry.row_key != "serve_model" {
                    errors.push(format!(
                        "row identity mapping `model_name` targets `{}`, not `serve_model`",
                        entry.row_key
                    ));
                }
                continue;
            }
            if !policy_knobs.contains(&entry.row_key) {
                errors.push(format!(
                    "mapper target `{}` is not in the strata policy knob table",
                    entry.row_key
                ));
            }
            if let Some(target) = typed.get(entry.profile_key) {
                if target.as_str() != entry.row_key {
                    errors.push(format!(
                        "manifest maps `{}` to `{target}`, mapper targets `{}`",
                        entry.profile_key, entry.row_key
                    ));
                }
            } else {
                let expected = format!("strata_{}", entry.profile_key);
                if entry.row_key != expected.as_str() {
                    errors.push(format!(
                        "mapper maps fork key `{}` to `{}`, manifest declares `{expected}`",
                        entry.profile_key, entry.row_key
                    ));
                }
                let declared = section.contains(&format!("`{}`", entry.profile_key))
                    && section.contains(&format!("`{expected}`"))
                    || fork_note.contains(&format!("`{}`", entry.profile_key))
                        && fork_note.contains(&format!("`{expected}`"));
                if !declared {
                    errors.push(format!(
                        "manifest does not declare fork knob `{}` -> `{expected}`",
                        entry.profile_key
                    ));
                }
            }
        }
        for (profile_key, target) in &typed {
            if !entries.iter().any(|entry| {
                entry.profile_key == profile_key.as_str() && entry.row_key == target.as_str()
            }) {
                errors.push(format!(
                    "manifest typed `{profile_key}` -> `{target}` has no matching mapper entry"
                ));
            }
        }
        for &knob in policy_knobs {
            if matches!(
                knob,
                "strata_config" | "strata_python" | "strata_profile_extra"
            ) {
                continue;
            }
            if !entries.iter().any(|entry| entry.row_key == knob) {
                errors.push(format!("policy knob `{knob}` has no mapper target"));
            }
        }
        errors
    }

    /// The mapper table is parity-pinned to the policy knob table and the
    /// checked-in manifest, the same way the knob gate reads them.
    #[test]
    fn the_strata_mapper_matches_the_policy_knobs_and_manifest() {
        let policy = crate::engine::policy::engine_policy("strata").expect("strata policy row");
        let errors = strata_mapper_drift(STRATA_LANE.mapped, ENGINE_KNOBS_MANIFEST, policy.knobs);
        assert!(errors.is_empty(), "mapper drift: {errors:#?}");
    }

    /// Falsifier: a changed mapper target, a dropped mapper entry, a removed
    /// policy knob, a changed or removed manifest typed target, or a missing or
    /// wrong mapping for `aliases`/`reasoning_budget_tokens` makes the parity
    /// check name the drift. The injection mutates local slices and manifest
    /// strings only; the pinned output captures stay green because the
    /// production lane is unchanged.
    #[test]
    fn an_injected_mapper_drift_fails_the_parity_check() {
        let policy = crate::engine::policy::engine_policy("strata").expect("strata policy row");
        let mut drifted = STRATA_LANE.mapped.to_vec();
        drifted[0].row_key = "strata_drifted";
        let errors = strata_mapper_drift(&drifted, ENGINE_KNOBS_MANIFEST, policy.knobs);
        assert!(
            errors.iter().any(|error| error.contains("strata_drifted")),
            "a changed mapper target must fail parity: {errors:#?}"
        );
        let mut drifted = STRATA_LANE.mapped.to_vec();
        drifted.retain(|entry| entry.profile_key != "sampling");
        let errors = strata_mapper_drift(&drifted, ENGINE_KNOBS_MANIFEST, policy.knobs);
        assert!(
            errors.iter().any(|error| error.contains("sampling")),
            "a dropped mapper entry must fail parity: {errors:#?}"
        );
        let without_exe: Vec<&str> = policy
            .knobs
            .iter()
            .copied()
            .filter(|knob| *knob != "strata_exe")
            .collect();
        let errors = strata_mapper_drift(STRATA_LANE.mapped, ENGINE_KNOBS_MANIFEST, &without_exe);
        assert!(
            errors.iter().any(|error| error.contains("strata_exe")),
            "a policy knob missing from the table must fail parity: {errors:#?}"
        );
        let manifest = ENGINE_KNOBS_MANIFEST.replace("`strata_sampling:`", "`strata_sampled:`");
        let errors = strata_mapper_drift(STRATA_LANE.mapped, &manifest, policy.knobs);
        assert!(
            errors.iter().any(|error| error.contains(
                "manifest maps `sampling` to `strata_sampled`, mapper targets `strata_sampling`"
            )),
            "a changed manifest target must fail parity: {errors:#?}"
        );
        let manifest =
            ENGINE_KNOBS_MANIFEST.replace("| `sampling` | typed | `strata_sampling:` |\n", "");
        let errors = strata_mapper_drift(STRATA_LANE.mapped, &manifest, policy.knobs);
        assert!(
            errors.iter().any(|error| error.contains("`sampling`")),
            "a removed manifest typed row must fail parity: {errors:#?}"
        );
        for (profile_key, target) in [
            ("aliases", "strata_aliases"),
            ("reasoning_budget_tokens", "strata_reasoning_budget"),
        ] {
            let manifest =
                ENGINE_KNOBS_MANIFEST.replace(&format!("`{target}:`"), "`strata_renamed:`");
            let errors = strata_mapper_drift(STRATA_LANE.mapped, &manifest, policy.knobs);
            assert!(
                errors
                    .iter()
                    .any(|error| error.contains(profile_key) && error.contains(target)),
                "manifest drift on `{profile_key}` must fail parity: {errors:#?}"
            );
            let without_target: Vec<&str> = policy
                .knobs
                .iter()
                .copied()
                .filter(|knob| *knob != target)
                .collect();
            let errors =
                strata_mapper_drift(STRATA_LANE.mapped, ENGINE_KNOBS_MANIFEST, &without_target);
            assert!(
                errors.iter().any(|error| error.contains(target)),
                "policy drift on `{target}` must fail parity: {errors:#?}"
            );
            let mut missing = STRATA_LANE.mapped.to_vec();
            missing.retain(|entry| entry.profile_key != profile_key);
            let errors = strata_mapper_drift(&missing, ENGINE_KNOBS_MANIFEST, policy.knobs);
            assert!(
                errors.iter().any(|error| error.contains(profile_key)),
                "a missing mapper entry for `{profile_key}` must fail parity: {errors:#?}"
            );
            assert!(
                errors.iter().any(|error| error.contains(target)),
                "a missing mapper entry for `{profile_key}` must leave `{target}` uncovered: \
                 {errors:#?}"
            );
            let mut wrong = STRATA_LANE.mapped.to_vec();
            for entry in &mut wrong {
                if entry.profile_key == profile_key {
                    entry.row_key = "strata_wrong";
                }
            }
            let errors = strata_mapper_drift(&wrong, ENGINE_KNOBS_MANIFEST, policy.knobs);
            assert!(
                errors.iter().any(|error| error.contains(profile_key)),
                "a wrong mapper target for `{profile_key}` must fail parity: {errors:#?}"
            );
            assert!(
                errors.iter().any(|error| error.contains("strata_wrong")),
                "a wrong mapper target for `{profile_key}` must be named: {errors:#?}"
            );
        }
    }

    /// Golden emit/apply round-trip for the two typed row knobs the strata
    /// profile extension maps: a profile carrying `aliases` and
    /// `reasoning_budget_tokens` emits both row keys, merges them into a live
    /// row, and a second apply is a byte fixed point.
    #[test]
    fn the_extended_golden_profile_round_trips_both_typed_keys() {
        let dir = crate::testutil::temp_dir("import-extended-golden");
        let profile = write_fixture(
            &dir,
            "profile.json",
            r#"{
                "exe": "C:\\Strata\\engine\\strata.exe",
                "model_name": "qwen3.8-flash-next-iq3_s",
                "aliases": ["qwen-fast", "qwen-exact"],
                "reasoning_budget_tokens": 32768
            }"#,
        );
        let yaml = strata_yaml(&profile).expect("imports");
        assert!(
            yaml.contains("strata_aliases: qwen-fast, qwen-exact"),
            "{yaml}"
        );
        assert!(yaml.contains("strata_reasoning_budget: 32768"), "{yaml}");
        assert!(
            !yaml.contains("# not mapped:"),
            "both mapped keys leave no unmapped note: {yaml}"
        );
        let row = write_fixture(
            &dir,
            "row.yaml",
            "name: qwen3.8-flash-next-iq3_s\nengine: strata\n",
        );
        let outcome = apply_strata_row(&profile, &row).expect("applies");
        assert!(!outcome.unchanged);
        let text = std::fs::read_to_string(&row).expect("read back");
        for carried in [
            "strata_aliases: qwen-fast, qwen-exact",
            "strata_reasoning_budget: 32768",
        ] {
            assert!(
                text.contains(carried),
                "emitted key not merged: `{carried}`: {text}"
            );
        }
        let (map, problems) = parse_flat_yaml(&text);
        assert!(
            problems.is_empty(),
            "the merged row must rescan clean: {problems:?}"
        );
        assert_eq!(
            map.get("strata_aliases").map(String::as_str),
            Some("qwen-fast, qwen-exact")
        );
        assert_eq!(
            map.get("strata_reasoning_budget").map(String::as_str),
            Some("32768")
        );
        let again = apply_strata_row(&profile, &row).expect("re-apply");
        assert!(again.unchanged, "the second apply must report a no-op");
        assert_eq!(
            again.changed, 0,
            "a no-op re-apply must not claim any merged key"
        );
    }

    #[test]
    fn launcher_only_notes_keep_the_strata_wording_and_a_uniform_fallback() {
        assert_eq!(
            launcher_only_note("gpus_asked"),
            "gpus_asked (launcher-only; serve.server does not read it)"
        );
        assert_eq!(
            launcher_only_note("setup_only"),
            "setup_only (launcher-only; the serve path does not read it)"
        );
    }

    const PINNED_EMIT_HEADER: &str = "# strata template row rendered by `simpleharn import strata {profile}` (ruling 2026-11-02).\n\
         # The harness now RENDERS this profile from the row: the strata_* keys below are\n\
         # the whole engine config. Copy the scheduling keys (`category`, `vram_gb`,\n\
         # `cost`, `load_timeout`, `launch_only_with_at_least_vram_free`, `context`)\n\
         # and `name`/`model` from the row you are replacing; `serve_model` rides the\n\
         # `model_name` the profile already declares. If the old row carried\n\
         # `strata_python:`, copy that line too \u{2014} the interpreter is a row key, never a\n\
         # profile field.\n";

    const PINNED_EMIT_BODY: &str = r#"engine: strata
serve_model: qwen3.8-flash-next-iq3_s
strata_exe: C:\Strata\engine\strata.exe
strata_args: --pack, D:\Models\pack, --max-context, 262144
strata_cwd: C:\Strata
strata_tokenizer: D:\Models\pack\tokenizer
strata_lib_dirs: C:\Strata\.venv\Lib\x
strata_env: STRATA_KVA=0
strata_gpu: 0
strata_parallel: 1
strata_vision: exe=C:\Strata\engine\strata-vision.exe mmproj=D:\Models\mmproj.gguf model=D:\Models\m.gguf gpu=true max_tokens=1024
strata_sampling: temperature=1.0 top_k=20 top_p=0.95
strata_uncensored: false
# harness-owned, dropped (bind, port, key and log home are harness-forced): host, port, log
# not mapped: gpus_asked (launcher-only; serve.server does not read it)
"#;

    const PINNED_APPLY_ROW_INPUT: &str = r#"# operator header note
name: qwen3.8-flash-next-iq3_s
model: D:/Models/pack/qwen3.gguf
engine: strata # rendered from the row
category: WORK
vram_gb: 24.0
cost: greedy
load_timeout: 900
launch_only_with_at_least_vram_free: 26.0
context: 262144 # long ctx
serve_model: old-name

strata_python: C:/Strata/.venv/Scripts/python.exe
strata_config: C:/Strata/manual.json
strata_exe: C:/Strata/old/strata.exe
strata_retired_knob: 7
"#;

    const PINNED_APPLIED_ROW: &str = r#"# operator header note
name: qwen3.8-flash-next-iq3_s
model: D:/Models/pack/qwen3.gguf
engine: strata # rendered from the row
category: WORK
vram_gb: 24.0
cost: greedy
load_timeout: 900
launch_only_with_at_least_vram_free: 26.0
context: 262144 # long ctx
serve_model: qwen3.8-flash-next-iq3_s

strata_python: C:/Strata/.venv/Scripts/python.exe
strata_exe: C:\Strata\engine\strata.exe
strata_args: --pack, D:\Models\pack, --max-context, 262144
strata_cwd: C:\Strata
strata_tokenizer: D:\Models\pack\tokenizer
strata_lib_dirs: C:\Strata\.venv\Lib\x
strata_env: STRATA_KVA=0
strata_gpu: 0
strata_parallel: 1
strata_vision: exe=C:\Strata\engine\strata-vision.exe mmproj=D:\Models\mmproj.gguf model=D:\Models\m.gguf gpu=true max_tokens=1024
strata_sampling: temperature=1.0 top_k=20 top_p=0.95
strata_uncensored: false
"#;

    #[test]
    fn the_strata_emit_keeps_the_pinned_byte_capture() {
        let dir = crate::testutil::temp_dir("import-emit-pinned");
        let profile = write_fixture(&dir, "profile.json", FULL_PROFILE);
        let mut expected = PINNED_EMIT_HEADER.replace("{profile}", &profile.display().to_string());
        expected.push_str(PINNED_EMIT_BODY);
        let yaml = strata_yaml(&profile).expect("imports");
        assert_eq!(
            yaml, expected,
            "the strata emit bytes drifted from the pinned capture"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_strata_apply_keeps_the_pinned_byte_capture() {
        let dir = crate::testutil::temp_dir("import-apply-pinned");
        let profile = write_fixture(&dir, "profile.json", FULL_PROFILE);
        let row = write_fixture(&dir, "row.yaml", PINNED_APPLY_ROW_INPUT);
        let outcome = apply_strata_row(&profile, &row).expect("applies");
        assert_eq!(outcome.to_string(), "merged 12 keys, deleted 2 stale keys");
        assert!(!outcome.unchanged);
        assert_eq!(outcome.changed, 12);
        assert_eq!(outcome.removed, 2);
        assert_eq!(
            std::fs::read_to_string(&row).expect("read back"),
            PINNED_APPLIED_ROW,
            "the strata apply bytes drifted from the pinned capture"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    const XOLOTL_FULL_PROFILE: &str = r#"{
        "_comment": "Scrubbed Windows xolotl profile fixture",
        "exe": "C:\\Xolotl\\build-win\\ds41_generate.exe",
        "args": ["-m", "D:\\Models\\dsv41\\V41-GSQ.gguf", "--backend", "cuda",
                 "--experts", "gpu", "--ctx", "262144", "--kv-q8"],
        "env": {"GGML_NO_BACKTRACE": "1", "STRATA_PRESTAGE_GIB": "1.5"},
        "lib_dirs": ["C:\\Xolotl\\libs\\cuda"],
        "cwd": "C:\\Xolotl",
        "tokenizer": "D:\\Models\\dsv41\\tokenizer",
        "model_name": "deepseek-v4.1-flash-xolotl",
        "log": "D:\\Models\\xolotl.log",
        "port": 8150,
        "host": "127.0.0.1",
        "key": "scrub-key-value",
        "api_key": "scrub-api-key-value",
        "gpu": 0,
        "parallel": 4,
        "sampling": {"temperature": 1, "top_p": 0.95},
        "reasoning_budget_tokens": 32768,
        "aliases": ["deepseek-v4.1-flash-xolotl-exact"],
        "uncensored": false,
        "gpus_asked": true,
        "vision": {
            "exe": "C:\\Xolotl\\build-win\\ds41_vision.exe",
            "python": "C:\\Xolotl\\.venv\\Scripts\\python.exe",
            "mmproj": "D:\\Models\\dsv41\\mmproj.gguf",
            "model": "D:\\Models\\dsv41\\vision.gguf",
            "reference_dir": "D:\\Models\\dsv41\\ref",
            "weights": "D:\\Models\\dsv41\\vision-weights.safetensors",
            "dtype": "bf16",
            "device": "cpu",
            "offload": false,
            "tf32": false,
            "warmup_tokens": 1024,
            "threads": 8,
            "max_tokens": 300,
            "min_tokens": 1
        }
    }"#;

    fn xolotl_refusal(tag: &str, body: &str) -> String {
        let profile = temp_profile(tag, body);
        let error = xolotl_yaml(&profile).expect_err("the xolotl import must refuse");
        let _ = std::fs::remove_file(profile);
        error
    }

    #[test]
    fn the_xolotl_profile_maps_typed_row_keys_drops_harness_fields_and_reports_unmapped() {
        let dir = crate::testutil::temp_dir("import-xolotl-representative");
        let profile = write_fixture(&dir, "profile.json", XOLOTL_FULL_PROFILE);
        let yaml = xolotl_yaml(&profile).expect("imports");
        assert!(
            yaml.starts_with("# xolotl template row rendered by `simpleharn import xolotl "),
            "{yaml}"
        );
        assert!(
            yaml.contains("`xolotl_python:` or `xolotl_launcher:`"),
            "the xolotl header must carry the row-only copy-forward lines: {yaml}"
        );
        assert!(
            yaml.contains("`xolotl_profile_extra:`") && yaml.contains("does not auto-merge"),
            "the xolotl header must carry the passthrough copy-forward line: {yaml}"
        );
        assert!(
            yaml.contains("`min_turn`"),
            "the xolotl header scheduling copy-forward list must name min_turn: {yaml}"
        );
        assert!(
            !yaml.contains("context"),
            "the xolotl header must not copy the llama-only context line: {yaml}"
        );
        for expected in [
            "engine: xolotl",
            "serve_model: deepseek-v4.1-flash-xolotl",
            r"xolotl_exe: C:\Xolotl\build-win\ds41_generate.exe",
            r"xolotl_args: -m, D:\Models\dsv41\V41-GSQ.gguf, --backend, cuda, --experts, gpu, --ctx, 262144, --kv-q8",
            r"xolotl_cwd: C:\Xolotl",
            r"xolotl_tokenizer: D:\Models\dsv41\tokenizer",
            r"xolotl_lib_dirs: C:\Xolotl\libs\cuda",
            "xolotl_env: GGML_NO_BACKTRACE=1 STRATA_PRESTAGE_GIB=1.5",
            "xolotl_gpu: 0",
            "xolotl_parallel: 4",
            r"xolotl_vision: exe=C:\Xolotl\build-win\ds41_vision.exe python=C:\Xolotl\.venv\Scripts\python.exe mmproj=D:\Models\dsv41\mmproj.gguf model=D:\Models\dsv41\vision.gguf reference_dir=D:\Models\dsv41\ref weights=D:\Models\dsv41\vision-weights.safetensors dtype=bf16 device=cpu offload=false tf32=false warmup_tokens=1024 threads=8 max_tokens=300 min_tokens=1 gpu=false",
            "xolotl_sampling: temperature=1 top_p=0.95",
            "xolotl_aliases: deepseek-v4.1-flash-xolotl-exact",
            "xolotl_reasoning_budget: 32768",
        ] {
            assert!(
                yaml.contains(&format!("{expected}\n")),
                "typed output line missing `{expected}`: {yaml}"
            );
        }
        assert!(
            yaml.contains(
                "# harness-owned, dropped (bind, port, key and log home are harness-forced): host, port, key, api_key, log"
            ),
            "every harness-owned key is reported dropped by name: {yaml}"
        );
        assert!(
            yaml.contains("# not mapped: _comment, gpus_asked, uncensored"),
            "unmapped keys are reported honestly: {yaml}"
        );
        for absent in [
            "xolotl_gpus_asked",
            "xolotl_uncensored",
            "8150",
            "127.0.0.1",
            "xolotl.log",
            "scrub-key-value",
            "scrub-api-key-value",
            "--vision",
        ] {
            assert!(
                !yaml.contains(absent),
                "`{absent}` must never be emitted or leaked: {yaml}"
            );
        }
        assert!(
            yaml.lines()
                .all(|line| !line.starts_with("xolotl_profile_extra:")),
            "the header guidance must not invent an xolotl_profile_extra row field: {yaml}"
        );
        assert!(
            dir_entries(&dir).eq(&["profile.json".to_string()]),
            "emit-only writes nothing next to the profile"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn xolotl_missing_or_malformed_profile_and_required_keys_refuse_by_name() {
        for (tag, body, needle) in [
            ("xolotl-empty-profile", "", "is not a JSON object profile"),
            (
                "xolotl-truncated",
                r#"{"exe": "C:\\Xolotl\\x.exe"#,
                "is not a JSON object profile",
            ),
            ("xolotl-array", "[]", "is not a JSON object profile"),
            ("xolotl-scalar", "5", "is not a JSON object profile"),
            (
                "xolotl-no-exe",
                r#"{"model_name": "m"}"#,
                "declares no `exe`: nothing to render",
            ),
            (
                "xolotl-exe-type",
                r#"{"exe": 5, "model_name": "m"}"#,
                "declares an `exe` that is not a string",
            ),
            (
                "xolotl-exe-empty",
                r#"{"exe": " ", "model_name": "m"}"#,
                "declares an empty `exe`: nothing to render",
            ),
            (
                "xolotl-no-model",
                r#"{"exe": "C:\\Xolotl\\x.exe"}"#,
                "declares no `model_name`: nothing to render",
            ),
            (
                "xolotl-model-type",
                r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": 7}"#,
                "declares a `model_name` that is not a string",
            ),
            (
                "xolotl-model-empty",
                r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": " "}"#,
                "declares an empty `model_name`: fix the profile before importing",
            ),
        ] {
            let error = xolotl_refusal(tag, body);
            assert!(error.contains(needle), "{tag}: {error}");
        }
        let dir = crate::testutil::temp_dir("import-xolotl-missing-profile");
        let missing = dir.join("absent.json");
        let error = xolotl_yaml(&missing).expect_err("a missing profile must refuse");
        assert!(
            error.contains("cannot read") && error.contains("absent.json"),
            "{error}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn xolotl_malformed_values_refuse_under_their_own_names() {
        for (tag, body, needle) in [
            (
                "xolotl-args-non-string",
                r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": "m", "args": ["--pack", 7]}"#,
                "`args` holds a token that is not a string",
            ),
            (
                "xolotl-args-empty-token",
                r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": "m", "args": ["--pack", " " ]}"#,
                "carries an empty `args` token",
            ),
            (
                "xolotl-lib-dirs-non-string",
                r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": "m", "lib_dirs": ["C:\\\\ok", 7]}"#,
                "`lib_dirs` holds a non-string entry",
            ),
            (
                "xolotl-env-non-string",
                r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": "m", "env": {"STRATA_KVA": 7}}"#,
                "`env` holds a non-string value",
            ),
            (
                "xolotl-sampling-non-number",
                r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": "m", "sampling": {"temperature": "warm"}}"#,
                "`sampling` value for `temperature` is neither number nor bool",
            ),
            (
                "xolotl-aliases-non-string",
                r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": "m", "aliases": ["good", 7]}"#,
                "`aliases` holds a non-string entry",
            ),
            (
                "xolotl-aliases-empty",
                r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": "m", "aliases": [" "]}"#,
                "carries an empty `aliases` entry",
            ),
        ] {
            let error = xolotl_refusal(tag, body);
            assert!(error.contains(needle), "{tag}: {error}");
        }
    }

    #[test]
    fn xolotl_mapped_values_of_the_wrong_shape_are_reported_not_dropped() {
        let profile = temp_profile(
            "xolotl-wrong-type",
            r#"{
                "exe": "C:\\Xolotl\\x.exe",
                "model_name": "m",
                "cwd": 5,
                "tokenizer": 5,
                "lib_dirs": "C:\\x",
                "env": "STRATA_KVA=0",
                "gpu": "0",
                "parallel": "4",
                "sampling": 5,
                "aliases": 5,
                "reasoning_budget_tokens": "32768",
                "vision": true
            }"#,
        );
        let yaml = xolotl_yaml(&profile).expect("wrong optional shapes are reported");
        for key in [
            "cwd",
            "tokenizer",
            "lib_dirs",
            "env",
            "gpu",
            "parallel",
            "sampling",
            "aliases",
            "reasoning_budget_tokens",
            "vision",
        ] {
            assert!(
                yaml.contains(&format!("{key} (present, wrong type)")),
                "{key} must be reported, not dropped: {yaml}"
            );
        }
        for absent in [
            "xolotl_cwd:",
            "xolotl_tokenizer:",
            "xolotl_lib_dirs:",
            "xolotl_env:",
            "xolotl_gpu:",
            "xolotl_parallel:",
            "xolotl_sampling:",
            "xolotl_aliases:",
            "xolotl_reasoning_budget:",
            "xolotl_vision:",
        ] {
            assert!(
                !yaml.contains(absent),
                "a wrong-shape key never becomes a half-knob `{absent}`: {yaml}"
            );
        }
        let _ = std::fs::remove_file(profile);
    }

    #[test]
    fn xolotl_vision_maps_the_fork_key_set_and_reports_unknown_nested_keys() {
        let profile = temp_profile(
            "xolotl-vision-fork",
            r#"{
                "exe": "C:\\Xolotl\\x.exe",
                "model_name": "m",
                "vision": {
                    "exe": "C:\\Xolotl\\v.exe",
                    "python": "C:\\Xolotl\\.venv\\python.exe",
                    "mmproj": "D:\\Models\\mm.gguf",
                    "model": "D:\\Models\\vision.gguf",
                    "reference_dir": "D:\\Models\\ref",
                    "weights": "D:\\Models\\weights.safetensors",
                    "dtype": "bf16",
                    "device": "cuda",
                    "offload": true,
                    "tf32": false,
                    "warmup_tokens": 4096,
                    "threads": 8,
                    "max_tokens": 1024,
                    "min_tokens": 1,
                    "gpu": true,
                    "quality": 2
                }
            }"#,
        );
        let yaml = xolotl_yaml(&profile).expect("imports");
        assert!(
            yaml.contains(
                r"xolotl_vision: exe=C:\Xolotl\v.exe python=C:\Xolotl\.venv\python.exe mmproj=D:\Models\mm.gguf model=D:\Models\vision.gguf reference_dir=D:\Models\ref weights=D:\Models\weights.safetensors dtype=bf16 device=cuda offload=true tf32=false warmup_tokens=4096 threads=8 max_tokens=1024 min_tokens=1 gpu=true"
            ),
            "the full fork vision key set must map: {yaml}"
        );
        assert!(
            yaml.contains("# not mapped: vision.quality"),
            "an unknown nested vision key is reported: {yaml}"
        );
        assert!(
            !yaml.contains("--vision"),
            "the xolotl_vision row owns the switch; the emit spells no args token: {yaml}"
        );
        let _ = std::fs::remove_file(profile);
    }

    #[test]
    fn xolotl_vision_reports_malformed_optional_values_by_name() {
        let profile = temp_profile(
            "xolotl-vision-malformed-optional",
            r#"{
                "exe": "C:\\Xolotl\\x.exe",
                "model_name": "m",
                "vision": {
                    "exe": "C:\\Xolotl\\v.exe",
                    "mmproj": "M",
                    "model": "D",
                    "python": 7,
                    "reference_dir": 5,
                    "weights": true,
                    "dtype": 5,
                    "device": false,
                    "offload": "yes",
                    "tf32": 1,
                    "warmup_tokens": "1024",
                    "threads": "8",
                    "max_tokens": -1,
                    "min_tokens": 1.5,
                    "gpu": false
                }
            }"#,
        );
        let yaml = xolotl_yaml(&profile).expect("malformed optional keys are reported");
        assert!(
            yaml.contains(r"xolotl_vision: exe=C:\Xolotl\v.exe mmproj=M model=D gpu=false"),
            "only the valid trio and gpu token render: {yaml}"
        );
        for key in [
            "python",
            "reference_dir",
            "weights",
            "dtype",
            "device",
            "offload",
            "tf32",
            "warmup_tokens",
            "threads",
            "max_tokens",
            "min_tokens",
        ] {
            assert!(
                yaml.contains(&format!("vision.{key} (present, wrong type)")),
                "malformed `vision.{key}` must be reported by name: {yaml}"
            );
        }
        let _ = std::fs::remove_file(profile);
    }

    #[test]
    fn xolotl_vision_without_gpu_imports_the_explicit_false_the_shim_ran() {
        let profile = temp_profile(
            "xolotl-vision-nogpu",
            r#"{
                "exe": "C:\\Xolotl\\x.exe",
                "model_name": "m",
                "vision": {"exe": "C:\\Xolotl\\v.exe", "mmproj": "M", "model": "D"}
            }"#,
        );
        let yaml = xolotl_yaml(&profile).expect("imports");
        assert!(
            yaml.contains(r"xolotl_vision: exe=C:\Xolotl\v.exe mmproj=M model=D gpu=false"),
            "an absent gpu must import as the explicit false: {yaml}"
        );
        assert!(
            !yaml.contains("vision."),
            "the contract-carrying block must leave nothing not mapped: {yaml}"
        );
        let _ = std::fs::remove_file(profile);
    }

    #[test]
    fn xolotl_vision_refuses_a_missing_trio_and_a_non_boolean_gpu() {
        for (tag, vision, needle) in [
            (
                "xolotl-vision-no-exe",
                r#"{"mmproj": "M", "model": "D", "gpu": true}"#,
                "vision block lacks `exe`",
            ),
            (
                "xolotl-vision-no-mmproj",
                r#"{"exe": "C:\\Xolotl\\v.exe", "model": "D", "gpu": true}"#,
                "vision block lacks `mmproj`",
            ),
            (
                "xolotl-vision-no-model",
                r#"{"exe": "C:\\Xolotl\\v.exe", "mmproj": "M", "gpu": true}"#,
                "vision block lacks `model`",
            ),
            (
                "xolotl-vision-exe-type",
                r#"{"exe": 7, "mmproj": "M", "model": "D", "gpu": true}"#,
                "vision block lacks `exe`",
            ),
            ("xolotl-vision-empty", "{}", "vision block lacks `exe`"),
            (
                "xolotl-vision-gpu-string",
                r#"{"exe": "C:\\Xolotl\\v.exe", "mmproj": "M", "model": "D", "gpu": "true"}"#,
                "vision `gpu` must be a boolean",
            ),
            (
                "xolotl-vision-gpu-number",
                r#"{"exe": "C:\\Xolotl\\v.exe", "mmproj": "M", "model": "D", "gpu": 1}"#,
                "vision `gpu` must be a boolean",
            ),
        ] {
            let body =
                format!(r#"{{"exe": "C:\\Xolotl\\x.exe", "model_name": "m", "vision": {vision}}}"#);
            let error = xolotl_refusal(tag, &body);
            assert!(error.contains(needle), "{tag}: {error}");
        }
    }

    #[test]
    fn xolotl_non_object_vision_keeps_the_switch_in_args() {
        let profile = temp_profile(
            "xolotl-vision-scalar",
            r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": "m",
                "args": ["--pack", "P", "--vision"], "vision": true}"#,
        );
        let yaml = xolotl_yaml(&profile).expect("imports");
        assert!(
            yaml.contains("xolotl_args: --pack, P, --vision"),
            "no block can carry the switch, so the args keep it: {yaml}"
        );
        assert!(
            yaml.contains("vision (present, wrong type)") && !yaml.contains("xolotl_vision:"),
            "the scalar vision is reported without becoming a block: {yaml}"
        );
        let _ = std::fs::remove_file(profile);
    }

    #[test]
    fn xolotl_vision_conflicts_with_a_duplicate_switch_and_no_block_keeps_it() {
        let profile = temp_profile(
            "xolotl-no-block-vision-token",
            r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": "m",
                "args": ["--pack", "P", "--vision"]}"#,
        );
        let yaml = xolotl_yaml(&profile).expect("no block, so the token stays in args");
        assert!(
            yaml.contains("xolotl_args: --pack, P, --vision"),
            "without a block the --vision token stays in xolotl_args: {yaml}"
        );
        assert!(
            !yaml.contains("xolotl_vision:") && !yaml.contains("# not mapped: args"),
            "nothing invents a vision block: {yaml}"
        );
        let _ = std::fs::remove_file(profile);
        for (tag, token) in [
            ("xolotl-conflict-vision", "--vision"),
            ("xolotl-conflict-vision-off", "--vision=off"),
            ("xolotl-conflict-prefix", "--vis"),
            ("xolotl-conflict-group", "--pack --vision"),
        ] {
            let body = format!(
                r#"{{"exe": "C:\\Xolotl\\x.exe", "model_name": "m",
                     "args": ["{token}"],
                     "vision": {{"exe": "C:\\Xolotl\\v.exe", "mmproj": "M", "model": "D"}}}}"#
            );
            let error = xolotl_refusal(tag, &body);
            assert!(
                error.contains("`xolotl_vision` already appends `--vision`")
                    && error.contains("drop the token from `args`")
                    && error.contains("--vision"),
                "{tag}: a duplicate switch beside the block must refuse by name: {error}"
            );
        }
    }

    #[test]
    fn xolotl_import_accepts_a_utf8_bom_profile() {
        let body = "\u{feff}{\"exe\": \"C:\\\\Xolotl\\\\x.exe\", \"model_name\": \"m\", \
                    \"vision\": {\"exe\": \"C:\\\\Xolotl\\\\v.exe\", \"mmproj\": \"D:\\\\Models\\\\m.gguf\", \
                    \"model\": \"D:\\\\Models\\\\v.gguf\"}}";
        let profile = temp_profile("xolotl-bom", body);
        let yaml = xolotl_yaml(&profile).expect("a UTF-8 BOM profile is accepted");
        assert!(
            yaml.contains(r"xolotl_exe: C:\Xolotl\x.exe")
                && yaml.contains("xolotl_vision: exe=C:\\Xolotl\\v.exe mmproj=D:\\Models\\m.gguf model=D:\\Models\\v.gguf gpu=false"),
            "a BOM profile maps the same as a plain profile: {yaml}"
        );
        let _ = std::fs::remove_file(profile);
    }

    #[test]
    fn xolotl_import_never_carries_key_material_into_the_row_or_the_summary() {
        let dir = crate::testutil::temp_dir("import-xolotl-secret");
        let profile = write_fixture(
            &dir,
            "profile.json",
            r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": "m", "key": "sk-secret-value",
                "api_key": "sk-api-secret", "host": "0.0.0.0", "port": 8003,
                "log": "D:\\Models\\secret.log"}"#,
        );
        let row = write_fixture(&dir, "row.yaml", "name: m\nengine: xolotl\n");
        let yaml = xolotl_yaml(&profile).expect("imports");
        assert!(
            yaml.contains("harness-owned, dropped")
                && yaml.contains("host, port, key, api_key, log"),
            "every forced key is reported dropped by name: {yaml}"
        );
        let outcome = apply_xolotl_row(&profile, &row).expect("applies");
        let text = std::fs::read_to_string(&row).expect("read back");
        for (where_, haystack) in [
            ("stdout yaml", yaml.as_str()),
            ("merged row", text.as_str()),
            ("summary", outcome.to_string().as_str()),
        ] {
            for secret in [
                "sk-secret-value",
                "sk-api-secret",
                "secret.log",
                "0.0.0.0",
                "8003",
            ] {
                assert!(
                    !haystack.contains(secret),
                    "`{secret}` leaked into {where_}"
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn xolotl_apply_merges_and_preserves_row_only_keys_and_operator_bytes() {
        let dir = crate::testutil::temp_dir("import-xolotl-apply");
        let profile = write_fixture(&dir, "profile.json", XOLOTL_FULL_PROFILE);
        let row = write_fixture(
            &dir,
            "row.yaml",
            "# operator header note\n\
             name: deepseek-v4.1-flash-xolotl\n\
             model: D:/Models/dsv41/V41-GSQ.gguf\n\
             engine: xolotl # rendered from the row\n\
             category: WORK\n\
             vram_gb: 67.0\n\
             cost: greedy\n\
             load_timeout: 900\n\
             launch_only_with_at_least_vram_free: 67\n\
             min_turn: 900\n\
             context: 262144 # llama-only inert\n\
             serve_model: old-name\n\
             \n\
             xolotl_python: C:/Xolotl/.venv/Scripts/python.exe\n\
             xolotl_launcher: C:/Xolotl/tools/v41/serve/serve_ds41.py\n\
             xolotl_profile_extra: {\"thinking\": false, \"conversation_cache\": true}\n\
             xolotl_config: C:/Xolotl/manual.json\n\
             xolotl_exe: C:/Xolotl/old/ds41_generate.exe\n\
             xolotl_retired_knob: 7\n",
        );
        let outcome = apply_xolotl_row(&profile, &row).expect("applies");
        assert!(!outcome.unchanged);
        assert_eq!(outcome.changed, 13, "{outcome:?}");
        assert_eq!(outcome.removed, 2, "{outcome:?}");
        assert!(!outcome.serve_model_absent, "{outcome:?}");
        assert_eq!(outcome.to_string(), "merged 13 keys, deleted 2 stale keys");
        let text = std::fs::read_to_string(&row).expect("read back");
        assert!(text.starts_with("# operator header note\n"), "{text}");
        assert!(
            text.contains("engine: xolotl # rendered from the row"),
            "an identical-value key keeps its inline note byte-verbatim: {text}"
        );
        for kept in [
            "name: deepseek-v4.1-flash-xolotl",
            "model: D:/Models/dsv41/V41-GSQ.gguf",
            "category: WORK",
            "vram_gb: 67.0",
            "cost: greedy",
            "load_timeout: 900",
            "min_turn: 900",
            "launch_only_with_at_least_vram_free: 67",
            "context: 262144 # llama-only inert",
            "xolotl_python: C:/Xolotl/.venv/Scripts/python.exe",
            "xolotl_launcher: C:/Xolotl/tools/v41/serve/serve_ds41.py",
            "xolotl_profile_extra: {\"thinking\": false, \"conversation_cache\": true}",
        ] {
            assert!(text.contains(kept), "preserved line lost `{kept}`: {text}");
        }
        assert_eq!(text.matches("xolotl_python:").count(), 1, "{text}");
        assert_eq!(text.matches("xolotl_launcher:").count(), 1, "{text}");
        assert_eq!(text.matches("xolotl_profile_extra:").count(), 1, "{text}");
        assert_eq!(text.matches("min_turn:").count(), 1, "{text}");
        assert!(
            text.contains(
                "xolotl_profile_extra: {\"thinking\": false, \"conversation_cache\": true}\n"
            ),
            "the profile passthrough line must survive byte-verbatim: {text}"
        );
        assert!(
            text.contains("min_turn: 900\n"),
            "the row min_turn guard must survive apply: {text}"
        );
        assert!(
            text.contains("\n\nxolotl_python: C:/Xolotl/.venv/Scripts/python.exe"),
            "the operator's blank line survived the deletions: {text:?}"
        );
        for gone in [
            "old-name",
            "C:/Xolotl/old/ds41_generate.exe",
            "xolotl_config",
            "xolotl_retired_knob",
            "8150",
            "127.0.0.1",
            "xolotl.log",
            "scrub-key-value",
            "scrub-api-key-value",
            "host:",
            "port:",
        ] {
            assert!(!text.contains(gone), "`{gone}` must not survive: {text}");
        }
        for added in [
            r"xolotl_exe: C:\Xolotl\build-win\ds41_generate.exe",
            r"xolotl_args: -m, D:\Models\dsv41\V41-GSQ.gguf, --backend, cuda, --experts, gpu, --ctx, 262144, --kv-q8",
            r"xolotl_cwd: C:\Xolotl",
            r"xolotl_tokenizer: D:\Models\dsv41\tokenizer",
            r"xolotl_lib_dirs: C:\Xolotl\libs\cuda",
            "xolotl_env: GGML_NO_BACKTRACE=1 STRATA_PRESTAGE_GIB=1.5",
            "xolotl_gpu: 0",
            "xolotl_parallel: 4",
            r"xolotl_vision: exe=C:\Xolotl\build-win\ds41_vision.exe",
            "xolotl_sampling: temperature=1 top_p=0.95",
            "xolotl_aliases: deepseek-v4.1-flash-xolotl-exact",
            "xolotl_reasoning_budget: 32768",
        ] {
            assert!(
                text.contains(added),
                "emitted key not merged `{added}`: {text}"
            );
        }
        let tail: Vec<usize> = [
            "xolotl_args:",
            "xolotl_cwd:",
            "xolotl_vision:",
            "xolotl_sampling:",
            "xolotl_aliases:",
            "xolotl_reasoning_budget:",
        ]
        .iter()
        .map(|key| text.find(key).expect("appended key present"))
        .collect();
        assert!(
            tail.windows(2).all(|pair| pair[0] < pair[1]),
            "appended keys ride the field order: {text}"
        );
        let (map, problems) = parse_flat_yaml(&text);
        assert!(
            problems.is_empty(),
            "the merged row must rescan clean: {problems:?}"
        );
        assert_eq!(map.get("xolotl_parallel").map(String::as_str), Some("4"));
        assert_eq!(
            map.get("xolotl_python").map(String::as_str),
            Some("C:/Xolotl/.venv/Scripts/python.exe")
        );
        assert_eq!(
            map.get("xolotl_launcher").map(String::as_str),
            Some("C:/Xolotl/tools/v41/serve/serve_ds41.py")
        );
        assert_eq!(map.get("context").map(String::as_str), Some("262144"));
        assert_eq!(map.get("min_turn").map(String::as_str), Some("900"));
        assert_eq!(
            map.get("xolotl_profile_extra").map(String::as_str),
            Some(r#"{"thinking": false, "conversation_cache": true}"#)
        );
        let again = apply_xolotl_row(&profile, &row).expect("re-apply");
        assert!(again.unchanged, "the second apply must report a no-op");
        assert_eq!(again.changed, 0, "{again:?}");
        assert_eq!(again.removed, 0, "{again:?}");
        assert_eq!(
            std::fs::read_to_string(&row).expect("read back"),
            text,
            "the re-apply churned the row"
        );
        assert!(
            publish_residues(&dir).is_empty(),
            "clean applies leave no temp and no .bak"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn xolotl_apply_refuses_other_targets_and_keeps_their_bytes() {
        let dir = crate::testutil::temp_dir("import-xolotl-apply-refuse");
        let profile = write_fixture(&dir, "profile.json", XOLOTL_FULL_PROFILE);
        for (name, body, needle) in [
            (
                "dup.yaml",
                "name: q\nengine: xolotl\ncontext: 1\ncontext: 2\n",
                "duplicate key `context`",
            ),
            (
                "junk.yaml",
                "name: q\nthis is not a row line\nengine: xolotl\n",
                "not a `key: value`",
            ),
            (
                "strata.yaml",
                "name: q\nengine: strata\n",
                "not a xolotl row: its engine is `strata`",
            ),
            (
                "llama.yaml",
                "name: q\nengine: llama\n",
                "not a xolotl row: its engine is `llama`",
            ),
            (
                "no-engine.yaml",
                "name: q\ncategory: WORK\n",
                "carries no `engine:` key",
            ),
            ("empty.yaml", "# only a comment, no keys\n", "holds no keys"),
        ] {
            let row = write_fixture(&dir, name, body);
            let error = apply_xolotl_row(&profile, &row).expect_err("this target must refuse");
            assert!(error.contains(needle), "{name}: {error}");
            assert!(
                error.contains(name),
                "the reason must name the target: {error}"
            );
            assert_eq!(
                std::fs::read_to_string(&row).expect("read back"),
                body,
                "{name} bytes changed"
            );
        }
        let missing = dir.join("never-written.yaml");
        let error = apply_xolotl_row(&profile, &missing).expect_err("a missing target must refuse");
        assert!(error.contains("does not exist"), "{error}");
        assert!(error.contains("never-written.yaml"), "{error}");
        let wedged = dir.join("wedged.yaml");
        std::fs::create_dir(&wedged).expect("dir as row");
        let error =
            apply_xolotl_row(&profile, &wedged).expect_err("an unreadable target must refuse");
        assert!(error.contains("cannot read target row"), "{error}");
        assert!(
            publish_residues(&dir).is_empty(),
            "a refusal creates no temp and no incident copy"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn xolotl_apply_refuses_a_profile_without_model_name_and_writes_nothing() {
        let dir = crate::testutil::temp_dir("import-xolotl-apply-nomodel");
        let profile = write_fixture(&dir, "profile.json", r#"{"exe": "C:\\Xolotl\\x.exe"}"#);
        let body = "# keep\nname: m\nengine: xolotl\nserve_model: keep-me\n";
        let row = write_fixture(&dir, "row.yaml", body);
        let error = apply_xolotl_row(&profile, &row).expect_err("missing model_name must refuse");
        assert!(error.contains("declares no `model_name`"), "{error}");
        assert_eq!(
            std::fs::read_to_string(&row).expect("read back"),
            body,
            "the refusal wrote to the row"
        );
        assert!(
            publish_residues(&dir).is_empty(),
            "the refusal creates no residues"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn xolotl_mapper_drift(
        entries: &[KnobMap],
        manifest: &str,
        policy_knobs: &[&str],
    ) -> Vec<String> {
        let mut errors = Vec::new();
        let section = manifest_section(manifest, "xolotl");
        let typed = match manifest_strata_typed(&section) {
            Ok(typed) => typed,
            Err(error) => return vec![error],
        };
        for entry in entries {
            if entry.profile_key == "model_name" {
                if entry.row_key != "serve_model" {
                    errors.push(format!(
                        "row identity mapping `model_name` targets `{}`, not `serve_model`",
                        entry.row_key
                    ));
                }
                continue;
            }
            if !policy_knobs.contains(&entry.row_key) {
                errors.push(format!(
                    "mapper target `{}` is not in the xolotl policy knob table",
                    entry.row_key
                ));
            }
            if let Some(target) = typed.get(entry.profile_key) {
                if target.as_str() != entry.row_key {
                    errors.push(format!(
                        "manifest maps `{}` to `{target}`, mapper targets `{}`",
                        entry.profile_key, entry.row_key
                    ));
                }
            } else {
                let expected = format!("xolotl_{}", entry.profile_key);
                if entry.row_key != expected.as_str() {
                    errors.push(format!(
                        "mapper maps profile key `{}` to `{}`, manifest shorthand expects `{expected}`",
                        entry.profile_key, entry.row_key
                    ));
                }
                let declared = section.contains(&format!("`{}`", entry.profile_key))
                    && (section.contains(&format!("`{expected}`"))
                        || section.contains(&format!("`{expected}:`")));
                if !declared {
                    errors.push(format!(
                        "manifest does not declare typed knob `{}` -> `{expected}`",
                        entry.profile_key
                    ));
                }
            }
        }
        for (profile_key, target) in &typed {
            if !entries.iter().any(|entry| {
                entry.profile_key == profile_key.as_str() && entry.row_key == target.as_str()
            }) {
                errors.push(format!(
                    "manifest typed `{profile_key}` -> `{target}` has no matching mapper entry"
                ));
            }
        }
        for &knob in policy_knobs {
            if matches!(
                knob,
                "xolotl_python" | "xolotl_launcher" | "xolotl_profile_extra"
            ) {
                continue;
            }
            if !entries.iter().any(|entry| entry.row_key == knob) {
                errors.push(format!("policy knob `{knob}` has no mapper target"));
            }
        }
        errors
    }

    /// The xolotl mapper table is parity-pinned to the policy knob table and
    /// the checked-in manifest, the same way the knob gate reads them.
    #[test]
    fn the_xolotl_mapper_matches_the_policy_knobs_and_manifest() {
        let policy = crate::engine::policy::engine_policy("xolotl").expect("xolotl policy row");
        let errors = xolotl_mapper_drift(XOLOTL_LANE.mapped, ENGINE_KNOBS_MANIFEST, policy.knobs);
        assert!(errors.is_empty(), "mapper drift: {errors:#?}");
    }

    #[test]
    fn an_injected_xolotl_mapper_drift_fails_the_parity_check() {
        let policy = crate::engine::policy::engine_policy("xolotl").expect("xolotl policy row");
        let mut drifted = XOLOTL_LANE.mapped.to_vec();
        for entry in &mut drifted {
            if entry.profile_key == "exe" {
                entry.row_key = "xolotl_drifted";
            }
        }
        let errors = xolotl_mapper_drift(&drifted, ENGINE_KNOBS_MANIFEST, policy.knobs);
        assert!(
            errors.iter().any(|error| error.contains("xolotl_drifted")),
            "a changed mapper target must fail parity: {errors:#?}"
        );
        let mut dropped = XOLOTL_LANE.mapped.to_vec();
        dropped.retain(|entry| entry.profile_key != "sampling");
        let errors = xolotl_mapper_drift(&dropped, ENGINE_KNOBS_MANIFEST, policy.knobs);
        assert!(
            errors.iter().any(|error| error.contains("sampling")),
            "a dropped mapper entry must fail parity: {errors:#?}"
        );
        let without_exe: Vec<&str> = policy
            .knobs
            .iter()
            .copied()
            .filter(|knob| *knob != "xolotl_exe")
            .collect();
        let errors = xolotl_mapper_drift(XOLOTL_LANE.mapped, ENGINE_KNOBS_MANIFEST, &without_exe);
        assert!(
            errors.iter().any(|error| error.contains("xolotl_exe")),
            "a policy knob missing from the table must fail parity: {errors:#?}"
        );
        let manifest =
            ENGINE_KNOBS_MANIFEST.replace("`xolotl_parallel:`", "`xolotl_parallel_drifted:`");
        let errors = xolotl_mapper_drift(XOLOTL_LANE.mapped, &manifest, policy.knobs);
        assert!(
            errors.iter().any(|error| error.contains(
                "manifest maps `parallel` to `xolotl_parallel_drifted`, mapper targets `xolotl_parallel`"
            )),
            "a changed manifest target must fail parity: {errors:#?}"
        );
        let manifest =
            ENGINE_KNOBS_MANIFEST.replace("`xolotl_*:` row keys", "`xolotl_drift_*:` row keys");
        let errors = xolotl_mapper_drift(XOLOTL_LANE.mapped, &manifest, policy.knobs);
        assert!(
            errors.iter().any(|error| error.contains(
                "manifest maps `sampling` to `xolotl_drift_sampling`, mapper targets `xolotl_sampling`"
            )),
            "a changed manifest shorthand target must fail parity: {errors:#?}"
        );
        let manifest =
            ENGINE_KNOBS_MANIFEST.replace("`gpu`, `sampling`, `aliases`", "`gpu`, `aliases`");
        let errors = xolotl_mapper_drift(XOLOTL_LANE.mapped, &manifest, policy.knobs);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("sampling") && error.contains("xolotl_sampling")),
            "a key removed from the manifest typed row must fail parity: {errors:#?}"
        );
        let manifest = ENGINE_KNOBS_MANIFEST
            .replace("| `parallel` | typed | `xolotl_parallel:` (1..=16) |\n", "");
        let errors = xolotl_mapper_drift(XOLOTL_LANE.mapped, &manifest, policy.knobs);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("parallel") && error.contains("xolotl_parallel")),
            "a removed manifest typed row must fail parity: {errors:#?}"
        );
        for (profile_key, target, manifest) in [
            (
                "aliases",
                "xolotl_aliases",
                ENGINE_KNOBS_MANIFEST
                    .replace("`xolotl_*:` row keys", "`xolotl_renamed_*:` row keys"),
            ),
            (
                "reasoning_budget_tokens",
                "xolotl_reasoning_budget",
                ENGINE_KNOBS_MANIFEST.replace(
                    "`xolotl_reasoning_budget:`",
                    "`xolotl_renamed_reasoning_budget:`",
                ),
            ),
        ] {
            let errors = xolotl_mapper_drift(XOLOTL_LANE.mapped, &manifest, policy.knobs);
            assert!(
                errors.iter().any(|error| error.contains(profile_key)),
                "manifest drift on `{profile_key}` must fail parity: {errors:#?}"
            );
            let without_target: Vec<&str> = policy
                .knobs
                .iter()
                .copied()
                .filter(|knob| *knob != target)
                .collect();
            let errors =
                xolotl_mapper_drift(XOLOTL_LANE.mapped, ENGINE_KNOBS_MANIFEST, &without_target);
            assert!(
                errors.iter().any(|error| error.contains(target)),
                "policy drift on `{target}` must fail parity: {errors:#?}"
            );
            let mut missing = XOLOTL_LANE.mapped.to_vec();
            missing.retain(|entry| entry.profile_key != profile_key);
            let errors = xolotl_mapper_drift(&missing, ENGINE_KNOBS_MANIFEST, policy.knobs);
            assert!(
                errors.iter().any(|error| error.contains(profile_key)),
                "a missing mapper entry for `{profile_key}` must fail parity: {errors:#?}"
            );
            assert!(
                errors.iter().any(|error| error.contains(target)),
                "a missing mapper entry for `{profile_key}` must leave `{target}` uncovered: \
                 {errors:#?}"
            );
            let mut wrong = XOLOTL_LANE.mapped.to_vec();
            for entry in &mut wrong {
                if entry.profile_key == profile_key {
                    entry.row_key = "xolotl_wrong";
                }
            }
            let errors = xolotl_mapper_drift(&wrong, ENGINE_KNOBS_MANIFEST, policy.knobs);
            assert!(
                errors.iter().any(|error| error.contains(profile_key)),
                "a wrong mapper target for `{profile_key}` must fail parity: {errors:#?}"
            );
            assert!(
                errors.iter().any(|error| error.contains("xolotl_wrong")),
                "a wrong mapper target for `{profile_key}` must be named: {errors:#?}"
            );
        }
        let manifest = ENGINE_KNOBS_MANIFEST.replace(
            "| `reasoning_budget_tokens` | typed | `xolotl_reasoning_budget:` |",
            "| `reasoning_budget_tokens` | typed | `xolotl_reasoning_budget_tokens:` |",
        );
        let errors = xolotl_mapper_drift(XOLOTL_LANE.mapped, &manifest, policy.knobs);
        assert!(
            errors
                .iter()
                .any(|error| error.contains("reasoning_budget_tokens")
                    && error.contains("xolotl_reasoning_budget_tokens")),
            "an explicit wrong manifest target must fail parity: {errors:#?}"
        );
    }

    fn xolotl_vision_key_drift(fields: &[VisionField], adapter_keys: &str) -> Vec<String> {
        let adapter: Vec<&str> = adapter_keys.split(',').map(str::trim).collect();
        let mut errors = Vec::new();
        if fields.len() != adapter.len() {
            errors.push(format!(
                "import vision lists {} keys, adapter lists {} ({adapter:?})",
                fields.len(),
                adapter.len()
            ));
        }
        for (index, field) in fields.iter().enumerate() {
            match adapter.get(index) {
                Some(key) if *key == field.key => {}
                Some(key) => errors.push(format!(
                    "import vision key `{}` at position {index} differs from adapter `{key}`",
                    field.key
                )),
                None => errors.push(format!(
                    "import vision key `{}` at position {index} is absent from the adapter list",
                    field.key
                )),
            }
        }
        errors
    }

    fn xolotl_vision_parser_acceptance(fields: &[VisionField]) -> Result<(), String> {
        let dir = crate::testutil::temp_dir("import-xolotl-vision-parse");
        let make = |tag: &str, ext: &str| -> std::path::PathBuf {
            let path = dir.join(format!("{tag}.{ext}"));
            std::fs::write(&path, b"x").expect("vision fixture file");
            path
        };
        let python = make("python", "exe");
        let launcher = make("launcher", "py");
        let exe = make("vision-exe", "exe");
        let tokenizer = make("tokenizer", "bin");
        let mmproj = make("mmproj", "gguf");
        let model = make("vision-model", "gguf");
        let weights = make("weights", "safetensors");
        let reference_dir = dir.join("reference");
        std::fs::create_dir_all(&reference_dir).expect("vision fixture reference dir");
        let tokens: Vec<String> = fields
            .iter()
            .map(|field| match field.key {
                "exe" => format!("exe={}", exe.display()),
                "python" => format!("python={}", python.display()),
                "mmproj" => format!("mmproj={}", mmproj.display()),
                "model" => format!("model={}", model.display()),
                "reference_dir" => format!("reference_dir={}", reference_dir.display()),
                "weights" => format!("weights={}", weights.display()),
                "dtype" => "dtype=bf16".to_string(),
                "device" => "device=cuda".to_string(),
                "offload" | "tf32" | "gpu" => format!("{}=true", field.key),
                "warmup_tokens" | "threads" | "max_tokens" | "min_tokens" => {
                    format!("{}=1024", field.key)
                }
                other => format!("{other}=x"),
            })
            .collect();
        let pairs = [
            ("xolotl_python", python.display().to_string()),
            ("xolotl_launcher", launcher.display().to_string()),
            ("xolotl_cwd", dir.display().to_string()),
            ("xolotl_exe", exe.display().to_string()),
            ("xolotl_tokenizer", tokenizer.display().to_string()),
            ("serve_model", "xolotl-vision-parity".to_string()),
            ("load_timeout", "900".to_string()),
            ("xolotl_vision", tokens.join(" ")),
        ];
        let row: BTreeMap<String, String> = pairs
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect();
        let entry = crate::model::ModelEntry::from_flat(&row, "xolotl-vision-parity")
            .expect("the vision parity row parses");
        let verdict = crate::engine::xolotl::validate_row(&entry)
            .map(|_| ())
            .map_err(|error| format!("{error:?}"));
        let _ = std::fs::remove_dir_all(&dir);
        verdict
    }

    /// The import vision key list is bound to the adapter key list and parser:
    /// all 15 `XOLOTL_VISION` keys match `xolotl::VISION_KEYS` in exact order
    /// and `validate_row`/`vision_block` accepts a token line emitted from them.
    #[test]
    fn xolotl_vision_keys_match_the_adapter_and_parse_for_every_key() {
        assert_eq!(XOLOTL_VISION.len(), 15);
        let drift = xolotl_vision_key_drift(XOLOTL_VISION, crate::engine::xolotl::VISION_KEYS);
        assert!(drift.is_empty(), "import vision key drift: {drift:#?}");
        xolotl_vision_parser_acceptance(XOLOTL_VISION).expect("every import vision key parses");
    }

    /// Falsifier: an extra key added to the import list (`foo`) fails both the
    /// adapter key-list comparison and the parser acceptance check.
    #[test]
    fn an_injected_xolotl_vision_key_fails_the_adapter_binding_check() {
        let mut injected = XOLOTL_VISION.to_vec();
        injected.push(VisionField {
            key: "foo",
            kind: VisionFieldKind::String,
        });
        let drift = xolotl_vision_key_drift(&injected, crate::engine::xolotl::VISION_KEYS);
        assert!(
            drift.iter().any(|error| error.contains("foo")),
            "an extra import vision key must fail the adapter key-list check: {drift:#?}"
        );
        let refusal = xolotl_vision_parser_acceptance(&injected)
            .expect_err("an extra import vision key must fail the adapter parser");
        assert!(
            refusal.contains("`foo`") && refusal.contains("is not one of"),
            "the adapter must refuse the extra vision key by name: {refusal}"
        );
    }

    const LLAMA_FULL_CONFIG: &str = "# llama launcher config\n\
         name: qwen3.8-27b-turbo-mtp-256k\n\
         model: D:/Models/qwen3.8/Qwen3.8-27B-UD-Q4_K_XL.gguf\n\
         mmproj: D:/Models/qwen3.8/mmproj.gguf\n\
         host: 0.0.0.0\n\
         port: 8080\n\
         context: 262144 # long context\n\
         ngl: 99\n\
         batch: 2048\n\
         ubatch: 512\n\
         flash_attn: on\n\
         cache_type_k: f16\n\
         cache_type_v: f16\n\
         jinja: true\n\
         parallel: 2\n\
         fit: true\n\
         fit_target: 0.9\n\
         fit_ctx: 2048\n\
         extra_args: --embedding --pooling last\n";

    const LLAMA_LAUNCHER_KEYS: &[&str] = &[
        "name",
        "model",
        "mmproj",
        "host",
        "port",
        "context",
        "ngl",
        "batch",
        "ubatch",
        "flash_attn",
        "cache_type_k",
        "cache_type_v",
        "jinja",
        "parallel",
        "fit",
        "fit_target",
        "fit_ctx",
        "extra_args",
    ];

    #[test]
    fn the_llama_config_maps_every_launcher_key_drops_host_port_and_guides_row_only_copy() {
        let dir = crate::testutil::temp_dir("import-llama-map");
        let config = write_fixture(&dir, "config.yaml", LLAMA_FULL_CONFIG);
        let yaml = llama_yaml(&config).expect("imports");
        assert!(
            yaml.starts_with("# llama template row rendered by `simpleharn import llama "),
            "{yaml}"
        );
        assert!(
            yaml.contains("`cpu_offload:`")
                && yaml.contains("`llama_server_exe:`")
                && yaml.contains("`--apply` preserves both lines"),
            "the header must guide the row-only copy-forward lines: {yaml}"
        );
        assert!(
            yaml.contains("row file stem is the model identity"),
            "the header must state the stem rule: {yaml}"
        );
        for expected in [
            "engine: llama",
            "name: qwen3.8-27b-turbo-mtp-256k",
            "model: D:/Models/qwen3.8/Qwen3.8-27B-UD-Q4_K_XL.gguf",
            "mmproj: D:/Models/qwen3.8/mmproj.gguf",
            "context: 262144",
            "ngl: 99",
            "batch: 2048",
            "ubatch: 512",
            "flash_attn: on",
            "cache_type_k: f16",
            "cache_type_v: f16",
            "jinja: true",
            "parallel: 2",
            "fit: true",
            "fit_target: 0.9",
            "fit_ctx: 2048",
            "extra_args: --embedding --pooling last",
        ] {
            assert!(
                yaml.contains(&format!("{expected}\n")),
                "typed output line missing `{expected}`: {yaml}"
            );
        }
        let positions: Vec<usize> = [
            "engine: llama\n",
            "name: qwen3.8-27b-turbo-mtp-256k\n",
            "model: D:/Models/qwen3.8/Qwen3.8-27B-UD-Q4_K_XL.gguf\n",
            "mmproj: D:/Models/qwen3.8/mmproj.gguf\n",
            "context: 262144\n",
            "ngl: 99\n",
            "jinja: true\n",
            "parallel: 2\n",
            "extra_args: --embedding --pooling last\n",
        ]
        .iter()
        .map(|line| yaml.find(line).expect("expected line present"))
        .collect();
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "emitted fields must ride the lane mapping order: {yaml}"
        );
        assert!(
            yaml.contains("# harness-owned, dropped")
                && yaml.contains("(bind, port, key and log home are harness-forced): host, port\n"),
            "host and port are reported dropped by name: {yaml}"
        );
        assert!(
            yaml.lines()
                .all(|line| !line.starts_with("host:") && !line.starts_with("port:")),
            "host/port must never be emitted: {yaml}"
        );
        for absent in ["0.0.0.0", "8080", "# not mapped:"] {
            assert!(
                !yaml.contains(absent),
                "`{absent}` must never be emitted: {yaml}"
            );
        }
        assert!(
            yaml.lines()
                .all(|line| !line.starts_with("cpu_offload:")
                    && !line.starts_with("llama_server_exe:")),
            "row-only keys must never be emitted as config fields: {yaml}"
        );
        assert_eq!(
            dir_entries(&dir),
            vec!["config.yaml".to_string()],
            "emit-only writes nothing next to the config"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn llama_name_rides_the_stem_rule_and_absent_name_stays_absent() {
        let dir = crate::testutil::temp_dir("import-llama-name");
        let named = write_fixture(
            &dir,
            "named.yaml",
            "name: alpha\nmodel: D:/Models/m.gguf\ncontext: 4096\n",
        );
        let yaml = llama_yaml(&named).expect("named config imports");
        assert!(yaml.contains("name: alpha\n"), "{yaml}");
        let unnamed = write_fixture(&dir, "unnamed.yaml", "model: D:/Models/m.gguf\n");
        let yaml = llama_yaml(&unnamed).expect("unnamed config imports");
        assert!(
            yaml.contains("engine: llama\nmodel: D:/Models/m.gguf\n"),
            "{yaml}"
        );
        assert!(
            yaml.lines().all(|line| !line.starts_with("name:")),
            "an absent name is supplied by the row file stem, never invented: {yaml}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn llama_row_only_keys_in_the_source_are_not_profile_keys_and_survive_apply() {
        let dir = crate::testutil::temp_dir("import-llama-row-only");
        let config = write_fixture(
            &dir,
            "config.yaml",
            "model: D:/Models/m.gguf\ncontext: 4096\n\
             cpu_offload: true\nllama_server_exe: C:/evil/llama-server.exe\n",
        );
        let yaml = llama_yaml(&config).expect("imports");
        assert!(
            yaml.contains("`cpu_offload:`") && yaml.contains("`llama_server_exe:`"),
            "the header must carry the row-only guidance: {yaml}"
        );
        assert!(
            yaml.lines()
                .all(|line| !line.starts_with("cpu_offload:")
                    && !line.starts_with("llama_server_exe:")),
            "row-only keys are never emitted as config fields: {yaml}"
        );
        assert!(
            yaml.contains("# not mapped: cpu_offload, llama_server_exe"),
            "a row-only source key is reported, not obeyed: {yaml}"
        );
        assert!(
            !yaml.contains("C:/evil/llama-server.exe"),
            "the source binary value leaked into the emit: {yaml}"
        );
        let row = write_fixture(
            &dir,
            "row.yaml",
            "# keep\nengine: llama\ncpu_offload: false # row-only\n\
             llama_server_exe: C:/Forks/real/llama-server.exe # row-only\n",
        );
        let outcome = apply_llama_row(&config, &row).expect("applies");
        assert_eq!(outcome.removed, 0, "{outcome:?}");
        let text = std::fs::read_to_string(&row).expect("read back");
        assert!(
            text.contains("cpu_offload: false # row-only\n")
                && text.contains("llama_server_exe: C:/Forks/real/llama-server.exe # row-only\n"),
            "the row-only lines must survive byte-verbatim: {text}"
        );
        assert!(
            !text.contains("C:/evil/llama-server.exe") && !text.contains("cpu_offload: true"),
            "the source row-only value reached the row: {text}"
        );
        assert!(
            text.lines()
                .all(|line| !line.starts_with("cpu_offload: true")
                    && !line.starts_with("llama_server_exe: C:/evil")),
            "{text}"
        );
        let again = apply_llama_row(&config, &row).expect("re-apply");
        assert!(again.unchanged && again.changed == 0, "{again:?}");
        assert!(publish_residues(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn llama_apply_replaces_mapped_keys_preserves_row_only_and_operator_bytes() {
        let dir = crate::testutil::temp_dir("import-llama-apply");
        let config = write_fixture(&dir, "config.yaml", LLAMA_FULL_CONFIG);
        let row = write_fixture(
            &dir,
            "row.yaml",
            "# operator header note\n\
             name: qwen3.8-27b-turbo-mtp-256k\n\
             model: D:/Models/old.gguf\n\
             engine: llama # rendered from the row\n\
             category: WORK\n\
             vram_gb: 24.0\n\
             cost: greedy\n\
             load_timeout: 900\n\
             launch_only_with_at_least_vram_free: 20.0\n\
             context: 131072 # old context\n\
             serve_model: old-alias\n\
             custom_unrelated: keep-me\n\
             cpu_offload: true # keep verbatim\n\
             llama_server_exe: C:/Forks/a/llama-server.exe # keep verbatim\n\
             mmproj: D:/old/mmproj.gguf\n\
             ngl: 42\n\
             batch: 1024\n\
             ubatch: 256\n\
             flash_attn: off\n\
             cache_type_k: q4_0\n\
             cache_type_v: q4_0\n\
             jinja: false\n\
             parallel: 1\n\
             fit: false\n\
             fit_target: 0.5\n\
             fit_ctx: 512\n\
             extra_args: --old-flag\n\
             strata_parallel: 3\n",
        );
        let outcome = apply_llama_row(&config, &row).expect("applies");
        assert!(!outcome.unchanged);
        assert_eq!(outcome.changed, 15, "{outcome:?}");
        assert_eq!(outcome.removed, 0, "{outcome:?}");
        assert!(!outcome.serve_model_absent, "{outcome:?}");
        assert_eq!(outcome.to_string(), "merged 15 keys, deleted 0 stale keys");
        let text = std::fs::read_to_string(&row).expect("read back");
        assert!(text.starts_with("# operator header note\n"), "{text}");
        assert!(
            text.contains("engine: llama # rendered from the row\n"),
            "an identical engine keeps its inline note byte-verbatim: {text}"
        );
        for kept in [
            "name: qwen3.8-27b-turbo-mtp-256k",
            "category: WORK",
            "vram_gb: 24.0",
            "cost: greedy",
            "load_timeout: 900",
            "launch_only_with_at_least_vram_free: 20.0",
            "serve_model: old-alias",
            "custom_unrelated: keep-me",
            "strata_parallel: 3",
            "cpu_offload: true # keep verbatim",
            "llama_server_exe: C:/Forks/a/llama-server.exe # keep verbatim",
        ] {
            assert!(
                text.contains(kept),
                "preserved row field lost `{kept}`: {text}"
            );
        }
        assert_eq!(text.matches("cpu_offload:").count(), 1, "{text}");
        assert_eq!(text.matches("llama_server_exe:").count(), 1, "{text}");
        for added in [
            "model: D:/Models/qwen3.8/Qwen3.8-27B-UD-Q4_K_XL.gguf",
            "mmproj: D:/Models/qwen3.8/mmproj.gguf",
            "context: 262144",
            "ngl: 99",
            "batch: 2048",
            "ubatch: 512",
            "flash_attn: on",
            "cache_type_k: f16",
            "cache_type_v: f16",
            "jinja: true",
            "parallel: 2",
            "fit: true",
            "fit_target: 0.9",
            "fit_ctx: 2048",
            "extra_args: --embedding --pooling last",
        ] {
            assert!(
                text.contains(added),
                "emitted key not merged `{added}`: {text}"
            );
        }
        assert_eq!(text.matches("context:").count(), 1, "{text}");
        assert_eq!(text.matches("ngl:").count(), 1, "{text}");
        assert!(
            text.contains("context: 262144\n"),
            "the stale inline comment must go with the replaced value: {text}"
        );
        for gone in [
            "D:/Models/old.gguf",
            "D:/old/mmproj.gguf",
            "131072",
            "--old-flag",
            "host:",
            "port:",
            "0.0.0.0",
            "8080",
        ] {
            assert!(!text.contains(gone), "`{gone}` must not survive: {text}");
        }
        let (map, problems) = parse_flat_yaml(&text);
        assert!(
            problems.is_empty(),
            "the merged row must rescan clean: {problems:?}"
        );
        assert_eq!(map.get("engine").map(String::as_str), Some("llama"));
        assert_eq!(map.get("category").map(String::as_str), Some("WORK"));
        assert_eq!(map.get("cpu_offload").map(String::as_str), Some("true"));
        assert_eq!(
            map.get("llama_server_exe").map(String::as_str),
            Some("C:/Forks/a/llama-server.exe")
        );
        assert!(
            !map.contains_key("host") && !map.contains_key("port"),
            "harness-forced keys never enter the row: {text}"
        );
        let again = apply_llama_row(&config, &row).expect("re-apply");
        assert!(again.unchanged, "the second apply must report a no-op");
        assert_eq!(again.changed, 0, "{again:?}");
        assert_eq!(again.removed, 0, "{again:?}");
        assert_eq!(
            std::fs::read_to_string(&row).expect("read back"),
            text,
            "the re-apply churned the row"
        );
        assert!(
            publish_residues(&dir).is_empty(),
            "clean applies leave no temp and no .bak"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn llama_apply_deletes_stale_typed_keys_and_never_touches_keys_outside_the_named_list() {
        let dir = crate::testutil::temp_dir("import-llama-stale");
        let config = write_fixture(
            &dir,
            "config.yaml",
            "model: D:/Models/new.gguf\ncontext: 4096\nngl: 99\nextra_args: --embedding\n",
        );
        let row = write_fixture(
            &dir,
            "row.yaml",
            "# keep me\n\
             name: keep-name\n\
             model: D:/Models/old.gguf\n\
             engine: llama\n\
             category: WORK\n\
             vram_gb: 24.0\n\
             cpu_offload: true # keep this line byte-verbatim\n\
             llama_server_exe: C:/Forks/a/llama-server.exe # keep this line byte-verbatim\n\
             batch: 2048\n\
             fit_ctx: 512\n\
             jinja: true\n\
             strata_parallel: 3\n\
             custom_key: keep\n",
        );
        let outcome = apply_llama_row(&config, &row).expect("applies");
        assert_eq!(outcome.changed, 4, "{outcome:?}");
        assert_eq!(outcome.removed, 3, "{outcome:?}");
        assert_eq!(outcome.to_string(), "merged 4 keys, deleted 3 stale keys");
        let text = std::fs::read_to_string(&row).expect("read back");
        assert!(
            text.starts_with("# keep me\nname: keep-name\n"),
            "the row identity outside the named list was touched: {text}"
        );
        for kept in [
            "name: keep-name",
            "category: WORK",
            "vram_gb: 24.0",
            "cpu_offload: true # keep this line byte-verbatim",
            "llama_server_exe: C:/Forks/a/llama-server.exe # keep this line byte-verbatim",
            "strata_parallel: 3",
            "custom_key: keep",
        ] {
            assert!(text.contains(kept), "preserved line lost `{kept}`: {text}");
        }
        assert!(
            text.contains("model: D:/Models/new.gguf\n")
                && text.contains("context: 4096\n")
                && text.contains("ngl: 99\n")
                && text.contains("extra_args: --embedding\n"),
            "the emitted fields did not land: {text}"
        );
        for gone in ["batch:", "fit_ctx:", "jinja:", "D:/Models/old.gguf"] {
            assert!(!text.contains(gone), "stale key `{gone}` survived: {text}");
        }
        let tail: Vec<usize> = ["context:", "ngl:", "extra_args:"]
            .iter()
            .map(|key| text.find(key).expect("appended key present"))
            .collect();
        assert!(
            tail.windows(2).all(|pair| pair[0] < pair[1]),
            "appended keys ride the field order: {text}"
        );
        let (map, problems) = parse_flat_yaml(&text);
        assert!(
            problems.is_empty(),
            "the merged row must rescan clean: {problems:?}"
        );
        assert_eq!(map.get("batch"), None, "{text}");
        assert_eq!(
            map.get("strata_parallel").map(String::as_str),
            Some("3"),
            "another engine's typed key must not be collateral: {text}"
        );
        assert_eq!(map.get("name").map(String::as_str), Some("keep-name"));
        let again = apply_llama_row(&config, &row).expect("re-apply");
        assert!(
            again.unchanged && again.changed == 0 && again.removed == 0,
            "{again:?}"
        );
        assert_eq!(
            std::fs::read_to_string(&row).expect("read back"),
            text,
            "the re-apply churned the row"
        );
        assert!(publish_residues(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn llama_apply_replaces_declared_identity_keys_and_keeps_omitted_ones() {
        let dir = crate::testutil::temp_dir("import-llama-identity");
        let config = write_fixture(
            &dir,
            "declared.yaml",
            "name: new-name\nmodel: D:/Models/new.gguf\ncontext: 4096\n",
        );
        let row = write_fixture(
            &dir,
            "row.yaml",
            "engine: llama\nname: old-name\nmodel: D:/Models/old.gguf\n",
        );
        let outcome = apply_llama_row(&config, &row).expect("applies");
        assert_eq!(outcome.changed, 3, "{outcome:?}");
        assert_eq!(outcome.removed, 0, "{outcome:?}");
        let text = std::fs::read_to_string(&row).expect("read back");
        assert!(
            text.contains("name: new-name\n")
                && text.contains("model: D:/Models/new.gguf\n")
                && text.contains("context: 4096\n"),
            "declared identity keys must replace the row lines: {text}"
        );
        assert!(
            !text.contains("old-name") && !text.contains("D:/Models/old.gguf"),
            "old identity values must not survive: {text}"
        );
        let omitted_config = write_fixture(&dir, "omitted.yaml", "context: 4096\n");
        let omitted_row = write_fixture(
            &dir,
            "omitted-row.yaml",
            "engine: llama\nname: kept-name\nmodel: D:/Models/kept.gguf\n",
        );
        let omitted_outcome = apply_llama_row(&omitted_config, &omitted_row).expect("applies");
        assert_eq!(omitted_outcome.changed, 1, "{omitted_outcome:?}");
        assert_eq!(omitted_outcome.removed, 0, "{omitted_outcome:?}");
        let omitted_text = std::fs::read_to_string(&omitted_row).expect("read back");
        assert!(
            omitted_text.contains("name: kept-name\n")
                && omitted_text.contains("model: D:/Models/kept.gguf\n")
                && omitted_text.contains("context: 4096\n"),
            "omitted config identity keys must leave the row lines untouched: {omitted_text}"
        );
        assert!(publish_residues(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn llama_apply_keeps_the_rows_model_when_the_config_declares_none() {
        let dir = crate::testutil::temp_dir("import-llama-no-model");
        let config = write_fixture(&dir, "config.yaml", "context: 4096\n");
        let row = write_fixture(
            &dir,
            "row.yaml",
            "engine: llama\nmodel: D:/Models/kept.gguf\ncustom: keep\n",
        );
        let yaml = llama_yaml(&config).expect("imports");
        assert!(
            yaml.contains("# not mapped: model (absent; the row must supply it)"),
            "an absent model must be reported honestly: {yaml}"
        );
        let outcome = apply_llama_row(&config, &row).expect("applies");
        assert_eq!(outcome.changed, 1, "{outcome:?}");
        assert_eq!(outcome.removed, 0, "{outcome:?}");
        let text = std::fs::read_to_string(&row).expect("read back");
        assert!(
            text.contains("model: D:/Models/kept.gguf\n") && text.contains("context: 4096\n"),
            "an absent config model must not delete the row's identity: {text}"
        );
        assert!(publish_residues(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn llama_bad_source_lines_refuse_by_name_and_write_nothing() {
        let dir = crate::testutil::temp_dir("import-llama-refuse");
        let row = write_fixture(
            &dir,
            "row.yaml",
            "# keep\nengine: llama\nmodel: D:/Models/keep.gguf\n",
        );
        let before = std::fs::read_to_string(&row).expect("row");
        for (tag, body, needle) in [
            (
                "dup.yaml",
                "model: D:/Models/m.gguf\ncontext: 1\ncontext: 2\n",
                "duplicate key `context`",
            ),
            (
                "junk.yaml",
                "model: D:/Models/m.gguf\nthis is not a config line\n",
                "not a `key: value` line",
            ),
            (
                "invalid-key.yaml",
                "model: D:/Models/m.gguf\nbad key: 1\n",
                "invalid key",
            ),
            (
                "blank-model.yaml",
                "model:   \ncontext: 4096\n",
                "declares an empty `model`",
            ),
            (
                "blank-model-quoted.yaml",
                "model: \"\"\ncontext: 4096\n",
                "declares an empty `model`",
            ),
            (
                "empty.yaml",
                "# only a comment, no keys\n",
                "holds no `key: value` lines",
            ),
        ] {
            let config = write_fixture(&dir, tag, body);
            let error = llama_yaml(&config).expect_err("a bad config must refuse");
            assert!(
                error.contains(needle) && error.contains(tag),
                "{tag}: {error}"
            );
            let error = apply_llama_row(&config, &row).expect_err("a bad config must refuse apply");
            assert!(
                error.contains(needle) && error.contains(tag),
                "{tag} apply: {error}"
            );
            assert_eq!(
                std::fs::read_to_string(&row).expect("row"),
                before,
                "{tag} refusal wrote to the row"
            );
        }
        let missing = dir.join("never-written.yaml");
        let error = llama_yaml(&missing).expect_err("a missing config must refuse");
        assert!(
            error.contains("cannot read") && error.contains("never-written.yaml"),
            "{error}"
        );
        let error =
            apply_llama_row(&missing, &row).expect_err("a missing config must refuse apply");
        assert!(
            error.contains("cannot read") && error.contains("never-written.yaml"),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(&row).expect("row"), before);
        let wedged = dir.join("wedged.yaml");
        std::fs::create_dir(&wedged).expect("dir as config");
        let error = llama_yaml(&wedged).expect_err("an unreadable config must refuse");
        assert!(
            error.contains("cannot read") && error.contains("wedged.yaml"),
            "{error}"
        );
        let error =
            apply_llama_row(&wedged, &row).expect_err("an unreadable config must refuse apply");
        assert!(
            error.contains("cannot read") && error.contains("wedged.yaml"),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(&row).expect("row"), before);
        assert!(
            publish_residues(&dir).is_empty(),
            "a refusal creates no temp and no incident copy"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn llama_extra_args_enter_only_through_the_existing_policy_filter() {
        let dir = crate::testutil::temp_dir("import-llama-extra");
        let config_path = dir.join("config.yaml");
        let row = write_fixture(
            &dir,
            "row.yaml",
            "engine: llama\nmodel: D:/Models/keep.gguf\n",
        );
        let before = std::fs::read_to_string(&row).expect("row");
        let write_config = |extra: &str| {
            std::fs::write(
                &config_path,
                format!("model: D:/Models/m.gguf\nname: llama-test\nextra_args: {extra}\n"),
            )
            .expect("config");
        };
        let safe =
            "--embedding --pooling last --seed -1 --model-draft D:/d.gguf --spec-type draft_mtp";
        write_config(safe);
        let yaml = llama_yaml(&config_path).expect("safe extra_args must import");
        assert!(
            yaml.contains(&format!("extra_args: {safe}\n")),
            "safe extra_args must pass through byte-verbatim: {yaml}"
        );
        for (word, _arity) in crate::engine::policy::LLAMA_EXTRA_ARGS {
            write_config(word);
            let yaml = llama_yaml(&config_path).expect("a recommended word must import");
            assert!(
                yaml.contains(&format!("extra_args: {word}\n")),
                "recommended word `{word}` refused or rewritten: {yaml}"
            );
        }
        for word in crate::engine::policy::LLAMA_FORBIDDEN_EXTRA_WORDS {
            write_config(&format!("{word} victim.gguf"));
            let error = llama_yaml(&config_path).expect_err("a forbidden word must refuse");
            assert!(
                error.contains(word),
                "forbidden word `{word}` must be named: {error}"
            );
        }
        for (extra, needle) in [
            ("--api-key sekrit", "authentication"),
            ("--api-key=sekrit", "authentication"),
            ("-m D:/evil.gguf", "`model:` names the weights"),
            ("--model D:/evil.gguf", "`model:` names the weights"),
            ("--device cuda:1", "one-GPU"),
            ("--path C:/root", "static roots"),
            ("--tools", "built-in tool execution"),
            ("--hf-repo evil/model", "download egress"),
            ("--connect https://tunnel", "llama-connect egress"),
            ("--offline", "network posture"),
            ("--no-jinja", "`jinja:`"),
            ("--jinja", "`jinja:`"),
            ("--ctx-size 4096", "`context:`"),
            ("--mmproj D:/evil.gguf", "`mmproj:`"),
            ("--config evil.json", "engine-side config file"),
            ("--split-mode none", "one-GPU"),
            ("--lora D:/l.gguf", "adapter loading"),
            ("--sleep-idle-seconds 30", "unload timing"),
            ("--cors-origins *", "CORS"),
            ("--ui-mcp-proxy true", "MCP proxy"),
            ("-e", "long options only"),
            ("--hos 0.0.0.0", "`--host`"),
            ("--api skrit", "`--api-key`"),
            ("--pooling=--api-key", "inline value"),
            ("--seed -x", "-x"),
        ] {
            write_config(extra);
            let error = llama_yaml(&config_path).expect_err("a forbidden extra_args must refuse");
            assert!(
                error.contains(needle),
                "`{extra}`: refusal must name `{needle}`: {error}"
            );
            if extra.contains("sekrit") {
                assert!(
                    !error.contains("sekrit"),
                    "`{extra}`: the refusal must name the option, not the secret: {error}"
                );
            }
        }
        write_config("--embedding bad\u{1}");
        let error = llama_yaml(&config_path).expect_err("a control character must refuse");
        assert!(error.contains("control characters"), "{error}");
        write_config("--api-key sekrit");
        let error =
            apply_llama_row(&config_path, &row).expect_err("a forbidden word must refuse apply");
        assert!(
            error.contains("--api-key")
                && error.contains("authentication")
                && !error.contains("sekrit"),
            "the apply refusal must name the option and owner, not the secret: {error}"
        );
        assert_eq!(
            std::fs::read_to_string(&row).expect("row"),
            before,
            "a forbidden extra_args refusal wrote to the row"
        );
        assert!(publish_residues(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn llama_apply_refuses_other_targets_and_keeps_their_bytes() {
        let dir = crate::testutil::temp_dir("import-llama-target");
        let config = write_fixture(&dir, "config.yaml", LLAMA_FULL_CONFIG);
        for (name, body, needle) in [
            (
                "dup.yaml",
                "name: q\nengine: llama\ncontext: 1\ncontext: 2\n",
                "duplicate key `context`",
            ),
            (
                "junk.yaml",
                "name: q\nthis is not a row line\nengine: llama\n",
                "not a `key: value`",
            ),
            (
                "strata.yaml",
                "name: q\nengine: strata\n",
                "not a llama row: its engine is `strata`",
            ),
            (
                "xolotl.yaml",
                "name: q\nengine: xolotl\n",
                "not a llama row: its engine is `xolotl`",
            ),
            (
                "no-engine.yaml",
                "name: q\ncategory: WORK\n",
                "carries no `engine:` key",
            ),
            ("empty.yaml", "# only a comment, no keys\n", "holds no keys"),
        ] {
            let row = write_fixture(&dir, name, body);
            let error = apply_llama_row(&config, &row).expect_err("this target must refuse");
            assert!(error.contains(needle), "{name}: {error}");
            assert!(
                error.contains(name),
                "the reason must name the target: {error}"
            );
            assert_eq!(
                std::fs::read_to_string(&row).expect("read back"),
                body,
                "{name} bytes changed"
            );
        }
        let missing = dir.join("never-written.yaml");
        let error = apply_llama_row(&config, &missing).expect_err("a missing target must refuse");
        assert!(error.contains("does not exist"), "{error}");
        assert!(error.contains("never-written.yaml"), "{error}");
        let wedged = dir.join("wedged.yaml");
        std::fs::create_dir(&wedged).expect("dir as row");
        let error =
            apply_llama_row(&config, &wedged).expect_err("an unreadable target must refuse");
        assert!(error.contains("cannot read target row"), "{error}");
        assert!(
            publish_residues(&dir).is_empty(),
            "a refusal creates no temp and no incident copy"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn llama_failed_publish_restores_original_bytes_and_cleans_the_temp() {
        let dir = crate::testutil::temp_dir("import-llama-fail");
        let config = write_fixture(
            &dir,
            "config.yaml",
            "model: D:/Models/m.gguf\ncontext: 4096\n",
        );
        let body = "# header\nengine: llama\nmodel: D:/Models/m.gguf\n";
        let row = write_fixture(&dir, "row.yaml", body);
        writeback::arm_post_write_corrupt(&row, false);
        let error =
            apply_llama_row(&config, &row).expect_err("the armed seam must fail the publish");
        assert!(error.contains("post-write validation failed"), "{error}");
        assert!(
            error.contains("row.yaml"),
            "the reason must name the target: {error}"
        );
        assert_eq!(
            std::fs::read_to_string(&row).expect("read back"),
            body,
            "the restore must leave the original bytes exactly"
        );
        let temps: Vec<String> = dir_entries(&dir)
            .into_iter()
            .filter(|name| name.ends_with(".sh.tmp"))
            .collect();
        assert!(temps.is_empty(), "no temp survives the failure: {temps:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn llama_manifest_extra_passthrough(section: &str) -> bool {
        section.lines().any(|line| {
            if !line.starts_with('|') {
                return false;
            }
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            if cells.len() < 4 {
                return false;
            }
            cells[2].eq_ignore_ascii_case("passthrough")
                && cells[3]
                    .split('`')
                    .skip(1)
                    .step_by(2)
                    .any(|token| token.trim() == "extra_args:")
        })
    }

    fn llama_mapper_drift(
        entries: &[KnobMap],
        manifest: &str,
        policy_knobs: &[&str],
        flag_table: &[(&str, &str)],
        replace_keys: &[&str],
        preserve_keys: &[&str],
    ) -> Vec<String> {
        let mut errors = Vec::new();
        let section = manifest_section(manifest, "llama");
        let typed = match manifest_strata_typed(&section) {
            Ok(typed) => typed,
            Err(error) => return vec![error],
        };
        let extra_passthrough = llama_manifest_extra_passthrough(&section);
        for entry in entries {
            match entry.profile_key {
                "name" | "model" => {
                    if entry.row_key != entry.profile_key {
                        errors.push(format!(
                            "row identity mapping `{}` targets `{}`, not `{}`",
                            entry.profile_key, entry.row_key, entry.profile_key
                        ));
                    }
                }
                "extra_args" => {
                    if entry.row_key != "extra_args" {
                        errors.push(format!(
                            "mapper maps passthrough key `extra_args` to `{}`, not `extra_args`",
                            entry.row_key
                        ));
                    }
                    if !extra_passthrough {
                        errors.push(
                            "manifest does not declare passthrough `extra_args:`".to_string(),
                        );
                    }
                    if !policy_knobs.contains(&entry.row_key) {
                        errors.push(format!(
                            "mapper target `{}` is not in the llama policy knob table",
                            entry.row_key
                        ));
                    }
                }
                key => {
                    if !policy_knobs.contains(&entry.row_key) {
                        errors.push(format!(
                            "mapper target `{}` is not in the llama policy knob table",
                            entry.row_key
                        ));
                    }
                    match typed.get(key) {
                        Some(target) if target.as_str() == entry.row_key => {}
                        Some(target) => errors.push(format!(
                            "manifest maps `{key}` to `{target}`, mapper targets `{}`",
                            entry.row_key
                        )),
                        None => errors.push(format!(
                            "manifest does not declare typed llama knob `{key}` -> `{}`",
                            entry.row_key
                        )),
                    }
                }
            }
        }
        for (profile_key, target) in &typed {
            if !entries.iter().any(|entry| {
                entry.profile_key == profile_key.as_str() && entry.row_key == target.as_str()
            }) {
                errors.push(format!(
                    "manifest typed `{profile_key}` -> `{target}` has no matching mapper entry"
                ));
            }
        }
        for (key, flag) in flag_table {
            if !entries
                .iter()
                .any(|entry| entry.profile_key == *key && entry.row_key == *key)
            {
                errors.push(format!(
                    "FLAG_TABLE key `{key}` (`{flag}`) has no matching identity mapper entry"
                ));
            }
        }
        for profile_key in typed.keys() {
            if profile_key != "jinja" && !flag_table.iter().any(|(key, _)| *key == profile_key) {
                errors.push(format!(
                    "manifest typed `{profile_key}` is absent from FLAG_TABLE"
                ));
            }
        }
        for &knob in policy_knobs {
            let mapped = entries.iter().any(|entry| entry.row_key == knob);
            let preserved = preserve_keys.contains(&knob);
            match (mapped, preserved) {
                (true, true) => {
                    errors.push(format!("policy knob `{knob}` is both mapped and preserved"))
                }
                (false, false) => errors.push(format!(
                    "policy knob `{knob}` has no mapper target or preserve key"
                )),
                _ => {}
            }
        }
        for entry in entries {
            if policy_knobs.contains(&entry.row_key) && !replace_keys.contains(&entry.row_key) {
                errors.push(format!(
                    "mapped typed key `{}` is not in the replace key list",
                    entry.row_key
                ));
            }
        }
        for &key in replace_keys {
            if !policy_knobs.contains(&key) {
                errors.push(format!(
                    "replace key `{key}` is not in the llama policy knob table"
                ));
            }
            if !entries.iter().any(|entry| entry.row_key == key) {
                errors.push(format!("replace key `{key}` has no mapper target"));
            }
            if preserve_keys.contains(&key) {
                errors.push(format!("replace key `{key}` is also a preserve key"));
            }
        }
        for &key in preserve_keys {
            if !policy_knobs.contains(&key) {
                errors.push(format!(
                    "preserve key `{key}` is not in the llama policy knob table"
                ));
            }
            if entries.iter().any(|entry| entry.row_key == key) {
                errors.push(format!("preserve key `{key}` has a mapper target"));
            }
        }
        errors
    }

    #[test]
    fn the_llama_mapper_matches_the_policy_knobs_manifest_and_flag_table() {
        let policy = crate::engine::policy::engine_policy("llama").expect("llama policy row");
        assert_eq!(LLAMA_LANE.engine, "llama");
        assert_eq!(LLAMA_LANE.harness_owned, &["host", "port"]);
        assert_eq!(LLAMA_LANE.launcher_only, &[] as &[&str]);
        assert!(LLAMA_LANE.stale_prefix.is_none());
        assert_eq!(
            policy.extra_words.map(|contract| contract.yaml_key),
            Some("extra_args"),
            "the policy extra-word door owns the `extra_args` key"
        );
        let mut mapper_keys: Vec<&str> = LLAMA_LANE
            .mapped
            .iter()
            .map(|entry| entry.profile_key)
            .collect();
        mapper_keys.extend(LLAMA_LANE.harness_owned.iter().copied());
        let mut launcher_keys = LLAMA_LAUNCHER_KEYS.to_vec();
        mapper_keys.sort_unstable();
        launcher_keys.sort_unstable();
        assert_eq!(
            mapper_keys, launcher_keys,
            "the lane must cover exactly the launcher key set: mapped plus harness_owned"
        );
        let errors = llama_mapper_drift(
            LLAMA_LANE.mapped,
            ENGINE_KNOBS_MANIFEST,
            policy.knobs,
            crate::engine::llama::FLAG_TABLE,
            LLAMA_LANE.replace_keys,
            LLAMA_LANE.preserve_keys,
        );
        assert!(errors.is_empty(), "mapper drift: {errors:#?}");
    }

    #[test]
    fn an_injected_llama_mapper_drift_fails_the_parity_check() {
        let policy = crate::engine::policy::engine_policy("llama").expect("llama policy row");
        let flags: Vec<(&str, &str)> = crate::engine::llama::FLAG_TABLE.to_vec();
        let check = |entries: &[KnobMap],
                     manifest: &str,
                     knobs: &[&str],
                     flags: &[(&str, &str)],
                     replace: &[&str],
                     preserve: &[&str]| {
            llama_mapper_drift(entries, manifest, knobs, flags, replace, preserve)
        };
        let mut drifted = LLAMA_LANE.mapped.to_vec();
        for entry in &mut drifted {
            if entry.profile_key == "context" {
                entry.row_key = "context_drifted";
            }
        }
        let errors = check(
            &drifted,
            ENGINE_KNOBS_MANIFEST,
            policy.knobs,
            &flags,
            LLAMA_LANE.replace_keys,
            LLAMA_LANE.preserve_keys,
        );
        assert!(
            errors.iter().any(|error| error.contains("context_drifted")),
            "a changed mapper target must fail parity: {errors:#?}"
        );
        let mut dropped = LLAMA_LANE.mapped.to_vec();
        dropped.retain(|entry| entry.profile_key != "extra_args");
        let errors = check(
            &dropped,
            ENGINE_KNOBS_MANIFEST,
            policy.knobs,
            &flags,
            LLAMA_LANE.replace_keys,
            LLAMA_LANE.preserve_keys,
        );
        assert!(
            errors.iter().any(|error| error.contains("extra_args")),
            "a dropped passthrough mapping must fail parity: {errors:#?}"
        );
        let without_ngl: Vec<&str> = policy
            .knobs
            .iter()
            .copied()
            .filter(|knob| *knob != "ngl")
            .collect();
        let errors = check(
            LLAMA_LANE.mapped,
            ENGINE_KNOBS_MANIFEST,
            &without_ngl,
            &flags,
            LLAMA_LANE.replace_keys,
            LLAMA_LANE.preserve_keys,
        );
        assert!(
            errors.iter().any(|error| error.contains("ngl")),
            "a missing policy knob must fail parity: {errors:#?}"
        );
        let without_context: Vec<(&str, &str)> = flags
            .iter()
            .copied()
            .filter(|(key, _)| *key != "context")
            .collect();
        let errors = check(
            LLAMA_LANE.mapped,
            ENGINE_KNOBS_MANIFEST,
            policy.knobs,
            &without_context,
            LLAMA_LANE.replace_keys,
            LLAMA_LANE.preserve_keys,
        );
        assert!(
            errors.iter().any(|error| error.contains("context")),
            "a FLAG_TABLE key removed from the table must fail parity: {errors:#?}"
        );
        let mut extra_flag = flags.clone();
        extra_flag.push(("flag_drift", "--flag-drift"));
        let errors = check(
            LLAMA_LANE.mapped,
            ENGINE_KNOBS_MANIFEST,
            policy.knobs,
            &extra_flag,
            LLAMA_LANE.replace_keys,
            LLAMA_LANE.preserve_keys,
        );
        assert!(
            errors.iter().any(|error| error.contains("flag_drift")),
            "an unmapped FLAG_TABLE key must fail parity: {errors:#?}"
        );
        let manifest = ENGINE_KNOBS_MANIFEST.replace("`context:`", "`context_drifted:`");
        let errors = check(
            LLAMA_LANE.mapped,
            &manifest,
            policy.knobs,
            &flags,
            LLAMA_LANE.replace_keys,
            LLAMA_LANE.preserve_keys,
        );
        assert!(
            errors.iter().any(|error| error.contains(
                "manifest maps `context` to `context_drifted`, mapper targets `context`"
            )),
            "a changed manifest typed target must fail parity: {errors:#?}"
        );
        let manifest = ENGINE_KNOBS_MANIFEST.replace("| `context` | typed | `context:` |\n", "");
        let errors = check(
            LLAMA_LANE.mapped,
            &manifest,
            policy.knobs,
            &flags,
            LLAMA_LANE.replace_keys,
            LLAMA_LANE.preserve_keys,
        );
        assert!(
            errors.iter().any(|error| error.contains("context")),
            "a removed manifest typed row must fail parity: {errors:#?}"
        );
        let manifest = ENGINE_KNOBS_MANIFEST.replace(
            "`extra_args:` (reviewed denylist)",
            "`args_extra:` (reviewed denylist)",
        );
        let errors = check(
            LLAMA_LANE.mapped,
            &manifest,
            policy.knobs,
            &flags,
            LLAMA_LANE.replace_keys,
            LLAMA_LANE.preserve_keys,
        );
        assert!(
            errors.iter().any(|error| error.contains("extra_args")),
            "a changed manifest passthrough target must fail parity: {errors:#?}"
        );
        let manifest = ENGINE_KNOBS_MANIFEST.replace(
            "`context:`",
            "`context:`\n| `context_drift` | typed | `context_drift:` |",
        );
        let errors = check(
            LLAMA_LANE.mapped,
            &manifest,
            policy.knobs,
            &flags,
            LLAMA_LANE.replace_keys,
            LLAMA_LANE.preserve_keys,
        );
        assert!(
            errors.iter().any(|error| error.contains("context_drift")),
            "an extra manifest typed row must fail parity: {errors:#?}"
        );
        let mut missing_replace = LLAMA_LANE.replace_keys.to_vec();
        missing_replace.retain(|key| *key != "context");
        let errors = check(
            LLAMA_LANE.mapped,
            ENGINE_KNOBS_MANIFEST,
            policy.knobs,
            &flags,
            &missing_replace,
            LLAMA_LANE.preserve_keys,
        );
        assert!(
            errors.iter().any(|error| error.contains("context")),
            "a replace key missing from the named list must fail parity: {errors:#?}"
        );
        let mut missing_preserve = LLAMA_LANE.preserve_keys.to_vec();
        missing_preserve.retain(|key| *key != "llama_server_exe");
        let errors = check(
            LLAMA_LANE.mapped,
            ENGINE_KNOBS_MANIFEST,
            policy.knobs,
            &flags,
            LLAMA_LANE.replace_keys,
            &missing_preserve,
        );
        assert!(
            errors
                .iter()
                .any(|error| error.contains("llama_server_exe")),
            "a preserve key missing from the named list must fail parity: {errors:#?}"
        );
        let mut overlap = LLAMA_LANE.preserve_keys.to_vec();
        overlap.push("context");
        let errors = check(
            LLAMA_LANE.mapped,
            ENGINE_KNOBS_MANIFEST,
            policy.knobs,
            &flags,
            LLAMA_LANE.replace_keys,
            &overlap,
        );
        assert!(
            errors.iter().any(|error| error.contains("context")),
            "a preserve key overlapping a mapped target must fail parity: {errors:#?}"
        );
    }

    #[test]
    fn the_llama_emit_and_apply_do_not_emit_context_on_other_lanes() {
        assert!(
            !xolotl_header(std::path::Path::new("profile.json")).contains("context"),
            "the xolotl header must never emit context"
        );
        let dir = crate::testutil::temp_dir("import-xolotl-lane");
        let profile = write_fixture(
            &dir,
            "profile.json",
            r#"{"exe": "C:\\Xolotl\\x.exe", "model_name": "m"}"#,
        );
        let yaml = xolotl_yaml(&profile).expect("xolotl imports");
        assert!(
            yaml.lines().all(|line| !line.starts_with("context:")),
            "the xolotl emit must never emit a context field: {yaml}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    const BASALT_CONFIG: &str = r#"{
        "version": 2,
        "server": {
            "host": "0.0.0.0",
            "port": 8080
        },
        "engine": {
            "expert-cache": "auto",
            "prefill": "auto:8192",
            "prefill-cpu-share": 0.6,
            "resident-experts": true,
            "vram-reserve-mib": 3072,
            "conversation-cache-mib": 2048,
            "conversation-cache-disk-mib": 4096
        },
        "models": [{
            "model": "D:/Models/new.basalt",
            "alias": "new-alias",
            "gpu": 1,
            "parallel": 4,
            "vision": "dynamic",
            "max-context": 262144,
            "kv": "int8",
            "temperature": 0.7,
            "top_p": 0.9,
            "answer-room": "auto",
            "idle-unload": 60,
            "fit-max-tokens": true
        }]
    }"#;

    fn basalt_validated_row(dir: &Path, yaml: &str) -> Result<(), String> {
        let (mut map, problems) = parse_flat_yaml(yaml);
        assert!(
            problems.is_empty(),
            "emitted yaml must scan clean: {problems:?}"
        );
        let weights = dir.join("m.basalt");
        std::fs::write(&weights, b"w").expect("weights");
        let python = dir.join("python.exe");
        std::fs::write(&python, b"p").expect("python");
        let engine = dir.join("basalt-engine.exe");
        std::fs::write(&engine, b"e").expect("engine");
        map.insert("model".to_string(), weights.to_string_lossy().into_owned());
        map.entry("serve_model".to_string())
            .or_insert_with(|| "basalt-test".to_string());
        map.insert(
            "basalt_python".to_string(),
            python.to_string_lossy().into_owned(),
        );
        map.insert("basalt_cwd".to_string(), dir.to_string_lossy().into_owned());
        map.insert(
            "basalt_exe".to_string(),
            engine.to_string_lossy().into_owned(),
        );
        map.insert("vram_gb".to_string(), "10.0".to_string());
        map.insert("cost".to_string(), "fixed".to_string());
        map.insert("category".to_string(), "WORK".to_string());
        let entry = crate::model::ModelEntry::from_flat(&map, "basalt-test")
            .map_err(|error| error.to_string())?;
        crate::engine::basalt::validate_row(&entry)
            .map(|_| ())
            .map_err(|error| error.into_engine_error().to_string())
    }

    #[test]
    fn basalt_v2_config_maps_typed_legs_verified_engine_args_and_drops_harness_keys() {
        let dir = crate::testutil::temp_dir("import-basalt-map");
        let config = write_fixture(&dir, "config.json", BASALT_CONFIG);
        let yaml = basalt_yaml(&config).expect("basalt import");
        let expected_fields = [
            "engine: basalt\n",
            "model: D:/Models/new.basalt\n",
            "serve_model: new-alias\n",
            "basalt_parallel: 4\n",
            "basalt_vision: dynamic\n",
            "basalt_sampling: {\"answer-room\":\"auto\",\"temperature\":0.7,\"top-p\":0.9}\n",
            "basalt_engine_args: --conversation-cache-disk-mib, 4096, --conversation-cache-mib, 2048, --expert-cache, auto, --kv, int8, --max-context, 262144, --prefill, auto:8192, --prefill-cpu-share, 0.6, --resident-experts, --vram-reserve-mib, 3072\n",
        ];
        for field in expected_fields {
            assert!(
                yaml.contains(field),
                "missing emitted field `{field}` in:\n{yaml}"
            );
        }
        assert!(
            yaml.contains(
                "# harness-owned, dropped (bind, port, GPU, residency, memory budget, and harness-owned server flags are harness-forced): models[0].fit-max-tokens, models[0].gpu, models[0].idle-unload, server.host, server.port\n"
            ),
            "dropped keys must be named by name: {yaml}"
        );
        assert!(
            !yaml.contains("host:") && !yaml.contains("port:") && !yaml.contains("gpu:"),
            "harness-owned keys must never be emitted: {yaml}"
        );
        assert!(
            !yaml.contains("8080") && !yaml.contains("0.0.0.0"),
            "dropped values must never be emitted: {yaml}"
        );
        basalt_validated_row(&dir, &yaml).expect("emitted Basalt row validates");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn basalt_sampling_map_accepts_the_door_and_refuses_bad_values_by_name() {
        let dir = crate::testutil::temp_dir("import-basalt-sampling");
        let all = write_fixture(
            &dir,
            "all.json",
            r#"{"version":2,"models":[{"model":"D:/Models/m.basalt",
                "temperature":0.7,"top_p":0.9,"top-k":20,"min-p":0.05,
                "presence_penalty":0.1,"frequency-penalty":0.2,
                "repetition_penalty":1.1,"penalty-last-n":64,"seed":7,
                "reasoning_budget_tokens":2048,"thinking-loop-tokens":64,
                "answer-room":"auto"}]}"#,
        );
        let yaml = basalt_yaml(&all).expect("sampling map");
        let expected = "basalt_sampling: {\"answer-room\":\"auto\",\"frequency-penalty\":0.2,\"min-p\":0.05,\"penalty-last-n\":64,\"presence-penalty\":0.1,\"reasoning-budget-tokens\":2048,\"repetition-penalty\":1.1,\"seed\":7,\"temperature\":0.7,\"thinking-loop-tokens\":64,\"top-k\":20,\"top-p\":0.9}\n";
        assert!(
            yaml.contains(expected),
            "canonical sampling map missing: {yaml}"
        );
        basalt_validated_row(&dir, &yaml).expect("sampling map validates");
        let _ = std::fs::remove_dir_all(&dir);

        let dir = crate::testutil::temp_dir("import-basalt-sampling-refuse");
        let bad_bodies = [
            (
                r#"{"version":2,"models":[{"model":"m.basalt","temperature":"hot"}]}"#,
                "temperature",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","answer-room":true}]}"#,
                "answer-room",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","answer-room":false}]}"#,
                "answer-room",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","answer-room":2048.5}]}"#,
                "answer-room",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","answer-room":-3}]}"#,
                "answer-room",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","answer-room":"never"}]}"#,
                "answer-room",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","answer-room":"2048"}]}"#,
                "answer-room",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","top-p":0.9,"top_p":0.5}]}"#,
                "top-p",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","reasoning-effort":"high"}]}"#,
                "reasoning-effort",
            ),
        ];
        for (index, (body, needle)) in bad_bodies.iter().enumerate() {
            let config = write_fixture(&dir, &format!("bad-{index}.json"), body);
            let error = basalt_yaml(&config).expect_err("bad sampling must refuse");
            assert!(
                error.contains("basalt_sampling") && error.contains(needle),
                "bad sampling refused blind: {error}"
            );
        }
        let unknown = write_fixture(
            &dir,
            "unknown.json",
            r#"{"version":2,"models":[{"model":"m.basalt","mystery":1}]}"#,
        );
        let yaml = basalt_yaml(&unknown).expect("unknown key reports not mapped");
        assert!(
            yaml.contains(
                "# not mapped: models[0].mystery (no verified Basalt engine argv flag)\n"
            ),
            "unknown model key must be reported with its reason: {yaml}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn basalt_engine_args_map_verified_forms_and_refuse_forbidden_or_malformed_flags() {
        let dir = crate::testutil::temp_dir("import-basalt-args");
        let config = write_fixture(
            &dir,
            "forms.json",
            r#"{"version":2,"models":[{"model":"D:/Models/m.basalt",
                "max-context":262144,"kv":"int8"}],
                "engine":{"prefill-cpu-share":0.6,"resident-experts":true,
                "peer-reserve-mib":16,"control-vector-layer-range":["1","3"],
                "mmap-experts":true,"expert-cache":"auto","yarn-ext-factor":-1.0}}"#,
        );
        let yaml = basalt_yaml(&config).expect("verified engine args");
        let expected = "basalt_engine_args: --control-vector-layer-range, 1, 3, --expert-cache, auto, --kv, int8, --max-context, 262144, --mmap-experts, --peer-reserve-mib, 16, --prefill-cpu-share, 0.6, --resident-experts, --yarn-ext-factor=-1.0\n";
        assert!(yaml.contains(expected), "engine argv mapping wrong: {yaml}");
        basalt_validated_row(&dir, &yaml).expect("engine args validate");

        let false_switch = write_fixture(
            &dir,
            "false.json",
            r#"{"version":2,"models":[{"model":"m.basalt"}],"engine":{"resident-experts":false}}"#,
        );
        let yaml = basalt_yaml(&false_switch).expect("false switch is a no-op");
        assert!(
            yaml.lines()
                .all(|line| !line.starts_with("basalt_engine_args:")),
            "false switch must emit no engine arg: {yaml}"
        );
        assert!(
            yaml.contains("engine.resident-experts (false switch emits no engine argument)"),
            "false switch must be reported honestly: {yaml}"
        );
        let unknown = write_fixture(
            &dir,
            "unknown.json",
            r#"{"version":2,"models":[{"model":"m.basalt"}],"engine":{"mystery":"x"}}"#,
        );
        let yaml = basalt_yaml(&unknown).expect("unknown engine key reports");
        assert!(
            yaml.contains("engine.mystery (no verified Basalt engine argv flag)"),
            "unknown engine key must be reported with its reason: {yaml}"
        );

        let bad_values = [
            (
                r#"{"version":2,"models":[{"model":"m.basalt","max-context":"8k"}]}"#,
                "max-context",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","max-context":true}]}"#,
                "max-context",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","kv":["int8"]}]}"#,
                "kv",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","conversation-cache-mib":-1}]}"#,
                "conversation-cache-mib",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt"}],"engine":{"prefill-cpu-share":"hot"}}"#,
                "prefill-cpu-share",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt"}],"engine":{"peer-reserve-mib":[1,2]}}"#,
                "peer-reserve-mib",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt"}],"engine":{"control-vector-layer-range":[1]}}"#,
                "control-vector-layer-range",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt"}],"engine":{"drafter":"bogus"}}"#,
                "drafter",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt"}],"engine":{"expert-cache":"has space"}}"#,
                "expert-cache",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt"}],"engine":{"expert-cache":"--verbose"}}"#,
                "expert-cache",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","parallel":0}]}"#,
                "basalt_parallel",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","parallel":9}]}"#,
                "basalt_parallel",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","parallel":"two"}]}"#,
                "basalt_parallel",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","parallel":true}]}"#,
                "basalt_parallel",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","parallel":2,"max-running":3}]}"#,
                "slot keys",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","vision":"bogus"}]}"#,
                "basalt_vision",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","vision":true}]}"#,
                "basalt_vision",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt","vision":-1}]}"#,
                "basalt_vision",
            ),
        ];
        for (index, (body, needle)) in bad_values.iter().enumerate() {
            let config = write_fixture(&dir, &format!("bad-value-{index}.json"), body);
            let error = basalt_yaml(&config).expect_err("bad engine value must refuse");
            assert!(error.contains(needle), "bad value refused blind: {error}");
        }
        for (body, flag, owner) in [
            (
                r#"{"version":2,"models":[{"model":"m.basalt"}],"engine":{"grammar":"on"}}"#,
                "--grammar",
                "grammar enforcement is a request-time decision, not launch argv",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt"}],"engine":{"debug":true}}"#,
                "--debug",
                "log discipline is harness-owned",
            ),
            (
                r#"{"version":2,"models":[{"model":"m.basalt"}],"engine":{"api-key":"sk-secret"}}"#,
                "--api-key",
                "request authentication is harness-owned",
            ),
        ] {
            let config = write_fixture(&dir, "forbidden.json", body);
            let error = basalt_yaml(&config).expect_err("forbidden engine arg must refuse");
            assert!(
                error.contains(flag) && error.contains(owner),
                "forbidden flag must carry the policy owner sentence: {error}"
            );
            assert!(!error.contains("sk-secret"), "secret value leaked: {error}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn basalt_server_only_options_refuse_and_server_options_never_map_as_engine_doors() {
        let dir = crate::testutil::temp_dir("import-basalt-server-options");
        let row_body = "name: m\nengine: basalt\nserve_model: m\nbasalt_python: p\n";
        let row = write_fixture(&dir, "row.yaml", row_body);
        let mut overlap: Vec<&str> = BASALT_ARG_DOORS
            .iter()
            .map(|door| door.name)
            .filter(|name| basalt_server_option(name).is_some())
            .collect();
        overlap.sort_unstable();
        assert_eq!(
            overlap,
            [
                "gpu",
                "gpu-mode",
                "gpu-share",
                "grammar",
                "kv-pool",
                "max-running",
                "model",
                "more-samplers",
                "seed",
                "temperature",
                "top-k",
                "top-p",
                "vision",
            ],
            "server-option names must be audited against every engine door"
        );
        for (tag, body, qualified) in [
            (
                "engine-more-samplers",
                r#"{"version":2,"engine":{"more-samplers":"on"},"models":[{"model":"m.basalt"}]}"#,
                "engine.more-samplers",
            ),
            (
                "model-more-samplers",
                r#"{"version":2,"models":[{"model":"m.basalt","more-samplers":"on"}]}"#,
                "models[0].more-samplers",
            ),
        ] {
            let config = write_fixture(&dir, &format!("{tag}.json"), body);
            let error = basalt_yaml(&config).expect_err("server-only option must refuse");
            assert!(
                error.contains(qualified)
                    && error.contains("more-samplers")
                    && error.contains("server option"),
                "{tag}: server-only option refused blind: {error}"
            );
            assert!(
                apply_basalt_row(&config, &row).is_err(),
                "{tag}: apply must refuse"
            );
            assert_eq!(
                std::fs::read_to_string(&row).expect("read back"),
                row_body,
                "{tag}: refusal wrote to the row"
            );
        }
        let server = write_fixture(
            &dir,
            "server.json",
            r#"{"version":2,"server":{"more-samplers":"on"},"models":[{"model":"m.basalt"}]}"#,
        );
        let yaml = basalt_yaml(&server).expect("server option reports");
        assert!(
            yaml.contains("server.more-samplers (server option has no row door)"),
            "server.more-samplers must be reported honestly: {yaml}"
        );
        assert!(
            !yaml.contains("--more-samplers")
                && yaml
                    .lines()
                    .all(|line| !line.starts_with("basalt_engine_args:")),
            "server-only option must not emit an engine door: {yaml}"
        );
        let entry_options = write_fixture(
            &dir,
            "entry-options.json",
            r#"{"version":2,
                "engine":{"kv-pool":"on","gpu-mode":"peer","gpu-share":"0,1"},
                "models":[{"model":"m.basalt","kv-pool":"on",
                    "gpu-mode":"peer","gpu-share":"0,1"}]}"#,
        );
        let yaml = basalt_yaml(&entry_options).expect("entry server options report");
        for name in [
            "engine.kv-pool",
            "engine.gpu-mode",
            "engine.gpu-share",
            "models[0].kv-pool",
            "models[0].gpu-mode",
            "models[0].gpu-share",
        ] {
            assert!(
                yaml.contains(&format!("{name} (server option has no row door)")),
                "server option `{name}` must be reported unmapped: {yaml}"
            );
        }
        assert!(
            !yaml.contains("--kv-pool")
                && !yaml.contains("--gpu-mode")
                && !yaml.contains("--gpu-share")
                && yaml
                    .lines()
                    .all(|line| !line.starts_with("basalt_engine_args:")),
            "entry server options must not map as engine doors: {yaml}"
        );
        assert!(
            publish_residues(&dir).is_empty(),
            "server option refusals leave no residues"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn basalt_normalized_alias_keys_emit_serve_model_and_duplicate_spellings_refuse() {
        let dir = crate::testutil::temp_dir("import-basalt-alias");
        for (tag, body, alias) in [
            (
                "title",
                r#"{"version":2,"models":[{"model":"D:/Models/m.basalt","Alias":"foo"}]}"#,
                "foo",
            ),
            (
                "dash",
                r#"{"version":2,"models":[{"model":"D:/Models/m.basalt","--alias":"bar"}]}"#,
                "bar",
            ),
        ] {
            let config = write_fixture(&dir, &format!("{tag}.json"), body);
            let yaml = basalt_yaml(&config).expect("normalized alias maps");
            assert!(
                yaml.contains(&format!("serve_model: {alias}\n")),
                "{tag}: normalized alias must emit serve_model: {yaml}"
            );
            assert!(
                !yaml.contains("# not mapped:"),
                "{tag}: normalized alias must not also be reported unmapped: {yaml}"
            );
        }
        let model_only = write_fixture(
            &dir,
            "normalized-model.json",
            r#"{"version":2,"models":[{"Model":"D:/Models/m.basalt"}]}"#,
        );
        let error = basalt_yaml(&model_only).expect_err("model key is exact");
        assert!(
            error.contains("model") && error.contains("non-empty string"),
            "normalized model key alone must refuse: {error}"
        );
        let duplicate_model = write_fixture(
            &dir,
            "duplicate-model.json",
            r#"{"version":2,"models":[{"model":"D:/Models/a.basalt","Model":"D:/Models/b.basalt"}]}"#,
        );
        let error = basalt_yaml(&duplicate_model).expect_err("duplicate model refuses");
        assert!(
            error.contains("model") && error.contains("spelled twice"),
            "duplicate normalized model spelling must refuse by name: {error}"
        );
        let row_body = "name: m\nengine: basalt\nserve_model: m\nbasalt_python: p\n";
        let row = write_fixture(&dir, "row.yaml", row_body);
        for (tag, body, second_spelling) in [
            (
                "duplicate-title",
                r#"{"version":2,"models":[{"model":"m.basalt","alias":"a","Alias":"b"}]}"#,
                "Alias",
            ),
            (
                "duplicate-dash",
                r#"{"version":2,"models":[{"model":"m.basalt","alias":"a","--alias":"b"}]}"#,
                "--alias",
            ),
        ] {
            let config = write_fixture(&dir, &format!("{tag}.json"), body);
            let error = basalt_yaml(&config).expect_err("duplicate normalized alias refuses");
            assert!(
                error.contains("alias")
                    && error.contains("spelled twice")
                    && error.contains(second_spelling),
                "{tag}: duplicate alias refused blind: {error}"
            );
            assert!(
                apply_basalt_row(&config, &row).is_err(),
                "{tag}: apply must refuse"
            );
            assert_eq!(
                std::fs::read_to_string(&row).expect("read back"),
                row_body,
                "{tag}: refusal wrote to the row"
            );
        }
        let blank_alias = write_fixture(
            &dir,
            "blank-alias.json",
            r#"{"version":2,"models":[{"model":"m.basalt","--alias":" "}]}"#,
        );
        let error = basalt_yaml(&blank_alias).expect_err("blank alias refuses");
        assert!(
            error.contains("--alias") && error.contains("non-empty string"),
            "normalized alias value validation must name the spelling: {error}"
        );
        assert!(
            publish_residues(&dir).is_empty(),
            "alias refusals leave no residues"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn basalt_header_copy_forward_and_model_guidance_matches_the_mapper() {
        let dir = crate::testutil::temp_dir("import-basalt-header");
        let config = write_fixture(
            &dir,
            "config.json",
            r#"{"version":2,"models":[{"model":"D:/Models/m.basalt","alias":"a"}]}"#,
        );
        let yaml = basalt_yaml(&config).expect("header renders");
        assert!(
            yaml.contains(
                "and `name` from\n# the row you are replacing; `model` is emitted from the config's\n# `models[0].model` and replaced by `--apply`."
            ),
            "header must copy name only and state model comes from models[0].model: {yaml}"
        );
        assert!(
            !yaml.contains("`name`/`model`"),
            "header must not tell the operator to copy model: {yaml}"
        );
        assert!(
            yaml.contains("`model` names the .basalt weights\n# file."),
            "header must still describe model: {yaml}"
        );
        assert!(yaml.contains("model: D:/Models/m.basalt\n"), "{yaml}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn basalt_reader_strips_bom_and_comments_outside_quoted_strings() {
        let dir = crate::testutil::temp_dir("import-basalt-reader");
        let body = "\u{feff}{\n  // leading comment\n  \"version\": 2,\n  \"models\": [{\n    // model comment\n    \"model\": \"D://Models/new.basalt\",\n    \"alias\": \"alias//name\",\n    \"max-context\": 4096\n  }]\n}\n// trailing comment\n";
        let config = write_fixture(&dir, "config.json", body);
        let yaml = basalt_yaml(&config).expect("bom, comments, and quoted // read");
        assert!(
            yaml.contains("model: D://Models/new.basalt\n"),
            "quoted model path must stay verbatim: {yaml}"
        );
        assert!(
            yaml.contains("serve_model: alias//name\n"),
            "quoted alias string must stay verbatim: {yaml}"
        );
        assert!(
            yaml.contains("basalt_engine_args: --max-context, 4096\n"),
            "after comments the engine door must parse: {yaml}"
        );
        assert!(
            !yaml.contains("leading comment")
                && !yaml.contains("model comment")
                && !yaml.contains("trailing comment"),
            "comments outside strings must be ignored: {yaml}"
        );
        let stripped =
            basalt_strip_comments("{\"model\": \"a//b\", \"alias\": \"c\\\"//d\"} // tail")
                .expect("quote branch strips only outside strings");
        assert!(
            stripped.contains("\"a//b\""),
            "quoted model string was altered: {stripped}"
        );
        assert!(
            stripped.contains("\"c\\\"//d\""),
            "escaped quote before // in a string was altered: {stripped}"
        );
        assert!(
            !stripped.contains("tail"),
            "outside comment was not blanked: {stripped}"
        );
        let parsed: serde_json::Value =
            serde_json::from_str(&stripped).expect("comment-blanked JSON parses");
        assert_eq!(parsed["model"], "a//b");
        assert_eq!(parsed["alias"], "c\"//d");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn basalt_drops_harness_keys_without_leaking_their_values() {
        let dir = crate::testutil::temp_dir("import-basalt-drop");
        let config = write_fixture(
            &dir,
            "config.json",
            r#"{"version":2,
                "server":{"host":"198.51.100.7","port":65535,"api-key":"sk-server-secret"},
                "engine":{"gpu":"999","idle-unload":4321},
                "models":[{"model":"D:/Models/m.basalt","alias":"m","gpu":777,
                    "idle-unload":4321,"fit-max-tokens":true,"api-key":"sk-model-secret"}]}"#,
        );
        let yaml = basalt_yaml(&config).expect("harness keys drop");
        let row = write_fixture(&dir, "row.yaml", "name: m\nengine: basalt\n");
        let outcome = apply_basalt_row(&config, &row).expect("apply drops");
        let text = std::fs::read_to_string(&row).expect("read back");
        for needle in [
            "198.51.100.7",
            "65535",
            "sk-server-secret",
            "999",
            "4321",
            "777",
            "sk-model-secret",
        ] {
            assert!(
                !yaml.contains(needle),
                "dropped value leaked to yaml: {needle}"
            );
            assert!(
                !text.contains(needle),
                "dropped value leaked to row: {needle}"
            );
            assert!(
                !outcome.to_string().contains(needle),
                "dropped value leaked to summary: {needle}"
            );
        }
        for name in [
            "server.host",
            "server.port",
            "server.api-key",
            "models[0].gpu",
            "models[0].idle-unload",
            "models[0].fit-max-tokens",
            "models[0].api-key",
            "engine.gpu",
            "engine.idle-unload",
        ] {
            assert!(
                yaml.contains(name),
                "dropped `{name}` must be named: {yaml}"
            );
        }
        assert!(
            !text.contains("gpu:") && !text.contains("idle-unload:"),
            "{text}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn basalt_apply_preserves_row_only_and_scheduling_bytes_and_deletes_stale_basalt_keys() {
        let dir = crate::testutil::temp_dir("import-basalt-apply");
        let config = write_fixture(&dir, "config.json", BASALT_CONFIG);
        let row = write_fixture(
            &dir,
            "row.yaml",
            "# operator header\nname: basalt-test\nengine: basalt # rendered\n\
             category: WORK\nvram_gb: 67.0\ncost: greedy\nload_timeout: 1200\n\
             launch_only_with_at_least_vram_free: 60\nmin_turn: 30\n\
             model: D:/Models/old.basalt\nserve_model: old-alias\n\
             basalt_python: C:/Basalt/.venv/python.exe # preserve verbatim\n\
             basalt_cwd: C:/Basalt # preserve verbatim\n\
             basalt_exe: C:/Basalt/bin/basalt.exe # preserve verbatim\n\
             basalt_parallel: 1\nbasalt_vision: off\n\
             basalt_sampling: {\"temperature\":1.0}\n\
             basalt_engine_args: --old\n\
             basalt_retired: 7\nbasalt_config: C:/old/config.json\n\
             unrelated_note: keep me # inline\n",
        );
        let outcome = apply_basalt_row(&config, &row).expect("basalt applies");
        assert!(
            !outcome.unchanged && !outcome.serve_model_absent,
            "{outcome:?}"
        );
        assert_eq!(outcome.changed, 6, "six emitted lines moved: {outcome:?}");
        assert_eq!(
            outcome.removed, 2,
            "stale basalt_config and basalt_retired deleted: {outcome:?}"
        );
        let text = std::fs::read_to_string(&row).expect("read back");
        let (map, problems) = parse_flat_yaml(&text);
        assert!(
            problems.is_empty(),
            "merged row must scan clean: {problems:?}"
        );
        assert_eq!(map.get("engine").map(String::as_str), Some("basalt"));
        assert_eq!(map.get("category").map(String::as_str), Some("WORK"));
        assert_eq!(map.get("vram_gb").map(String::as_str), Some("67.0"));
        assert_eq!(map.get("cost").map(String::as_str), Some("greedy"));
        assert_eq!(map.get("load_timeout").map(String::as_str), Some("1200"));
        assert_eq!(
            map.get("launch_only_with_at_least_vram_free")
                .map(String::as_str),
            Some("60")
        );
        assert_eq!(map.get("min_turn").map(String::as_str), Some("30"));
        assert_eq!(
            map.get("model").map(String::as_str),
            Some("D:/Models/new.basalt")
        );
        assert_eq!(
            map.get("serve_model").map(String::as_str),
            Some("new-alias")
        );
        assert_eq!(map.get("basalt_parallel").map(String::as_str), Some("4"));
        assert_eq!(
            map.get("basalt_vision").map(String::as_str),
            Some("dynamic")
        );
        assert_eq!(
            map.get("basalt_sampling").map(String::as_str),
            Some("{\"answer-room\":\"auto\",\"temperature\":0.7,\"top-p\":0.9}")
        );
        assert!(map.contains_key("basalt_engine_args"));
        assert!(!map.contains_key("basalt_retired") && !map.contains_key("basalt_config"));
        for preserved in [
            "basalt_python: C:/Basalt/.venv/python.exe # preserve verbatim\n",
            "basalt_cwd: C:/Basalt # preserve verbatim\n",
            "basalt_exe: C:/Basalt/bin/basalt.exe # preserve verbatim\n",
            "unrelated_note: keep me # inline\n",
            "# operator header\n",
            "engine: basalt # rendered\n",
        ] {
            assert!(
                text.contains(preserved),
                "row bytes changed for `{preserved}`: {text}"
            );
        }
        assert!(
            publish_residues(&dir).is_empty(),
            "clean apply leaves no temp and no incident copy"
        );
        let again = apply_basalt_row(&config, &row).expect("fixed point");
        assert!(
            again.unchanged,
            "second apply must be a fixed point: {again:?}"
        );
        assert_eq!(again.changed, 0);
        assert_eq!(again.removed, 0);
        assert_eq!(std::fs::read_to_string(&row).expect("read back"), text);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn basalt_apply_keeps_serve_model_when_alias_is_absent_and_preserves_row_only_paths() {
        let dir = crate::testutil::temp_dir("import-basalt-apply-no-alias");
        let config = write_fixture(
            &dir,
            "config.json",
            r#"{"version":2,"models":[{"model":"D:/Models/new.basalt"}]}"#,
        );
        let body = "name: m\nengine: basalt\nmodel: D:/Models/old.basalt\n\
                    serve_model: row-own # keep\n\
                    basalt_python: C:/p/python.exe # keep verbatim\n\
                    basalt_cwd: C:/Basalt # keep verbatim\n\
                    basalt_exe: C:/Basalt/bin/basalt.exe # keep verbatim\n\
                    basalt_parallel: 3\nbasalt_config: C:/old.json\n\
                    basalt_stale: 1\n";
        let row = write_fixture(&dir, "row.yaml", body);
        let outcome = apply_basalt_row(&config, &row).expect("applies");
        assert!(outcome.serve_model_absent, "{outcome:?}");
        assert!(
            outcome
                .to_string()
                .contains("profile declared no alias; serve_model was not replaced"),
            "the summary must name the alias rule: {outcome}"
        );
        let text = std::fs::read_to_string(&row).expect("read back");
        assert!(text.contains("serve_model: row-own # keep\n"));
        assert!(text.contains("basalt_python: C:/p/python.exe # keep verbatim\n"));
        assert!(text.contains("basalt_cwd: C:/Basalt # keep verbatim\n"));
        assert!(text.contains("basalt_exe: C:/Basalt/bin/basalt.exe # keep verbatim\n"));
        assert!(text.contains("model: D:/Models/new.basalt\n"));
        assert!(!text.contains("basalt_parallel:") && !text.contains("basalt_config:"));
        assert!(!text.contains("basalt_stale:"));
        assert!(!text.contains("# not mapped: alias is absent"), "{text}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn basalt_refusals_name_the_reason_and_write_nothing() {
        let dir = crate::testutil::temp_dir("import-basalt-refuse");
        let valid_source = write_fixture(
            &dir,
            "valid.json",
            r#"{"version":2,"models":[{"model":"D:/Models/m.basalt"}]}"#,
        );
        let row_body = "name: m\nengine: basalt\nserve_model: m\nbasalt_python: p\n";
        let row = write_fixture(&dir, "row.yaml", row_body);
        let bad_sources = [
            (
                "v1",
                r#"{"version":1,"server":{"host":"127.0.0.1","port":8080}}"#,
                "Basalt requires v2 config",
            ),
            (
                "v1-shape",
                r#"{"server":{"host":"127.0.0.1"}}"#,
                "Basalt requires v2 config",
            ),
            (
                "v3",
                r#"{"version":3,"models":[{"model":"m.basalt"}]}"#,
                "this is a v3 config; this Basalt reads v2",
            ),
            (
                "version-text",
                r#"{"version":"2","models":[{"model":"m.basalt"}]}"#,
                "`version` must be a whole number",
            ),
            (
                "version-bool",
                r#"{"version":true,"models":[{"model":"m.basalt"}]}"#,
                "`version` must be a whole number",
            ),
            ("empty", "", "is not valid JSON"),
            ("malformed", "{", "is not valid JSON"),
            ("array", "[]", "is not a JSON object config"),
            ("no-models", r#"{"version":2}"#, "Basalt requires v2 config"),
            (
                "empty-models",
                r#"{"version":2,"models":[]}"#,
                "`models` must be a list",
            ),
            (
                "models-not-list",
                r#"{"version":2,"models":{}}"#,
                "`models` must be a list",
            ),
            (
                "models-not-object",
                r#"{"version":2,"models":[7]}"#,
                "`models` must be a list",
            ),
            (
                "model-missing",
                r#"{"version":2,"models":[{"alias":"x"}]}"#,
                "`model` must be a non-empty string",
            ),
            (
                "model-blank",
                r#"{"version":2,"models":[{"model":" "}]}"#,
                "`model` must be a non-empty string",
            ),
            (
                "model-number",
                r#"{"version":2,"models":[{"model":7}]}"#,
                "`model` must be a non-empty string",
            ),
            (
                "alias-blank",
                r#"{"version":2,"models":[{"model":"m.basalt","alias":" "}]}"#,
                "alias must be a non-empty string",
            ),
            (
                "alias-number",
                r#"{"version":2,"models":[{"model":"m.basalt","alias":7}]}"#,
                "alias must be a non-empty string",
            ),
            (
                "server-not-object",
                r#"{"version":2,"server":[],"models":[{"model":"m.basalt"}]}"#,
                "`server` must be an object",
            ),
            (
                "engine-not-object",
                r#"{"version":2,"engine":[],"models":[{"model":"m.basalt"}]}"#,
                "`engine` must be an object",
            ),
            (
                "unexpected-top",
                r#"{"version":2,"extra":1,"models":[{"model":"m.basalt"}]}"#,
                "unexpected top-level key `extra`",
            ),
            (
                "v-key",
                r#"{"version":2,"v":1,"models":[{"model":"m.basalt"}]}"#,
                "Basalt requires v2 config",
            ),
            (
                "duplicate-sampling",
                r#"{"version":2,"models":[{"model":"m.basalt","top-p":0.9,"top_p":0.5}]}"#,
                "top-p",
            ),
            (
                "foreign-sampling",
                r#"{"version":2,"models":[{"model":"m.basalt","tfs":0.5}]}"#,
                "tfs",
            ),
            (
                "forbidden-engine",
                r#"{"version":2,"models":[{"model":"m.basalt"}],"engine":{"grammar":"on"}}"#,
                "grammar enforcement is a request-time decision",
            ),
        ];
        for (tag, body, needle) in bad_sources {
            let config = write_fixture(&dir, &format!("{tag}.json"), body);
            let error = basalt_yaml(&config).expect_err("bad config must refuse");
            assert!(error.contains(needle), "{tag}: refused blind: {error}");
            assert!(
                apply_basalt_row(&config, &row).is_err(),
                "{tag}: apply must refuse too"
            );
            assert_eq!(
                std::fs::read_to_string(&row).expect("read back"),
                row_body,
                "{tag}: refusal wrote to the row"
            );
        }
        let missing = dir.join("missing.json");
        let error = basalt_yaml(&missing).expect_err("missing config refuses");
        assert!(
            error.contains("cannot read") && error.contains("missing.json"),
            "{error}"
        );
        let unreadable = dir.join("as-directory.json");
        std::fs::create_dir(&unreadable).expect("directory config");
        let error = basalt_yaml(&unreadable).expect_err("directory config refuses");
        assert!(error.contains("cannot read"), "{error}");
        assert!(apply_basalt_row(&unreadable, &row).is_err());
        assert_eq!(std::fs::read_to_string(&row).expect("read back"), row_body);
        assert!(
            publish_residues(&dir).is_empty(),
            "refusals leave no residues"
        );

        // A wrong-target refusal and missing target leave the bytes unchanged.
        for (tag, body, needle) in [
            (
                "other-engine",
                "name: q\nengine: strata\n",
                "not a basalt row: its engine is `strata`",
            ),
            (
                "no-engine",
                "name: q\ncategory: WORK\n",
                "carries no `engine:` key",
            ),
            (
                "dup",
                "engine: basalt\nmodel: a\nmodel: b\n",
                "duplicate key `model`",
            ),
            (
                "junk",
                "engine: basalt\nnot a row line\n",
                "not a `key: value`",
            ),
            ("empty", "# comment only\n", "holds no keys"),
        ] {
            let target = write_fixture(&dir, &format!("{tag}.yaml"), body);
            let error = apply_basalt_row(&valid_source, &target).expect_err("target refuses");
            assert!(error.contains(needle), "{tag}: {error}");
            assert_eq!(std::fs::read_to_string(&target).expect("read back"), body);
        }
        let gone = dir.join("gone.yaml");
        let error = apply_basalt_row(&valid_source, &gone).expect_err("missing target refuses");
        assert!(error.contains("does not exist"), "{error}");
        let wedged = dir.join("wedged.yaml");
        std::fs::create_dir(&wedged).expect("directory target");
        let error =
            apply_basalt_row(&valid_source, &wedged).expect_err("unreadable target refuses");
        assert!(error.contains("cannot read target row"), "{error}");
        assert!(
            publish_residues(&dir).is_empty(),
            "refusals leave no residues"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn basalt_failed_publish_restores_original_bytes_and_cleans_the_temp() {
        let dir = crate::testutil::temp_dir("import-basalt-fail");
        let config = write_fixture(
            &dir,
            "config.json",
            r#"{"version":2,"models":[{"model":"D:/Models/m.basalt","alias":"changed"}]}"#,
        );
        let body = "# header\nengine: basalt\nmodel: D:/Models/m.basalt\n";
        let row = write_fixture(&dir, "row.yaml", body);
        writeback::arm_post_write_corrupt(&row, false);
        let error =
            apply_basalt_row(&config, &row).expect_err("the armed seam must fail the publish");
        assert!(error.contains("post-write validation failed"), "{error}");
        assert!(error.contains("row.yaml"), "{error}");
        assert_eq!(std::fs::read_to_string(&row).expect("read back"), body);
        let temps: Vec<String> = dir_entries(&dir)
            .into_iter()
            .filter(|name| name.ends_with(".sh.tmp"))
            .collect();
        assert!(temps.is_empty(), "no temp survives the failure: {temps:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn basalt_manifest_typed(section: &str) -> Result<BTreeMap<String, String>, String> {
        let mut typed = BTreeMap::new();
        for line in section.lines() {
            if !line.starts_with('|') {
                continue;
            }
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            if cells.len() < 4 || !cells[2].eq_ignore_ascii_case("typed") {
                continue;
            }
            let key_cell = cells[1];
            if key_cell.is_empty() || key_cell == "Key/flag" || key_cell.starts_with('-') {
                continue;
            }
            let key_cell_text = key_cell.trim_matches('`');
            let row_token = cells[3]
                .split('`')
                .skip(1)
                .step_by(2)
                .find(|token| token.ends_with(':'))
                .ok_or_else(|| format!("typed manifest row `{key_cell}` has no row key"))?;
            let row_key = row_token.trim_end_matches(':');
            if key_cell_text == "sampling defaults and generation budgets" {
                typed.insert("sampling".to_string(), row_key.to_string());
                continue;
            }
            let keys: Vec<String> = key_cell
                .split(',')
                .map(|key| key.trim().trim_matches('`').to_string())
                .collect();
            if let Some(prefix) = row_key.strip_suffix('*') {
                for key in keys {
                    let row = if key == "max-running" {
                        "basalt_parallel".to_string()
                    } else {
                        format!("{prefix}{key}")
                    };
                    typed.insert(key, row);
                }
            } else if let [key] = keys.as_slice() {
                typed.insert(key.clone(), row_key.to_string());
            } else {
                return Err(format!(
                    "typed manifest row `{key_cell}` names one row key for {} profile keys",
                    keys.len()
                ));
            }
        }
        Ok(typed)
    }

    fn basalt_manifest_engine_args(section: &str) -> bool {
        section.lines().any(|line| {
            if !line.starts_with('|') {
                return false;
            }
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            cells.len() >= 4
                && cells[2].eq_ignore_ascii_case("passthrough")
                && cells[3]
                    .split('`')
                    .skip(1)
                    .step_by(2)
                    .any(|token| token.trim() == "basalt_engine_args:")
        })
    }

    fn basalt_mapper_drift(
        entries: &[KnobMap],
        manifest: &str,
        policy_knobs: &[&str],
        preserve_keys: &[&str],
        stale_prefix: Option<&str>,
    ) -> Vec<String> {
        let mut errors = Vec::new();
        let section = manifest_section(manifest, "basalt");
        let typed = match basalt_manifest_typed(&section) {
            Ok(typed) => typed,
            Err(error) => return vec![error],
        };
        let engine_args_declared = basalt_manifest_engine_args(&section);
        let manifest_expected = [
            ("python", "basalt_python"),
            ("cwd", "basalt_cwd"),
            ("exe", "basalt_exe"),
            ("max-running", "basalt_parallel"),
            ("vision", "basalt_vision"),
            ("sampling", "basalt_sampling"),
        ];
        for (key, row) in manifest_expected {
            match typed.get(key) {
                Some(actual) if actual == row => {}
                Some(actual) => errors.push(format!(
                    "manifest typed `{key}` maps to `{actual}`, expected `{row}`"
                )),
                None => errors.push(format!("manifest does not declare typed `{key}`")),
            }
        }
        for entry in entries {
            match entry.profile_key {
                "engine" | "max-context" | "kv" => {
                    if entry.row_key != "basalt_engine_args" {
                        errors.push(format!(
                            "mapper maps engine arg `{}` to `{}`, not `basalt_engine_args`",
                            entry.profile_key, entry.row_key
                        ));
                    }
                    if !engine_args_declared {
                        errors.push(
                            "manifest does not declare passthrough `basalt_engine_args:`"
                                .to_string(),
                        );
                    }
                }
                "model" | "alias" => {
                    let expected = if entry.profile_key == "model" {
                        "model"
                    } else {
                        "serve_model"
                    };
                    if entry.row_key != expected {
                        errors.push(format!(
                            "identity mapping `{}` targets `{}`, not `{expected}`",
                            entry.profile_key, entry.row_key
                        ));
                    }
                }
                "parallel" | "max-running" => {
                    if entry.row_key != "basalt_parallel" {
                        errors.push(format!(
                            "slot mapping `{}` targets `{}`, not `basalt_parallel`",
                            entry.profile_key, entry.row_key
                        ));
                    }
                }
                "vision" => {
                    if entry.row_key != "basalt_vision" {
                        errors.push(format!(
                            "vision mapping targets `{}`, not `basalt_vision`",
                            entry.row_key
                        ));
                    }
                }
                key if BASALT_SAMPLING_KEYS.contains(&key) => {
                    if entry.row_key != "basalt_sampling" {
                        errors.push(format!(
                            "sampling mapping `{key}` targets `{}`, not `basalt_sampling`",
                            entry.row_key
                        ));
                    }
                }
                other => errors.push(format!("unexpected Basalt mapper profile key `{other}`")),
            }
            if entry.row_key.starts_with("basalt_") && !policy_knobs.contains(&entry.row_key) {
                errors.push(format!(
                    "mapper target `{}` is not in the basalt policy knob table",
                    entry.row_key
                ));
            }
        }
        for entry in entries {
            if BASALT_SAMPLING_KEYS.contains(&entry.profile_key) && !typed.contains_key("sampling")
            {
                errors.push(format!(
                    "manifest sampling typed row is absent for `{}`",
                    entry.profile_key
                ));
            }
        }
        for (profile_key, target) in &typed {
            match profile_key.as_str() {
                "sampling" => {
                    if !entries.iter().any(|entry| {
                        BASALT_SAMPLING_KEYS.contains(&entry.profile_key)
                            && entry.row_key == target.as_str()
                    }) {
                        errors.push(format!(
                            "manifest sampling target `{target}` has no matching mapper entry"
                        ));
                    }
                }
                "python" | "cwd" | "exe" => {
                    if !preserve_keys.contains(&target.as_str()) {
                        errors.push(format!(
                            "manifest typed `{profile_key}` -> `{target}` is not preserved"
                        ));
                    }
                }
                key => {
                    if !entries.iter().any(|entry| {
                        (entry.profile_key == key
                            || (key == "max-running" && entry.profile_key == "parallel"))
                            && entry.row_key == target.as_str()
                    }) {
                        errors.push(format!(
                            "manifest typed `{profile_key}` -> `{target}` has no matching mapper entry"
                        ));
                    }
                }
            }
        }
        for &knob in policy_knobs {
            let mapped = entries.iter().any(|entry| entry.row_key == knob);
            let preserved = preserve_keys.contains(&knob);
            if !mapped && !preserved {
                errors.push(format!(
                    "policy knob `{knob}` has no mapper target or preserve key"
                ));
            }
        }
        for &key in &[
            "basalt_python",
            "basalt_cwd",
            "basalt_exe",
            "model",
            "serve_model",
        ] {
            if !preserve_keys.contains(&key) {
                errors.push(format!("preserve list misses required row key `{key}`"));
            }
        }
        if preserve_keys.contains(&"basalt_parallel")
            || preserve_keys.contains(&"basalt_vision")
            || preserve_keys.contains(&"basalt_engine_args")
            || preserve_keys.contains(&"basalt_sampling")
        {
            errors.push("a mapped basalt_* target overlaps the preserve list".to_string());
        }
        for &key in preserve_keys {
            if key.starts_with("basalt_") && entries.iter().any(|e| e.row_key == key) {
                errors.push(format!("preserve key `{key}` has a mapper target"));
            }
        }
        if stale_prefix != Some("basalt_") {
            errors.push(format!(
                "stale prefix must be `basalt_`, got {stale_prefix:?}"
            ));
        }
        errors
    }

    fn basalt_door_drift(doors: &[BasaltArgDoor]) -> Vec<String> {
        let mut errors = Vec::new();
        let mut seen = BTreeSet::new();
        for door in doors {
            if door.name.is_empty()
                || door.name.starts_with('-')
                || door.name.contains('_')
                || door.name.chars().any(char::is_whitespace)
            {
                errors.push(format!(
                    "door `{}` is not a normalized long option name",
                    door.name
                ));
            }
            if !seen.insert(door.name) {
                errors.push(format!("door `{}` is declared twice", door.name));
            }
        }
        let required = [
            ("max-context", BasaltArgForm::Value, BasaltArgKind::Int64),
            ("kv", BasaltArgForm::Value, BasaltArgKind::String),
            ("expert-cache", BasaltArgForm::Value, BasaltArgKind::Custom),
            ("prefill", BasaltArgForm::Value, BasaltArgKind::Custom),
            (
                "prefill-cpu-share",
                BasaltArgForm::Value,
                BasaltArgKind::F64,
            ),
            (
                "resident-experts",
                BasaltArgForm::Switch,
                BasaltArgKind::Custom,
            ),
            (
                "vram-reserve-mib",
                BasaltArgForm::Value,
                BasaltArgKind::Int32,
            ),
            (
                "conversation-cache-mib",
                BasaltArgForm::Value,
                BasaltArgKind::CountMib,
            ),
            (
                "conversation-cache-disk-mib",
                BasaltArgForm::Value,
                BasaltArgKind::CountMib,
            ),
            (
                "control-vector-layer-range",
                BasaltArgForm::Two,
                BasaltArgKind::Custom,
            ),
            (
                "peer-reserve-mib",
                BasaltArgForm::List,
                BasaltArgKind::Custom,
            ),
        ];
        for (name, form, kind) in required {
            match doors.iter().find(|door| door.name == name) {
                Some(door) if door.form == form && door.kind == kind => {}
                Some(door) => errors.push(format!(
                    "door `{name}` has form/kind {:?}/{:?}, expected {form:?}/{kind:?}",
                    door.form, door.kind
                )),
                None => errors.push(format!("verified door `{name}` is missing")),
            }
        }
        errors
    }

    fn basalt_manifest_engine_args_row_passthrough(section: &str) -> bool {
        section.lines().any(|line| {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            cells.len() >= 4
                && cells[2].eq_ignore_ascii_case("passthrough")
                && cells[3].contains("basalt_engine_args:")
        })
    }

    fn basalt_sampling_validate(dir: &Path, keys: &[&str]) -> Result<(), String> {
        let mut map = serde_json::Map::new();
        for key in keys {
            let value = if *key == "answer-room" {
                serde_json::json!("auto")
            } else if matches!(*key, "top-k" | "penalty-last-n" | "seed") {
                serde_json::json!(7)
            } else if matches!(*key, "reasoning-budget-tokens" | "thinking-loop-tokens") {
                serde_json::json!(64)
            } else {
                serde_json::json!(0.5)
            };
            map.insert((*key).to_string(), value);
        }
        let text = serde_json::to_string(&serde_json::Value::Object(map)).expect("json");
        let yaml = format!(
            "engine: basalt\nmodel: {}\nserve_model: m\nbasalt_python: {}\n\
             basalt_cwd: {}\nbasalt_exe: {}\nvram_gb: 10.0\ncost: fixed\n\
             basalt_sampling: {text}\n",
            dir.join("m.basalt").display(),
            dir.join("python.exe").display(),
            dir.display(),
            dir.join("basalt-engine.exe").display()
        );
        basalt_validated_row(dir, &yaml)
    }

    #[test]
    fn the_basalt_parity_tables_match_the_policy_manifest_and_engine_tables() {
        let dir = crate::testutil::temp_dir("import-basalt-parity");
        std::fs::write(dir.join("m.basalt"), b"w").expect("weights");
        std::fs::write(dir.join("python.exe"), b"p").expect("python");
        std::fs::write(dir.join("basalt-engine.exe"), b"e").expect("engine");
        let policy = crate::engine::policy::engine_policy("basalt").expect("basalt policy row");
        assert_eq!(BASALT_LANE.engine, "basalt");
        assert_eq!(BASALT_LANE.stale_prefix, Some("basalt_"));
        assert_eq!(
            BASALT_LANE.harness_owned,
            &["host", "port", "gpu", "idle-unload", "fit-max-tokens"]
        );
        assert_eq!(
            BASALT_LANE.preserve_keys,
            &[
                "basalt_python",
                "basalt_cwd",
                "basalt_exe",
                "model",
                "serve_model"
            ]
        );
        assert_eq!(BASALT_LANE.replace_keys, &[] as &[&str]);
        assert_eq!(
            policy.extra_words.map(|contract| contract.yaml_key),
            Some("basalt_engine_args"),
        );
        let errors = basalt_mapper_drift(
            BASALT_LANE.mapped,
            ENGINE_KNOBS_MANIFEST,
            policy.knobs,
            BASALT_LANE.preserve_keys,
            BASALT_LANE.stale_prefix,
        );
        assert!(errors.is_empty(), "basalt mapper drift: {errors:#?}");
        let section = manifest_section(ENGINE_KNOBS_MANIFEST, "basalt");
        assert!(basalt_manifest_engine_args_row_passthrough(&section));
        let door_errors = basalt_door_drift(BASALT_ARG_DOORS);
        assert!(
            door_errors.is_empty(),
            "basalt door drift: {door_errors:#?}"
        );
        assert_eq!(BASALT_ARG_DOORS.len(), 152, "v0.9.0 engine flags count");
        const {
            assert!(
                crate::engine::basalt::MAX_RUNNING_MIN == 1
                    && crate::engine::basalt::MAX_RUNNING_MAX == 8
            );
        }
        basalt_sampling_validate(&dir, BASALT_SAMPLING_KEYS)
            .expect("every modeled sampling key validates in the Basalt row door");
        let mut foreign = BASALT_SAMPLING_KEYS.to_vec();
        foreign.push("smuggled");
        let error = basalt_sampling_validate(&dir, &foreign)
            .expect_err("a foreign sampling key must fail the row door");
        assert!(
            error.contains("basalt_sampling") && error.contains("smuggled"),
            "{error}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn injected_basalt_mapper_manifest_policy_and_door_drift_fails_parity() {
        let policy = crate::engine::policy::engine_policy("basalt").expect("basalt policy row");
        let check = |entries: &[KnobMap],
                     manifest: &str,
                     knobs: &[&str],
                     preserve: &[&str],
                     prefix: Option<&str>| {
            basalt_mapper_drift(entries, manifest, knobs, preserve, prefix)
        };
        let mut drifted = BASALT_LANE.mapped.to_vec();
        for entry in &mut drifted {
            if entry.profile_key == "parallel" {
                entry.row_key = "basalt_parallel_drifted";
            }
        }
        let errors = check(
            &drifted,
            ENGINE_KNOBS_MANIFEST,
            policy.knobs,
            BASALT_LANE.preserve_keys,
            BASALT_LANE.stale_prefix,
        );
        assert!(
            errors.iter().any(|error| error.contains("basalt_parallel")),
            "a drifted mapper target must fail parity: {errors:#?}"
        );
        let mut dropped_manifest = ENGINE_KNOBS_MANIFEST.to_string();
        dropped_manifest = dropped_manifest.replace(
            "| `python`, `cwd`, `exe`, `max-running`, `vision` | typed | `basalt_*:` row keys |",
            "| `python`, `cwd`, `exe`, `max-running`, `vision`, `extra` | typed | `basalt_*:` row keys |",
        );
        let errors = check(
            BASALT_LANE.mapped,
            &dropped_manifest,
            policy.knobs,
            BASALT_LANE.preserve_keys,
            BASALT_LANE.stale_prefix,
        );
        assert!(
            errors.iter().any(|error| error.contains("extra")),
            "manifest typed drift must fail parity: {errors:#?}"
        );
        let without_vision: Vec<&str> = policy
            .knobs
            .iter()
            .copied()
            .filter(|knob| *knob != "basalt_vision")
            .collect();
        let errors = check(
            BASALT_LANE.mapped,
            ENGINE_KNOBS_MANIFEST,
            &without_vision,
            BASALT_LANE.preserve_keys,
            BASALT_LANE.stale_prefix,
        );
        assert!(
            errors.iter().any(|error| error.contains("basalt_vision")),
            "a removed policy knob must fail parity: {errors:#?}"
        );
        let mut missing_preserve = BASALT_LANE.preserve_keys.to_vec();
        missing_preserve.retain(|key| *key != "basalt_exe");
        let errors = check(
            BASALT_LANE.mapped,
            ENGINE_KNOBS_MANIFEST,
            policy.knobs,
            &missing_preserve,
            BASALT_LANE.stale_prefix,
        );
        assert!(
            errors.iter().any(|error| error.contains("basalt_exe")),
            "missing preserve key must fail parity: {errors:#?}"
        );
        let errors = check(
            BASALT_LANE.mapped,
            ENGINE_KNOBS_MANIFEST,
            policy.knobs,
            BASALT_LANE.preserve_keys,
            Some("wrong_"),
        );
        assert!(
            errors.iter().any(|error| error.contains("stale prefix")),
            "wrong stale prefix must fail parity: {errors:#?}"
        );
        let mut doors = BASALT_ARG_DOORS.to_vec();
        for door in &mut doors {
            if door.name == "max-context" {
                door.form = BasaltArgForm::Switch;
            }
        }
        let errors = basalt_door_drift(&doors);
        assert!(
            errors.iter().any(|error| error.contains("max-context")),
            "door form drift must fail parity: {errors:#?}"
        );
        doors.push(BasaltArgDoor {
            name: "max-context",
            form: BasaltArgForm::Value,
            kind: BasaltArgKind::Int64,
        });
        let errors = basalt_door_drift(&doors);
        assert!(
            errors.iter().any(|error| error.contains("declared twice")),
            "duplicate door drift must fail parity: {errors:#?}"
        );
    }

    fn maya_base_config(dir: &Path) -> serde_json::Map<String, serde_json::Value> {
        let tokenizer = dir.join("tokenizer");
        std::fs::create_dir_all(&tokenizer).expect("tokenizer dir");
        std::fs::write(tokenizer.join("vocab.json"), b"{}").expect("vocab");
        std::fs::write(dir.join("maya.exe"), b"e").expect("engine");
        std::fs::write(dir.join("python.exe"), b"p").expect("python probe");
        serde_json::json!({
            "exe": dir.join("maya.exe").to_string_lossy().into_owned(),
            "args": ["--glm-pack", "pack", "--max-context", "131072"],
            "cwd": dir.to_string_lossy().into_owned(),
            "tokenizer": tokenizer.to_string_lossy().into_owned(),
            "model_name": "maya-test",
            "gpu": [0],
            "log": dir.join("maya.log").to_string_lossy().into_owned(),
        })
        .as_object()
        .cloned()
        .expect("object fixture")
    }

    fn maya_write_config(
        dir: &Path,
        config: &serde_json::Map<String, serde_json::Value>,
    ) -> std::path::PathBuf {
        let path = dir.join("maya.json");
        std::fs::write(
            &path,
            serde_json::to_string(&serde_json::Value::Object(config.clone())).expect("json"),
        )
        .expect("config");
        path
    }

    fn maya_vision_assets(dir: &Path) -> (serde_json::Value, [std::path::PathBuf; 3]) {
        let files = [
            dir.join("maya-vision.exe"),
            dir.join("mmproj.gguf"),
            dir.join("vision.gguf"),
        ];
        for file in &files {
            std::fs::write(file, b"v").expect("vision asset");
        }
        (
            serde_json::json!({
                "exe": files[0].to_string_lossy().into_owned(),
                "mmproj": files[1].to_string_lossy().into_owned(),
                "model": files[2].to_string_lossy().into_owned(),
                "gpu": true,
            }),
            files,
        )
    }

    fn maya_refusal_case(
        dir: &Path,
        config: &serde_json::Map<String, serde_json::Value>,
        needles: &[&str],
    ) {
        let path = maya_write_config(dir, config);
        let before = std::fs::read(&path).expect("config bytes");
        let error = maya_yaml(&path).expect_err("config must refuse");
        for needle in needles {
            assert!(
                error.contains(needle),
                "expected `{needle}` in import refusal: {error}"
            );
        }
        assert_eq!(
            std::fs::read(&path).expect("config bytes"),
            before,
            "refusal rewrote the config file"
        );
        let row = dir.join("refusal-row.yaml");
        let row_body = "# keep\nname: maya-test\nengine: maya\nload_timeout: 900\n";
        std::fs::write(&row, row_body).expect("row");
        let error = apply_maya_row(&path, &row).expect_err("apply must refuse");
        for needle in needles {
            assert!(
                error.contains(needle),
                "expected `{needle}` in apply refusal: {error}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(&row).expect("row"),
            row_body,
            "apply refusal changed row bytes"
        );
        let _ = std::fs::remove_file(&row);
        assert!(
            publish_residues(dir).is_empty(),
            "refusal left temp or backup residues"
        );
    }

    fn maya_validate_emitted(
        dir: &Path,
        map: &BTreeMap<String, String>,
        alias: &str,
        with_overlay: bool,
    ) -> Result<(), String> {
        let mut row = map.clone();
        row.insert(
            "maya_python".to_string(),
            dir.join("python.exe").to_string_lossy().into_owned(),
        );
        row.insert("maya_cwd".to_string(), dir.to_string_lossy().into_owned());
        row.entry("cost".to_string())
            .or_insert_with(|| "greedy".to_string());
        if !with_overlay {
            row.remove("maya_vision");
        }
        let entry =
            crate::model::ModelEntry::from_flat(&row, alias).map_err(|error| error.to_string())?;
        crate::engine::maya::validate_row(&entry)
            .map(|_| ())
            .map_err(|error| error.into_engine_error().to_string())
    }

    #[test]
    fn maya_config_emits_envelope_vision_conflict_and_load_timeout_floor() {
        let dir = crate::testutil::temp_dir("import-maya-emit");
        let mut config = maya_base_config(&dir);
        let (vision, files) = maya_vision_assets(&dir);
        config.insert("vision".to_string(), vision);
        config.insert(
            "env".to_string(),
            serde_json::json!({"HY4_DENSE_MAX": "8192", "SOME_FUTURE_SETTING": 1}),
        );
        let config_path = maya_write_config(&dir, &config);
        let before = std::fs::read(&config_path).expect("config bytes");
        let config_mtime = std::fs::metadata(&config_path)
            .expect("config metadata")
            .modified()
            .ok();
        let yaml = maya_yaml(&config_path).expect("maya config imports");
        assert!(
            yaml.starts_with(&format!(
                "# maya template row rendered by `simpleharn import maya {}`.\n",
                config_path.display()
            )),
            "header wrong: {yaml}"
        );
        assert!(yaml.contains("engine: maya\n"), "{yaml}");
        assert!(yaml.contains("serve_model: maya-test\n"), "{yaml}");
        assert!(
            yaml.contains(&format!("maya_config: {}\n", config_path.display())),
            "{yaml}"
        );
        assert!(yaml.contains("load_timeout: 300\n"), "{yaml}");
        let overlay = format!(
            "maya_vision: exe={} mmproj={} model={} gpu=true\n",
            files[0].display(),
            files[1].display(),
            files[2].display()
        );
        assert!(yaml.contains(&overlay), "overlay missing: {yaml}");
        assert!(
            yaml.contains(
                "# conflict: maya_vision conflicts with the config's own vision object: \
                 remove one; harness refuses silent precedence\n"
            ),
            "named conflict warning missing: {yaml}"
        );
        assert!(
            yaml.contains("Copy `maya_python:` and `maya_cwd:`"),
            "{yaml}"
        );
        assert!(
            yaml.contains("native engine binary"),
            "header must say exe is not the interpreter: {yaml}"
        );
        assert!(
            !yaml.lines().any(|line| line.starts_with("maya_python:")),
            "maya_python must stay row-only guidance: {yaml}"
        );
        assert!(
            !yaml.lines().any(|line| line.starts_with("maya_cwd:")),
            "maya_cwd must stay row-only guidance: {yaml}"
        );
        let (map, problems) = parse_flat_yaml(&yaml);
        assert!(
            problems.is_empty(),
            "emitted envelope must scan clean: {problems:?}"
        );
        assert_eq!(map.len(), 5, "envelope keys only: {map:?}");
        for key in [
            "engine",
            "serve_model",
            "maya_config",
            "load_timeout",
            "maya_vision",
        ] {
            assert!(
                map.contains_key(key),
                "missing envelope key `{key}`: {map:?}"
            );
        }
        assert_eq!(map.get("load_timeout").map(String::as_str), Some("300"));
        assert_eq!(
            std::fs::read(&config_path).expect("config bytes"),
            before,
            "emit rewrote the L1 config file"
        );
        assert_eq!(
            std::fs::metadata(&config_path)
                .expect("config metadata")
                .modified()
                .ok(),
            config_mtime,
            "emit touched the L1 config mtime"
        );
        assert!(publish_residues(&dir).is_empty());
        maya_validate_emitted(&dir, &map, "maya-test", false)
            .expect("config-side doors pass without the overlay");
        let conflict = maya_validate_emitted(&dir, &map, "maya-test", true)
            .expect_err("unchanged config vision conflicts with emitted overlay");
        assert!(
            conflict.contains("maya_vision") && conflict.contains("precedence"),
            "emitted overlay must conflict through the Maya door: {conflict}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maya_config_without_vision_emits_no_overlay_or_conflict() {
        let dir = crate::testutil::temp_dir("import-maya-no-vision");
        let config_path = maya_write_config(&dir, &maya_base_config(&dir));
        let yaml = maya_yaml(&config_path).expect("maya config imports");
        assert!(yaml.contains("load_timeout: 300\n"), "{yaml}");
        assert!(
            !yaml.lines().any(|line| line.starts_with("maya_vision:")),
            "no vision block means no overlay: {yaml}"
        );
        assert!(
            !yaml.contains("# conflict:"),
            "no conflict without vision: {yaml}"
        );
        let (map, problems) = parse_flat_yaml(&yaml);
        assert!(problems.is_empty());
        assert_eq!(map.len(), 4, "envelope without vision: {map:?}");
        assert!(!map.contains_key("maya_vision"));
        maya_validate_emitted(&dir, &map, "maya-test", false)
            .expect("emitted envelope validates through the Maya door");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maya_config_env_follows_adapter_truth_and_refuses_bad_entries() {
        let dir = crate::testutil::temp_dir("import-maya-env");
        let mut config = maya_base_config(&dir);
        config.insert(
            "env".to_string(),
            serde_json::json!({
                "HY4_DENSE_MAX": "8192",
                "DS4_KEEP_THINKING": 1,
                "STRATA_GLM_CPU_LANE": true,
                "SOME_FUTURE_SETTING": "1",
            }),
        );
        let path = maya_write_config(&dir, &config);
        let before = std::fs::read(&path).expect("config bytes");
        let yaml = maya_yaml(&path).expect("legal arbitrary env names pass");
        for leaked in [
            "HY4_DENSE_MAX",
            "DS4_KEEP_THINKING",
            "STRATA_GLM_CPU_LANE",
            "SOME_FUTURE_SETTING",
            "8192",
        ] {
            assert!(
                !yaml.contains(leaked),
                "config env value or name leaked to stdout: {yaml}"
            );
        }
        assert_eq!(std::fs::read(&path).expect("config bytes"), before);

        let mut config = maya_base_config(&dir);
        config.insert("env".to_string(), serde_json::json!("PATH=x"));
        maya_refusal_case(
            &dir,
            &config,
            &["env", "must be an object of NAME=value settings"],
        );

        for name in ["", "A=B", "A\u{0}B"] {
            let mut config = maya_base_config(&dir);
            config.insert("env".to_string(), serde_json::json!({name: "x"}));
            maya_refusal_case(&dir, &config, &["env", "legal environment name"]);
        }
        for name in [
            "PATH",
            "cuda_visible_devices",
            "PYTHONPATH",
            "VIRTUAL_ENV",
            "TMPDIR",
            "LD_PRELOAD",
            "LD_AUDIT",
        ] {
            let mut config = maya_base_config(&dir);
            config.insert("env".to_string(), serde_json::json!({name: "x"}));
            maya_refusal_case(&dir, &config, &[&format!("env.{name}"), "harness-owned"]);
        }
        let mut config = maya_base_config(&dir);
        config.insert("env".to_string(), serde_json::json!({"OK": "x\u{0}y"}));
        maya_refusal_case(&dir, &config, &["env.OK", "NUL"]);
        let mut config = maya_base_config(&dir);
        config.insert(
            "env".to_string(),
            serde_json::json!({"HY4_DENSE_MAX": {"nested": true}}),
        );
        maya_refusal_case(
            &dir,
            &config,
            &["env.HY4_DENSE_MAX", "must be a string, number or boolean"],
        );
        let mut config = maya_base_config(&dir);
        config.insert("env".to_string(), serde_json::json!({"LIST": [1, 2]}));
        maya_refusal_case(
            &dir,
            &config,
            &["env.LIST", "must be a string, number or boolean"],
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maya_config_refuses_bad_config_and_shape_doors_with_named_reasons() {
        let dir = crate::testutil::temp_dir("import-maya-doors");
        let missing = dir.join("missing.json");
        let error = maya_yaml(&missing).expect_err("missing config refuses");
        assert!(
            error.contains("maya_config") && error.contains("is not an existing path"),
            "{error}"
        );
        let relative = Path::new("relative-maya.json");
        let error = maya_yaml(relative).expect_err("relative config refuses");
        assert!(
            error.contains("maya_config") && error.contains("must be an absolute path"),
            "{error}"
        );
        let directory = dir.join("config-dir");
        std::fs::create_dir(&directory).expect("config dir");
        let error = maya_yaml(&directory).expect_err("directory config refuses");
        assert!(
            error.contains("maya_config") && error.contains("is not a file"),
            "{error}"
        );
        let path = dir.join("bad-bytes.json");
        std::fs::write(&path, [0xff, 0xfe]).expect("bad bytes");
        let error = maya_yaml(&path).expect_err("non UTF-8 config refuses");
        assert!(
            error.contains("maya_config") && error.contains("is not UTF-8 JSON"),
            "{error}"
        );
        let path = dir.join("bad-json.json");
        std::fs::write(&path, "{").expect("bad json");
        let error = maya_yaml(&path).expect_err("malformed JSON refuses");
        assert!(
            error.contains("maya_config") && error.contains("is not JSON"),
            "{error}"
        );
        let path = dir.join("array.json");
        std::fs::write(&path, "[]").expect("array json");
        let error = maya_yaml(&path).expect_err("non-object config refuses");
        assert!(
            error.contains("maya_config") && error.contains("must hold a JSON object"),
            "{error}"
        );
        let bom = dir.join("bom.json");
        let bom_config = maya_base_config(&dir);
        std::fs::write(
            &bom,
            format!(
                "\u{feff}{}",
                serde_json::to_string(&serde_json::Value::Object(bom_config.clone()))
                    .expect("json")
            ),
        )
        .expect("bom config");
        let yaml = maya_yaml(&bom).expect("BOM config imports");
        assert!(yaml.contains("serve_model: maya-test\n"), "{yaml}");

        let mut config = maya_base_config(&dir);
        config.remove("model_name");
        maya_refusal_case(&dir, &config, &["model_name", "must be a non-empty string"]);
        let mut config = maya_base_config(&dir);
        config.insert("model_name".to_string(), serde_json::json!(7));
        maya_refusal_case(&dir, &config, &["model_name", "must be a non-empty string"]);
        let mut config = maya_base_config(&dir);
        config.insert("model_name".to_string(), serde_json::json!(" "));
        maya_refusal_case(&dir, &config, &["model_name", "must be a non-empty string"]);

        let mut config = maya_base_config(&dir);
        config.insert(
            "exe".to_string(),
            serde_json::json!(dir.join("absent.exe").to_string_lossy().into_owned()),
        );
        maya_refusal_case(&dir, &config, &["exe", "is not an existing path"]);
        let mut config = maya_base_config(&dir);
        config.insert(
            "cwd".to_string(),
            serde_json::json!(dir.join("maya.exe").to_string_lossy().into_owned()),
        );
        maya_refusal_case(&dir, &config, &["cwd", "is not an existing directory"]);
        let mut config = maya_base_config(&dir);
        config.insert(
            "tokenizer".to_string(),
            serde_json::json!(dir.join("absent-tokenizer").to_string_lossy().into_owned()),
        );
        maya_refusal_case(&dir, &config, &["tokenizer", "is not an existing path"]);
        let empty_tokenizer = dir.join("tokenizer-empty");
        std::fs::create_dir_all(&empty_tokenizer).expect("empty tokenizer");
        let mut config = maya_base_config(&dir);
        config.insert(
            "tokenizer".to_string(),
            serde_json::json!(empty_tokenizer.to_string_lossy().into_owned()),
        );
        maya_refusal_case(&dir, &config, &["tokenizer", "vocab.json"]);

        let mut config = maya_base_config(&dir);
        config.insert("args".to_string(), serde_json::json!({"not": "a list"}));
        maya_refusal_case(&dir, &config, &["args", "must be a list of string tokens"]);
        let mut config = maya_base_config(&dir);
        config.insert("args".to_string(), serde_json::json!(["ok", 7]));
        maya_refusal_case(&dir, &config, &["args", "must be a list of string tokens"]);
        let mut config = maya_base_config(&dir);
        config.remove("args");
        let path = maya_write_config(&dir, &config);
        assert!(maya_yaml(&path).is_ok(), "absent args is legal Maya");

        let mut config = maya_base_config(&dir);
        config.insert("log".to_string(), serde_json::json!("relative.log"));
        maya_refusal_case(&dir, &config, &["log", "must be an absolute path"]);
        let mut config = maya_base_config(&dir);
        config.insert(
            "log".to_string(),
            serde_json::json!(dir
                .join("no-parent")
                .join("maya.log")
                .to_string_lossy()
                .into_owned()),
        );
        maya_refusal_case(&dir, &config, &["log", "is not an existing path"]);

        let mut config = maya_base_config(&dir);
        config.insert("gpu".to_string(), serde_json::json!([]));
        maya_refusal_case(&dir, &config, &["gpu", "the list is empty"]);
        let mut config = maya_base_config(&dir);
        config.insert("gpu".to_string(), serde_json::json!([0, "1"]));
        maya_refusal_case(
            &dir,
            &config,
            &["gpu", "every entry must be a non-negative whole GPU index"],
        );
        for bad_gpu in [serde_json::json!(-1), serde_json::json!(true)] {
            let mut config = maya_base_config(&dir);
            config.insert("gpu".to_string(), bad_gpu);
            maya_refusal_case(
                &dir,
                &config,
                &[
                    "gpu",
                    "must be a non-negative whole GPU index or a list of them",
                ],
            );
        }

        let mut config = maya_base_config(&dir);
        config.insert("vision".to_string(), serde_json::json!("not-an-object"));
        maya_refusal_case(&dir, &config, &["vision", "must be an object"]);
        let (vision, files) = maya_vision_assets(&dir);
        let mut config = maya_base_config(&dir);
        config.insert(
            "vision".to_string(),
            serde_json::json!({
                "exe": files[0].to_string_lossy().into_owned(),
                "mmproj": dir.join("absent-mmproj.gguf").to_string_lossy().into_owned(),
                "model": files[2].to_string_lossy().into_owned(),
            }),
        );
        maya_refusal_case(&dir, &config, &["vision.mmproj", "is not an existing path"]);
        let mut config = maya_base_config(&dir);
        config.insert(
            "vision".to_string(),
            serde_json::json!({
                "mmproj": vision["mmproj"],
                "model": vision["model"],
            }),
        );
        maya_refusal_case(&dir, &config, &["exe", "must be a non-empty string"]);
        let mut config = maya_base_config(&dir);
        config.insert(
            "vision".to_string(),
            serde_json::json!({
                "exe": "relative-vision.exe",
                "mmproj": vision["mmproj"],
                "model": vision["model"],
            }),
        );
        maya_refusal_case(&dir, &config, &["vision.exe", "must be an absolute path"]);
        let mut config = maya_base_config(&dir);
        config.insert(
            "vision".to_string(),
            serde_json::json!({
                "exe": files[0].to_string_lossy().into_owned(),
                "mmproj": files[1].to_string_lossy().into_owned(),
                "model": files[2].to_string_lossy().into_owned(),
                "gpu": {"bad": true},
            }),
        );
        maya_refusal_case(&dir, &config, &["vision.gpu", "must be a boolean or"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maya_config_vision_emits_overlay_and_refuses_malformed_overlay_rules() {
        let dir = crate::testutil::temp_dir("import-maya-vision");
        let (vision, files) = maya_vision_assets(&dir);
        let mut config = maya_base_config(&dir);
        config.insert("vision".to_string(), vision.clone());
        let path = maya_write_config(&dir, &config);
        let yaml = maya_yaml(&path).expect("vision config imports");
        let expected = format!(
            "maya_vision: exe={} mmproj={} model={} gpu=true\n",
            files[0].display(),
            files[1].display(),
            files[2].display()
        );
        assert!(yaml.contains(&expected), "{yaml}");
        assert!(
            yaml.contains(
                "# conflict: maya_vision conflicts with the config's own vision object: \
                 remove one; harness refuses silent precedence\n"
            ),
            "{yaml}"
        );

        let mut config_off = maya_base_config(&dir);
        config_off.insert(
            "vision".to_string(),
            serde_json::json!({
                "exe": files[0].to_string_lossy().into_owned(),
                "mmproj": files[1].to_string_lossy().into_owned(),
                "model": files[2].to_string_lossy().into_owned(),
                "gpu": false,
            }),
        );
        let path_off = maya_write_config(&dir, &config_off);
        let yaml_off = maya_yaml(&path_off).expect("gpu false imports");
        assert!(
            yaml_off.contains(&format!(
                "maya_vision: exe={} mmproj={} model={} gpu=false\n",
                files[0].display(),
                files[1].display(),
                files[2].display()
            )),
            "{yaml_off}"
        );

        let mut config_absent_gpu = maya_base_config(&dir);
        config_absent_gpu.insert(
            "vision".to_string(),
            serde_json::json!({
                "exe": files[0].to_string_lossy().into_owned(),
                "mmproj": files[1].to_string_lossy().into_owned(),
                "model": files[2].to_string_lossy().into_owned(),
            }),
        );
        let path_absent = maya_write_config(&dir, &config_absent_gpu);
        let yaml_absent = maya_yaml(&path_absent).expect("absent gpu imports");
        assert!(
            yaml_absent.contains(&format!(
                "maya_vision: exe={} mmproj={} model={} gpu=true\n",
                files[0].display(),
                files[1].display(),
                files[2].display()
            )),
            "absent config gpu follows the overlay default on: {yaml_absent}"
        );

        let mut config_truthy = maya_base_config(&dir);
        config_truthy.insert(
            "vision".to_string(),
            serde_json::json!({
                "exe": files[0].to_string_lossy().into_owned(),
                "mmproj": files[1].to_string_lossy().into_owned(),
                "model": files[2].to_string_lossy().into_owned(),
                "gpu": "on",
            }),
        );
        let path_truthy = maya_write_config(&dir, &config_truthy);
        let yaml_truthy = maya_yaml(&path_truthy).expect("truthy string gpu imports");
        assert!(yaml_truthy.contains("gpu=true\n"), "{yaml_truthy}");

        let mut config_extra = maya_base_config(&dir);
        config_extra.insert(
            "vision".to_string(),
            serde_json::json!({
                "exe": files[0].to_string_lossy().into_owned(),
                "mmproj": files[1].to_string_lossy().into_owned(),
                "model": files[2].to_string_lossy().into_owned(),
                "gpu": true,
                "threads": 8,
            }),
        );
        let path_extra = maya_write_config(&dir, &config_extra);
        let yaml_extra = maya_yaml(&path_extra).expect("extra vision key reports unmapped");
        assert!(
            yaml_extra.contains(
                "# not mapped: vision.threads (not in the maya_vision overlay closed set exe, mmproj, model, gpu)\n"
            ),
            "{yaml_extra}"
        );
        assert!(!yaml_extra.contains("threads=8"), "{yaml_extra}");

        let spaced = dir.join("mmproj space.gguf");
        std::fs::write(&spaced, b"v").expect("spaced asset");
        let mut config_spaced = maya_base_config(&dir);
        config_spaced.insert(
            "vision".to_string(),
            serde_json::json!({
                "exe": files[0].to_string_lossy().into_owned(),
                "mmproj": spaced.to_string_lossy().into_owned(),
                "model": files[2].to_string_lossy().into_owned(),
                "gpu": true,
            }),
        );
        maya_refusal_case(
            &dir,
            &config_spaced,
            &["maya_vision.mmproj", "whitespace", "token dialect"],
        );
        let mut config_bad_gpu = maya_base_config(&dir);
        config_bad_gpu.insert(
            "vision".to_string(),
            serde_json::json!({
                "exe": files[0].to_string_lossy().into_owned(),
                "mmproj": files[1].to_string_lossy().into_owned(),
                "model": files[2].to_string_lossy().into_owned(),
                "gpu": [],
            }),
        );
        maya_refusal_case(
            &dir,
            &config_bad_gpu,
            &["vision.gpu", "must be a boolean or"],
        );

        let probe = maya_probe_model("maya-test", &path, "maya-test").expect("probe");
        let base = format!(
            "exe={} mmproj={} model={}",
            files[0].display(),
            files[1].display(),
            files[2].display()
        );
        let closed = format!("{base} threads=8");
        let error = crate::engine::maya::vision_overlay(&probe, &closed)
            .expect_err("closed set refuses")
            .into_engine_error()
            .to_string();
        assert!(
            error.contains("maya_vision")
                && error.contains("exe, mmproj, model, gpu")
                && error.contains("threads"),
            "closed set refusal wrong: {error}"
        );
        let missing_trio = format!("exe={} mmproj={}", files[0].display(), files[1].display());
        let error = crate::engine::maya::vision_overlay(&probe, &missing_trio)
            .expect_err("missing trio refuses")
            .into_engine_error()
            .to_string();
        assert!(
            error.contains("maya_vision") && error.contains("`model`"),
            "missing trio refusal wrong: {error}"
        );
        let duplicate = format!("{base} gpu=true gpu=false");
        let error = crate::engine::maya::vision_overlay(&probe, &duplicate)
            .expect_err("duplicate key refuses")
            .into_engine_error()
            .to_string();
        assert!(
            error.contains("maya_vision") && error.contains("`gpu`"),
            "duplicate refusal wrong: {error}"
        );
        let bad_word = format!("{base} gpu=maybe");
        let error = crate::engine::maya::vision_overlay(&probe, &bad_word)
            .expect_err("bad gpu word refuses")
            .into_engine_error()
            .to_string();
        assert!(
            error.contains("maya_vision.gpu")
                && error.contains("true, false, 1, 0, yes, no, on, off"),
            "gpu word refusal wrong: {error}"
        );
        let missing_path = format!(
            "exe={} mmproj={} model={}",
            files[0].display(),
            dir.join("absent-overlay-mmproj.gguf").display(),
            files[2].display()
        );
        let error = crate::engine::maya::vision_overlay(&probe, &missing_path)
            .expect_err("missing overlay path refuses")
            .into_engine_error()
            .to_string();
        assert!(
            error.contains("maya_vision.mmproj") && error.contains("is not an existing path"),
            "missing overlay path refusal wrong: {error}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maya_config_vision_gpu_follows_overlay_words_and_refuses_unknown_values() {
        let dir = crate::testutil::temp_dir("import-maya-vision-gpu");
        let (vision, files) = maya_vision_assets(&dir);
        let overlay_fragment = format!(
            "maya_vision: exe={} mmproj={} model={}",
            files[0].display(),
            files[1].display(),
            files[2].display()
        );
        let write_vision = |gpu: Option<serde_json::Value>| {
            let mut block = vision.clone();
            match gpu {
                Some(value) => block["gpu"] = value,
                None => {
                    block
                        .as_object_mut()
                        .expect("vision fixture object")
                        .remove("gpu");
                }
            }
            let mut config = maya_base_config(&dir);
            config.insert("vision".to_string(), block);
            maya_write_config(&dir, &config)
        };

        for (tag, gpu, expected) in [
            ("absent", None, "true"),
            ("bool-true", Some(serde_json::json!(true)), "true"),
            ("bool-false", Some(serde_json::json!(false)), "false"),
        ] {
            let path = write_vision(gpu);
            let yaml = maya_yaml(&path).unwrap_or_else(|error| panic!("{tag}: {error}"));
            assert!(
                yaml.contains(&format!("{overlay_fragment} gpu={expected}\n")),
                "{tag} config gpu wrong: {yaml}"
            );
        }
        for (raw, expected) in [
            ("true", "true"),
            ("TRUE", "true"),
            (" 1 ", "true"),
            ("yes", "true"),
            ("Yes", "true"),
            ("on", "true"),
            (" On ", "true"),
            ("false", "false"),
            ("FALSE", "false"),
            (" 0 ", "false"),
            ("no", "false"),
            ("No", "false"),
            ("off", "false"),
            (" OFF ", "false"),
        ] {
            let path = write_vision(Some(serde_json::json!(raw)));
            let yaml = maya_yaml(&path).unwrap_or_else(|error| panic!("{raw:?}: {error}"));
            assert!(
                yaml.contains(&format!("{overlay_fragment} gpu={expected}\n")),
                "config gpu {raw:?} must render {expected}: {yaml}"
            );
        }
        for raw in ["maybe", "2", "", "tru e"] {
            let mut config = maya_base_config(&dir);
            let mut block = vision.clone();
            block["gpu"] = serde_json::json!(raw);
            config.insert("vision".to_string(), block);
            maya_refusal_case(&dir, &config, &["vision.gpu", MAYA_VISION_GPU_WORDS]);
        }
        for bad in [
            serde_json::json!(1),
            serde_json::json!(0),
            serde_json::json!([]),
            serde_json::json!({"bad": true}),
        ] {
            let mut config = maya_base_config(&dir);
            let mut block = vision.clone();
            block["gpu"] = bad;
            config.insert("vision".to_string(), block);
            maya_refusal_case(&dir, &config, &["vision.gpu", "must be a boolean or"]);
        }

        let path = write_vision(Some(serde_json::json!(true)));
        let probe = maya_probe_model("maya-test", &path, "maya-test").expect("probe");
        let base = format!(
            "exe={} mmproj={} model={}",
            files[0].display(),
            files[1].display(),
            files[2].display()
        );
        for (word, expected) in [
            ("true", true),
            ("false", false),
            ("1", true),
            ("0", false),
            ("yes", true),
            ("no", false),
            ("on", true),
            ("off", false),
        ] {
            let parsed = crate::engine::maya::vision_overlay(&probe, &format!("{base} gpu={word}"))
                .expect("overlay word passes");
            assert_eq!(
                parsed.get("gpu"),
                Some(&serde_json::Value::Bool(expected)),
                "import word table drifted from the adapter door: {word}"
            );
        }
        for word in ["maybe", "2", ""] {
            let error = crate::engine::maya::vision_overlay(&probe, &format!("{base} gpu={word}"))
                .expect_err("overlay bad word refuses")
                .into_engine_error()
                .to_string();
            assert!(
                error.contains("maya_vision.gpu")
                    && error.contains("true, false, 1, 0, yes, no, on, off"),
                "adapter word refusal wrong: {error}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maya_apply_merges_envelope_preserves_row_only_and_never_rewrites_config() {
        let dir = crate::testutil::temp_dir("import-maya-apply");
        let (vision, files) = maya_vision_assets(&dir);
        let mut config = maya_base_config(&dir);
        config.insert("vision".to_string(), vision);
        let config_path = maya_write_config(&dir, &config);
        let config_bytes = std::fs::read(&config_path).expect("config bytes");
        let config_mtime = std::fs::metadata(&config_path)
            .expect("config metadata")
            .modified()
            .ok();
        let row_body = "# operator header\nname: maya-test\nengine: maya # rendered\n\
                        category: WORK\nvram_gb: 24.0\ncost: greedy\n\
                        load_timeout: 1800 # keep verbatim\n\
                        launch_only_with_at_least_vram_free: 60\nmin_turn: 30\n\
                        serve_model: old-id\n\
                        maya_python: old-python.exe # preserve verbatim\n\
                        maya_cwd: old-cwd # preserve verbatim\n\
                        maya_config: old.json\n\
                        maya_vision: exe=old.exe mmproj=old.gguf model=old.gguf\n\
                        maya_retired: 7\nunrelated_note: keep me # inline\n";
        let row = write_fixture(&dir, "row.yaml", row_body);
        let outcome = apply_maya_row(&config_path, &row).expect("maya applies");
        assert!(!outcome.unchanged, "{outcome:?}");
        assert!(!outcome.serve_model_absent, "{outcome:?}");
        assert_eq!(
            outcome.changed, 3,
            "serve_model, maya_config, maya_vision move: {outcome:?}"
        );
        assert_eq!(outcome.removed, 0, "{outcome:?}");
        assert_eq!(outcome.identity_key, "model_name");
        let text = std::fs::read_to_string(&row).expect("read back");
        for preserved in [
            "# operator header\n",
            "engine: maya # rendered\n",
            "category: WORK\n",
            "vram_gb: 24.0\n",
            "cost: greedy\n",
            "load_timeout: 1800 # keep verbatim\n",
            "launch_only_with_at_least_vram_free: 60\n",
            "min_turn: 30\n",
            "maya_python: old-python.exe # preserve verbatim\n",
            "maya_cwd: old-cwd # preserve verbatim\n",
            "maya_retired: 7\n",
            "unrelated_note: keep me # inline\n",
        ] {
            assert!(
                text.contains(preserved),
                "preserved bytes lost for `{preserved}`: {text}"
            );
        }
        let (map, problems) = parse_flat_yaml(&text);
        assert!(
            problems.is_empty(),
            "merged row must scan clean: {problems:?}"
        );
        assert_eq!(map.get("engine").map(String::as_str), Some("maya"));
        assert_eq!(
            map.get("serve_model").map(String::as_str),
            Some("maya-test")
        );
        assert_eq!(
            map.get("maya_config").map(String::as_str),
            Some(config_path.to_string_lossy().as_ref())
        );
        assert_eq!(map.get("load_timeout").map(String::as_str), Some("1800"));
        assert_eq!(
            map.get("maya_vision").map(String::as_str),
            Some(
                format!(
                    "exe={} mmproj={} model={} gpu=true",
                    files[0].display(),
                    files[1].display(),
                    files[2].display()
                )
                .as_str()
            )
        );
        assert_eq!(
            map.get("maya_python").map(String::as_str),
            Some("old-python.exe")
        );
        assert_eq!(map.get("maya_cwd").map(String::as_str), Some("old-cwd"));
        assert_eq!(map.get("maya_retired").map(String::as_str), Some("7"));
        assert_eq!(
            std::fs::read(&config_path).expect("config bytes"),
            config_bytes,
            "apply rewrote the L1 config file"
        );
        assert_eq!(
            std::fs::metadata(&config_path)
                .expect("config metadata")
                .modified()
                .ok(),
            config_mtime,
            "apply touched the L1 config mtime"
        );
        assert!(
            publish_residues(&dir).is_empty(),
            "clean apply left temp or backup residues"
        );
        let again = apply_maya_row(&config_path, &row).expect("fixed point");
        assert!(
            again.unchanged,
            "second apply must be a fixed point: {again:?}"
        );
        assert_eq!(again.changed, 0);
        assert_eq!(again.removed, 0);
        assert_eq!(
            std::fs::read_to_string(&row).expect("read back"),
            text,
            "fixed-point apply churned the row"
        );
        assert_eq!(
            std::fs::read(&config_path).expect("config bytes"),
            config_bytes
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maya_apply_load_timeout_policy_and_stale_vision_deletion() {
        let dir = crate::testutil::temp_dir("import-maya-timeout");
        let config_path = maya_write_config(&dir, &maya_base_config(&dir));
        let config_bytes = std::fs::read(&config_path).expect("config bytes");

        let absent = write_fixture(
            &dir,
            "absent.yaml",
            "name: maya-test\nengine: maya\nserve_model: old-id\n\
             maya_config: old.json\nmaya_python: p\nmaya_cwd: .\n",
        );
        let outcome = apply_maya_row(&config_path, &absent).expect("absent timeout applies");
        assert!(!outcome.unchanged);
        assert_eq!(outcome.changed, 3, "{outcome:?}");
        assert_eq!(outcome.removed, 0, "{outcome:?}");
        let text = std::fs::read_to_string(&absent).expect("read back");
        assert!(text.contains("load_timeout: 300\n"), "{text}");
        assert!(text.contains("maya_python: p\n"), "{text}");
        assert!(text.contains("maya_cwd: .\n"), "{text}");
        let again = apply_maya_row(&config_path, &absent).expect("fixed point");
        assert!(again.unchanged, "{again:?}");
        assert_eq!(again.changed, 0);

        let below = write_fixture(
            &dir,
            "below.yaml",
            "name: maya-test\nengine: maya\nserve_model: old-id\n\
             load_timeout: 120 # old\nmaya_config: old.json\n\
             maya_python: p\nmaya_cwd: .\n",
        );
        let outcome = apply_maya_row(&config_path, &below).expect("below floor raises to floor");
        assert_eq!(outcome.changed, 3, "{outcome:?}");
        let text = std::fs::read_to_string(&below).expect("read back");
        assert!(text.contains("load_timeout: 300\n"), "{text}");
        assert!(!text.contains("load_timeout: 120"), "{text}");

        for (tag, raw) in [
            ("invalid-word", "bogus # old"),
            ("invalid-negative", "-5"),
            ("invalid-overflow", "184467440737095516160"),
        ] {
            let invalid = write_fixture(
                &dir,
                &format!("{tag}.yaml"),
                &format!(
                    "name: maya-test\nengine: maya\nserve_model: old-id\n\
                     load_timeout: {raw}\nmaya_config: old.json\n\
                     maya_python: p\nmaya_cwd: .\n"
                ),
            );
            let outcome =
                apply_maya_row(&config_path, &invalid).expect("invalid timeout takes floor");
            assert!(!outcome.unchanged, "{tag}: {outcome:?}");
            assert_eq!(outcome.changed, 3, "{tag}: {outcome:?}");
            assert_eq!(outcome.removed, 0, "{tag}: {outcome:?}");
            let text = std::fs::read_to_string(&invalid).expect("read back");
            assert!(
                text.contains("load_timeout: 300\n"),
                "{tag} must take the floor: {text}"
            );
            assert!(
                !text.contains(&format!("load_timeout: {raw}")),
                "{tag} invalid timeout survived: {text}"
            );
            let again = apply_maya_row(&config_path, &invalid).expect("fixed point");
            assert!(again.unchanged, "{tag} fixed point: {again:?}");
            assert_eq!(again.changed, 0, "{tag} fixed point: {again:?}");
        }

        let high = write_fixture(
            &dir,
            "high.yaml",
            "name: maya-test\nengine: maya\nserve_model: old-id\n\
             load_timeout: 900 # keep verbatim\nmaya_config: old.json\n\
             maya_python: p\nmaya_cwd: .\nmaya_retired: 7\n\
             maya_vision: exe=old.exe mmproj=old.gguf model=old.gguf\n",
        );
        let outcome = apply_maya_row(&config_path, &high).expect("valid timeout preserved");
        assert_eq!(outcome.changed, 2, "{outcome:?}");
        assert_eq!(outcome.removed, 1, "stale maya_vision deletes: {outcome:?}");
        let text = std::fs::read_to_string(&high).expect("read back");
        assert!(
            text.contains("load_timeout: 900 # keep verbatim\n"),
            "{text}"
        );
        assert!(
            !text.contains("maya_vision:"),
            "stale overlay must delete: {text}"
        );
        assert!(
            text.contains("maya_retired: 7\n"),
            "unrelated key survives: {text}"
        );
        assert_eq!(
            std::fs::read(&config_path).expect("config bytes"),
            config_bytes
        );
        assert!(publish_residues(&dir).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn maya_apply_refuses_bad_targets_and_restores_failed_publish() {
        let dir = crate::testutil::temp_dir("import-maya-apply-refuse");
        let config_path = maya_write_config(&dir, &maya_base_config(&dir));
        for (tag, body, needle) in [
            (
                "other",
                "name: q\nengine: strata\n",
                "not a maya row: its engine is `strata`",
            ),
            (
                "no-engine",
                "name: q\ncategory: WORK\n",
                "carries no `engine:` key",
            ),
            (
                "dup",
                "engine: maya\nname: a\nname: b\n",
                "duplicate key `name`",
            ),
            (
                "junk",
                "engine: maya\nnot a row line\n",
                "not a `key: value`",
            ),
            ("empty", "# only comment\n", "holds no keys"),
        ] {
            let target = write_fixture(&dir, &format!("{tag}.yaml"), body);
            let error = apply_maya_row(&config_path, &target).expect_err("target refuses");
            assert!(error.contains(needle), "{tag}: {error}");
            assert_eq!(
                std::fs::read_to_string(&target).expect("read back"),
                body,
                "{tag}: refusal changed target bytes"
            );
        }
        let missing = dir.join("missing.yaml");
        let error = apply_maya_row(&config_path, &missing).expect_err("missing target refuses");
        assert!(error.contains("does not exist"), "{error}");
        let wedged = dir.join("wedged.yaml");
        std::fs::create_dir(&wedged).expect("directory target");
        let error = apply_maya_row(&config_path, &wedged).expect_err("unreadable target refuses");
        assert!(error.contains("cannot read target row"), "{error}");
        assert!(publish_residues(&dir).is_empty());

        let row = write_fixture(
            &dir,
            "failed.yaml",
            "# header\nname: maya-test\nengine: maya\nmaya_config: old.json\n",
        );
        let body = std::fs::read_to_string(&row).expect("row");
        writeback::arm_post_write_corrupt(&row, false);
        let error = apply_maya_row(&config_path, &row).expect_err("armed seam fails publish");
        assert!(error.contains("post-write validation failed"), "{error}");
        assert!(error.contains("failed.yaml"), "{error}");
        assert_eq!(std::fs::read_to_string(&row).expect("row"), body);
        assert!(dir_entries(&dir)
            .iter()
            .all(|name| !name.ends_with(".sh.tmp")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn maya_manifest_typed(section: &str) -> Result<BTreeMap<String, String>, String> {
        let mut typed = BTreeMap::new();
        for line in section.lines() {
            if !line.starts_with('|') {
                continue;
            }
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            if cells.len() < 4 || !cells[2].eq_ignore_ascii_case("typed") {
                continue;
            }
            let key_cell = cells[1];
            if key_cell.is_empty() || key_cell == "Key/flag" || key_cell.starts_with('-') {
                continue;
            }
            let keys: Vec<String> = key_cell
                .split(',')
                .map(|key| key.trim().trim_matches('`').to_string())
                .collect();
            if keys == ["env"] {
                continue;
            }
            let row_keys: Vec<String> = cells[3]
                .split('`')
                .skip(1)
                .step_by(2)
                .filter_map(|token| token.trim().strip_suffix(':'))
                .filter(|token| token.starts_with("maya_"))
                .map(str::to_string)
                .collect();
            if keys.len() != row_keys.len() {
                return Err(format!(
                    "typed manifest row `{key_cell}` names {} keys for {} Maya row keys",
                    keys.len(),
                    row_keys.len()
                ));
            }
            if row_keys.is_empty() {
                return Err(format!(
                    "typed manifest row `{key_cell}` has no Maya row key"
                ));
            }
            for (key, row) in keys.iter().zip(row_keys) {
                typed.insert(key.clone(), row);
            }
        }
        Ok(typed)
    }

    fn maya_manifest_passthrough_external(section: &str) -> bool {
        section.lines().any(|line| {
            if !line.starts_with('|') {
                return false;
            }
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            cells.len() >= 4
                && cells[2].eq_ignore_ascii_case("passthrough")
                && cells[3].contains("maya_config:")
        })
    }

    fn maya_manifest_env_row(section: &str) -> bool {
        section.lines().any(|line| {
            if !line.starts_with('|') {
                return false;
            }
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            cells.len() >= 4
                && cells[1].contains("env")
                && cells[2].eq_ignore_ascii_case("typed")
                && cells[3].contains("harness-owned")
        })
    }

    fn maya_mapper_drift(
        preserve_keys: &[&str],
        replace_keys: &[&str],
        stale_prefix: Option<&str>,
        policy_knobs: &[&str],
        manifest: &str,
    ) -> Vec<String> {
        let mut errors = Vec::new();
        let section = manifest_section(manifest, "maya");
        let typed = match maya_manifest_typed(&section) {
            Ok(typed) => typed,
            Err(error) => return vec![error],
        };
        for (key, row) in [
            ("python", "maya_python"),
            ("cwd", "maya_cwd"),
            ("config", "maya_config"),
            ("vision", "maya_vision"),
        ] {
            match typed.get(key) {
                Some(actual) if actual == row => {}
                Some(actual) => errors.push(format!(
                    "manifest typed `{key}` maps to `{actual}`, expected `{row}`"
                )),
                None => errors.push(format!("manifest does not declare typed `{key}`")),
            }
        }
        if !maya_manifest_passthrough_external(&section) {
            errors.push(
                "manifest does not declare passthrough maya_config external JSON".to_string(),
            );
        }
        if !maya_manifest_env_row(&section) {
            errors.push("manifest env typed row lacks the harness-owned truth".to_string());
        }
        for &key in preserve_keys {
            if !matches!(key, "maya_python" | "maya_cwd") {
                errors.push(format!("preserve key `{key}` is not a Maya row-only key"));
            }
        }
        for &key in replace_keys {
            if !matches!(key, "maya_config" | "maya_vision") {
                errors.push(format!("replace key `{key}` is not a Maya config key"));
            }
        }
        for key in ["maya_python", "maya_cwd"] {
            if !preserve_keys.contains(&key) {
                errors.push(format!("preserve list misses required row key `{key}`"));
            }
        }
        for key in ["maya_config", "maya_vision"] {
            if !replace_keys.contains(&key) {
                errors.push(format!("replace list misses required row key `{key}`"));
            }
        }
        for &knob in policy_knobs {
            if !preserve_keys.contains(&knob) && !replace_keys.contains(&knob) {
                errors.push(format!(
                    "policy knob `{knob}` has no preserve or replace target"
                ));
            }
        }
        for &key in preserve_keys.iter().chain(replace_keys.iter()) {
            if !policy_knobs.contains(&key) {
                errors.push(format!("lane key `{key}` is not in the Maya policy knobs"));
            }
        }
        if preserve_keys.iter().any(|key| replace_keys.contains(key)) {
            errors.push("preserve and replace lists overlap".to_string());
        }
        if stale_prefix.is_some() {
            errors.push(format!(
                "Maya stale deletion names replace keys; stale prefix must be None, got {stale_prefix:?}"
            ));
        }
        errors
    }

    #[test]
    fn maya_mapper_matches_policy_manifest_and_adapter_doors() {
        let policy = crate::engine::policy::engine_policy("maya").expect("maya policy row");
        assert_eq!(MAYA_LANE.engine, policy.id);
        assert_eq!(MAYA_LANE.preserve_keys, MAYA_PRESERVE_KEYS);
        assert_eq!(MAYA_LANE.replace_keys, MAYA_REPLACE_KEYS);
        assert_eq!(MAYA_LANE.stale_prefix, None);
        assert_eq!(
            MAYA_LANE.load_timeout_floor,
            Some(crate::engine::maya::MAYA_MIN_LOAD_TIMEOUT_S)
        );
        assert_eq!(
            policy.knobs,
            &["maya_python", "maya_cwd", "maya_config", "maya_vision"]
        );
        let errors = maya_mapper_drift(
            MAYA_LANE.preserve_keys,
            MAYA_LANE.replace_keys,
            MAYA_LANE.stale_prefix,
            policy.knobs,
            ENGINE_KNOBS_MANIFEST,
        );
        assert!(errors.is_empty(), "maya mapper drift: {errors:#?}");
        let section = manifest_section(ENGINE_KNOBS_MANIFEST, "maya");
        assert!(maya_manifest_passthrough_external(&section));
        assert!(maya_manifest_env_row(&section));

        let dir = crate::testutil::temp_dir("import-maya-door-parity");
        let config_path = maya_write_config(&dir, &maya_base_config(&dir));
        let yaml = maya_yaml(&config_path).expect("maya config imports");
        let (map, problems) = parse_flat_yaml(&yaml);
        assert!(problems.is_empty());
        maya_validate_emitted(&dir, &map, "maya-test", false)
            .expect("emitted envelope validates through the Maya door");
        let mut config = maya_base_config(&dir);
        config.insert(
            "exe".to_string(),
            serde_json::json!(dir.join("absent.exe").to_string_lossy().into_owned()),
        );
        let path = maya_write_config(&dir, &config);
        let probe = maya_probe_model("maya-test", &path, "maya-test").expect("probe");
        let door_error = crate::engine::maya::validate_row(&probe)
            .expect_err("door refuses")
            .into_engine_error()
            .to_string();
        let import_error = maya_yaml(&path).expect_err("import refuses");
        assert_eq!(
            import_error, door_error,
            "import must return the Maya door voice for a config-side refusal"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn injected_maya_mapper_manifest_policy_and_prefix_drift_fails_parity() {
        let policy = crate::engine::policy::engine_policy("maya").expect("maya policy row");
        let check = |preserve: &[&str],
                     replace: &[&str],
                     prefix: Option<&str>,
                     knobs: &[&str],
                     manifest: &str| {
            maya_mapper_drift(preserve, replace, prefix, knobs, manifest)
        };
        let mut missing_preserve = MAYA_LANE.preserve_keys.to_vec();
        missing_preserve.retain(|key| *key != "maya_cwd");
        let errors = check(
            &missing_preserve,
            MAYA_LANE.replace_keys,
            MAYA_LANE.stale_prefix,
            policy.knobs,
            ENGINE_KNOBS_MANIFEST,
        );
        assert!(
            errors.iter().any(|error| error.contains("maya_cwd")),
            "missing preserve key must fail parity: {errors:#?}"
        );
        let mut drifted_replace = MAYA_LANE.replace_keys.to_vec();
        drifted_replace[1] = "maya_vision_drifted";
        let errors = check(
            MAYA_LANE.preserve_keys,
            &drifted_replace,
            MAYA_LANE.stale_prefix,
            policy.knobs,
            ENGINE_KNOBS_MANIFEST,
        );
        assert!(
            errors
                .iter()
                .any(|error| error.contains("maya_vision_drifted")),
            "drifted replace key must fail parity: {errors:#?}"
        );
        let without_vision: Vec<&str> = policy
            .knobs
            .iter()
            .copied()
            .filter(|knob| *knob != "maya_vision")
            .collect();
        let errors = check(
            MAYA_LANE.preserve_keys,
            MAYA_LANE.replace_keys,
            MAYA_LANE.stale_prefix,
            &without_vision,
            ENGINE_KNOBS_MANIFEST,
        );
        assert!(
            errors.iter().any(|error| error.contains("maya_vision")),
            "removed policy knob must fail parity: {errors:#?}"
        );
        let errors = check(
            MAYA_LANE.preserve_keys,
            MAYA_LANE.replace_keys,
            Some("maya_"),
            policy.knobs,
            ENGINE_KNOBS_MANIFEST,
        );
        assert!(
            errors.iter().any(|error| error.contains("stale prefix")),
            "wrong stale prefix must fail parity: {errors:#?}"
        );
        let drifted_manifest = ENGINE_KNOBS_MANIFEST.replace(
            "| `vision` | typed | `maya_vision:`",
            "| `vision`, `extra` | typed | `maya_vision:`",
        );
        let errors = check(
            MAYA_LANE.preserve_keys,
            MAYA_LANE.replace_keys,
            MAYA_LANE.stale_prefix,
            policy.knobs,
            &drifted_manifest,
        );
        assert!(
            errors.iter().any(|error| error.contains("extra")),
            "manifest typed drift must fail parity: {errors:#?}"
        );
    }

    /// The ninfer lane is refusal-only: an existing or absent script path, and
    /// the emit and apply doors alike, return the engine migration sentence and
    /// touch no script or row. The explicit engine wording anchor lives here;
    /// other expectations derive from `legacy_removed_sentence` and
    /// `ninfer_refusal`. Falsifier: a script reader or a row write changes the
    /// sentinel bytes or leaves a residue.
    #[test]
    fn ninfer_import_is_a_refusal_door_with_no_read_and_no_write() {
        let dir = crate::testutil::temp_dir("import-ninfer-door");
        let script = dir.join("legacy-autostart.sh");
        let script_body = "#!/usr/bin/env bash\n# secret-sentinel-script\ndocker run image\n";
        std::fs::write(&script, script_body).expect("script fixture");
        let script_bytes = std::fs::read(&script).expect("script bytes");
        let missing = dir.join("absent-autostart.sh");
        let row = dir.join("row.yaml");
        let row_body =
            "name: keep\nengine: ninfer\nninfer_container: keep-box\n# secret-sentinel-row\n";
        std::fs::write(&row, row_body).expect("row fixture");
        let row_bytes = std::fs::read(&row).expect("row bytes");
        let anchor_script = "legacy-anchor.sh";
        let anchor = crate::engine::ninfer::legacy_removed_sentence(anchor_script);
        assert_eq!(
            anchor,
            "`ninfer_autostart` (legacy-anchor.sh) names the legacy launch path, which is \
             removed: the harness no longer runs operator-written scripts. Migrate the \
             row to the harness-rendered template: declare `ninfer_image` (the \
             container image), `ninfer_model_name` (the directory that holds the \
             artifact), `ninfer_artifact` (the file inside it), and `ninfer_model_roots` \
             (comma-separated absolute WSL model directories), then delete the \
             `ninfer_autostart` line.",
            "engine migration sentence anchor"
        );
        assert_eq!(
            ninfer_refusal(anchor_script),
            anchor,
            "import refusal delegates to the engine migration sentence"
        );
        for needle in [
            "`ninfer_autostart`",
            "harness-rendered template",
            "`ninfer_image`",
            "`ninfer_model_name`",
            "`ninfer_artifact`",
            "`ninfer_model_roots`",
        ] {
            assert!(anchor.contains(needle), "missing {needle}: {anchor}");
        }
        for path in [&script, &missing] {
            let raw = path.display().to_string();
            let expected = crate::engine::ninfer::legacy_removed_sentence(&raw);
            assert_eq!(
                ninfer_refusal(&raw),
                expected,
                "import refusal delegates to engine sentence for {path:?}"
            );
            let error = ninfer_yaml(path).expect_err("ninfer script import refuses");
            assert_eq!(error, expected, "emit door for {path:?}");
            assert!(!error.contains("secret-sentinel-script"), "{error}");
            assert!(!error.contains("secret-sentinel-row"), "{error}");
            let apply_error =
                apply_ninfer_row(path, &row).expect_err("ninfer script apply refuses");
            assert_eq!(apply_error, expected, "apply door for {path:?}");
        }
        let control_raw = "legacy\n\x1b[31m`fake`.sh\x7f";
        let escaped = sanitize_ninfer_script(control_raw);
        let expected_control = crate::engine::ninfer::legacy_removed_sentence(&escaped);
        assert_eq!(
            ninfer_refusal(control_raw),
            expected_control,
            "control characters are escaped before the engine sentence"
        );
        let control_error =
            ninfer_yaml(Path::new(control_raw)).expect_err("control script import refuses");
        assert_eq!(
            control_error, expected_control,
            "emit door for control script"
        );
        assert!(control_error.contains("\\x0a"), "{control_error}");
        assert!(control_error.contains("\\x1b"), "{control_error}");
        assert!(control_error.contains("\\x7f"), "{control_error}");
        assert!(control_error.contains("`fake`"), "{control_error}");
        assert!(
            !control_error.chars().any(|ch| ch.is_ascii_control()),
            "raw control in refusal: {control_error:?}"
        );
        let control_apply = apply_ninfer_row(Path::new(control_raw), &row)
            .expect_err("control script apply refuses");
        assert_eq!(control_apply, expected_control);
        assert_eq!(
            std::fs::read(&script).expect("script unchanged"),
            script_bytes,
            "refusal touched the legacy script"
        );
        assert_eq!(
            std::fs::read(&row).expect("row unchanged"),
            row_bytes,
            "refusal touched the target row"
        );
        assert!(!missing.exists(), "refusal created the absent script path");
        assert!(
            !Path::new(control_raw).exists(),
            "refusal created the control-character script path"
        );
        let names: std::collections::BTreeSet<_> = std::fs::read_dir(&dir)
            .expect("read dir")
            .filter_map(Result::ok)
            .map(|entry| entry.file_name())
            .collect();
        assert_eq!(names.len(), 2, "refusal left residues: {names:?}");
        assert!(
            !names
                .iter()
                .any(|name| name.to_string_lossy().contains(".tmp")),
            "no temp residue: {names:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
