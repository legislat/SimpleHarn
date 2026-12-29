//! The granted `foreign` engine adapter: one compiled-in door for an
//! operator-vouched OpenAI-compatible server.
//!
//! Doctrine: *"external engines obey only harness-owned configuration"*. An
//! arbitrary engine cannot take harness-forced flags it does not speak, so the
//! harness owns this launch differently: the row names the program
//! (`foreign_exe`, absolute, existing) and its required argv tokens
//! (`foreign_args`, comma-separated, one word each — never a shell string;
//! an absent or blank line refuses as a missing field),
//! and the harness renders the loopback bind and the slot port through a
//! **closed placeholder set**: `{host}` resolves to the loopback literal,
//! `{port}` to the slot's engine port, `{key-file}` to a key file under the
//! harness key root, `{model}`/`{model-dir}` to operator-declared weight
//! paths. A row must carry `{host}` and `{port}`: the bind and the port are
//! only harness-forced when the launch line states them, and a row that
//! cannot state them is not this adapter's to launch. Unknown `{...}`
//! placeholders are refused by name, so no future token enters argv without
//! a code change. The harness-owned flags of [`FOREIGN_FORBIDDEN_ARGS`] are
//! refused in `foreign_args` by exact name and by a strict abbreviation
//! (defense-in-depth, the same rule family as the ninfer serve args): this
//! engine family speaks argparse prefixes, and a prefix alias to a
//! harness-owned word is that word to the parser.
//!
//! The adapter is registered only under the config grant
//! `allow_foreign_engine`: an operator vouches for the engine before a row
//! can launch it. Without the grant an `engine: foreign` row dies at the
//! adapter-lookup refusal at preflight, before any eviction.
//!
//! First slice is process mode only. A row declaring `foreign_stop` or
//! `foreign_container` is refused by name with the later slice it waits for.
//! No custody sidecar, no rendered profile, no container, no script, and no
//! measurement parser: a foreign row books its declared figure or estimate.

use super::{EngineAdapter, EngineError, LaunchSpec, ReadinessSpec};
use crate::model::ModelEntry;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The loopback literal substituted for `{host}` — the same bind every other
/// engine row forces.
pub(crate) const FOREIGN_HOST: &str = "127.0.0.1";

/// The readiness defaults when the row declares neither key.
pub(crate) const FOREIGN_READINESS_PATH: &str = "/health";
/// See [`FOREIGN_READINESS_PATH`].
pub(crate) const FOREIGN_READINESS_STATUS: u16 = 200;

/// The directory name a foreign key file's parent must have: the harness key
/// directory name the ninfer row already owns (host-side spelling here — the
/// ninfer root is the same name inside the distro). The file must sit
/// directly in a `<base>/.simpleharn/keys/` directory so a yaml can never
/// point `{key-file}` at an arbitrary secret (`.ssh/id_rsa`): the row exports
/// only a file the operator placed in the harness key directory.
pub(crate) const FOREIGN_KEYS_DIR: &str = "keys";
/// The directory name that must own [`FOREIGN_KEYS_DIR`].
pub(crate) const FOREIGN_KEYS_PARENT: &str = ".simpleharn";

/// The closed placeholder set. A token may embed a placeholder inside a
/// larger word (`--port={port}`); nothing between braces is allowed except
/// these names.
const PLACEHOLDERS: &[&str] = &["{host}", "{port}", "{key-file}", "{model}", "{model-dir}"];

/// The typed refusal [`validate_row`] answers with, mirroring the basalt
/// shape so the scan maps it through the same doors:
/// [`ForeignRowError::Missing`] to the missing-key door,
/// [`ForeignRowError::MissingPath`] to the model-path door, and
/// [`ForeignRowError::Bad`] to the named-key refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ForeignRowError {
    /// The row carries no value for a key the launch requires.
    Missing {
        /// Harness name of the model.
        model: String,
        /// The missing key.
        field: &'static str,
    },
    /// The row names a path the disk lacks.
    MissingPath {
        /// Harness name of the model.
        model: String,
        /// The absent path.
        path: PathBuf,
    },
    /// The row carries a value the launch refuses.
    Bad {
        /// Harness name of the model.
        model: String,
        /// The offending yaml key.
        key: String,
        /// Why the value is refused (the tail of the engine voice).
        reason: String,
    },
}

impl ForeignRowError {
    /// The same refusal in the adapter voice [`EngineAdapter::spec`] returns.
    #[must_use]
    pub(crate) fn into_engine_error(self) -> EngineError {
        match self {
            Self::Missing { model, field } => EngineError::MissingField {
                model,
                field: field.to_string(),
            },
            Self::MissingPath { model, path } => EngineError::Rejected {
                engine: "foreign".to_string(),
                model,
                reason: format!("is not an existing path: {}", path.display()),
            },
            Self::Bad { model, key, reason } => EngineError::Rejected {
                engine: "foreign".to_string(),
                model,
                reason: format!("`{key}`: {reason}"),
            },
        }
    }
}

/// One fully validated foreign row. Produced only by [`validate_row`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ForeignRow {
    /// The engine program (`foreign_exe`, absolute, existing).
    pub exe: PathBuf,
    /// Working directory (`foreign_cwd`, default the exe's parent).
    pub cwd: PathBuf,
    /// Operator argv tokens, comma-split, placeholders still standing; the
    /// render substitutes them.
    pub args: Vec<String>,
    /// The key file substituted for `{key-file}` once `foreign_key` is on.
    pub key_file: Option<PathBuf>,
    /// The weights file substituted for `{model}`.
    pub model: Option<PathBuf>,
    /// The weights directory substituted for `{model-dir}`.
    pub model_dir: Option<PathBuf>,
    /// Readiness probe path (default [`FOREIGN_READINESS_PATH`]).
    pub readiness_path: String,
    /// Readiness status (default [`FOREIGN_READINESS_STATUS`]).
    pub readiness_status: u16,
    /// Optional JSON boolean that must not be `false` at readiness.
    pub readiness_flag: Option<String>,
}

fn knob<'a>(model: &'a ModelEntry, key: &str) -> Option<&'a str> {
    model
        .raw
        .get(key)
        .map(|v| v.trim())
        .filter(|v| !v.is_empty())
}

fn bad(model: &ModelEntry, key: &str, reason: impl Into<String>) -> ForeignRowError {
    ForeignRowError::Bad {
        model: model.name.clone(),
        key: key.to_string(),
        reason: reason.into(),
    }
}

fn missing(model: &ModelEntry, field: &'static str) -> ForeignRowError {
    ForeignRowError::Missing {
        model: model.name.clone(),
        field,
    }
}

/// One absolute path of the required kind, existing on disk, and carrying no
/// braces. A brace inside a path value is a placeholder the row cannot carry:
/// the substitution would reintroduce it into the rendered argv, so the scan
/// door refuses it exactly as the render tail would — the scan must never
/// publish a row whose launch the brace check later refuses. A path the row
/// names and the disk lacks is the `ModelPathMissing` class (a doomed launch
/// refuses before an eviction), the same door as every other engine's
/// weights.
fn checked_path(
    model: &ModelEntry,
    key: &str,
    raw: &str,
    want_dir: bool,
) -> Result<PathBuf, ForeignRowError> {
    if raw.contains('{') || raw.contains('}') {
        return Err(bad(
            model,
            key,
            format!(
                "must carry no braces: placeholders render only inside `foreign_args`, and a \
                 brace here would resurface in the rendered argv: {raw}"
            ),
        ));
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(bad(model, key, format!("must be an absolute path: {raw}")));
    }
    if want_dir {
        if !path.is_dir() {
            return Err(ForeignRowError::MissingPath {
                model: model.name.clone(),
                path: path.to_path_buf(),
            });
        }
    } else if !path.is_file() {
        return Err(ForeignRowError::MissingPath {
            model: model.name.clone(),
            path: path.to_path_buf(),
        });
    }
    Ok(path.to_path_buf())
}

/// Strict truthiness for `foreign_key`: the same words the ninfer key uses,
/// plus their explicit opposites. Anything else is a malformed value, refused
/// by name (a typo must not silently change the key posture).
fn parse_bool(model: &ModelEntry, key: &str, raw: &str) -> Result<bool, ForeignRowError> {
    let lower = raw.to_ascii_lowercase();
    match lower.as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(bad(
            model,
            key,
            format!("must be true/1/yes/on or false/0/no/off: {raw}"),
        )),
    }
}

/// Shape of one `{key-file}` value: an absolute path to an existing file
/// named `<bare word>.key` sitting **directly** under a
/// `<base>/.simpleharn/keys/` directory. The bare-word, no-subdirectory rule
/// mirrors the ninfer key-file contract; the directory-name rule is the host
/// adaptation of the same custody posture (engines obey only harness-owned
/// locations), so `{key-file}` can name a key the operator placed in the
/// harness key directory and never an arbitrary secret elsewhere on disk.
fn checked_key_file(model: &ModelEntry, raw: &str) -> Result<PathBuf, ForeignRowError> {
    if raw.contains('{') || raw.contains('}') {
        return Err(bad(
            model,
            "foreign_key_file",
            format!(
                "must carry no braces: placeholders render only inside `foreign_args`, and a \
                 brace here would resurface in the rendered argv: {raw}"
            ),
        ));
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(bad(
            model,
            "foreign_key_file",
            format!("must be an absolute path under `<base>/{FOREIGN_KEYS_PARENT}/{FOREIGN_KEYS_DIR}/`: {raw}"),
        ));
    }
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let shape_ok = file_name.ends_with(".key")
        && file_name.len() > 4
        && !file_name.contains(char::is_whitespace);
    if !shape_ok {
        return Err(bad(
            model,
            "foreign_key_file",
            format!("the file name must be a single bare word ending in `.key` (no spaces): {raw}"),
        ));
    }
    let mut components = path.components().rev();
    // Reverse walk: the file name first, then the directory that must be
    // `keys`, then the one that must be `.simpleharn`.
    if components.next().is_none() {
        return Err(bad(
            model,
            "foreign_key_file",
            format!("must sit directly in a `{FOREIGN_KEYS_DIR}` directory: {raw}"),
        ));
    }
    let Some(dir) = components.next() else {
        return Err(bad(
            model,
            "foreign_key_file",
            format!("must sit directly in a `{FOREIGN_KEYS_DIR}` directory: {raw}"),
        ));
    };
    let Some(parent) = components.next() else {
        return Err(bad(
            model,
            "foreign_key_file",
            format!("must sit directly in a `{FOREIGN_KEYS_DIR}` directory: {raw}"),
        ));
    };
    let dir_ok = dir
        .as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(FOREIGN_KEYS_DIR);
    let parent_ok = parent
        .as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(FOREIGN_KEYS_PARENT);
    if !dir_ok || !parent_ok {
        return Err(bad(
            model,
            "foreign_key_file",
            format!(
                "must live directly under a `{FOREIGN_KEYS_PARENT}/{FOREIGN_KEYS_DIR}/` \
                 directory (no traversal, no subdirectories): {raw}"
            ),
        ));
    }
    if !path.is_file() {
        return Err(ForeignRowError::MissingPath {
            model: model.name.clone(),
            path: path.to_path_buf(),
        });
    }
    Ok(path.to_path_buf())
}

/// Does `token` embed a placeholder from the closed set, and is every brace
/// in it the opener or closer of a known pair? Returns the refusal tail when
/// a brace pair names something the adapter will never substitute, or a lone
/// `}` stands outside any pair — the render's brace floor refuses exactly
/// these tokens, so the scan door must name them too.
fn unknown_placeholder(token: &str) -> Option<String> {
    let mut rest = token;
    while let Some(open) = rest.find('{') {
        if rest[..open].contains('}') {
            return Some(format!(
                "carries a stray `}}` outside any placeholder pair: {token}"
            ));
        }
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            return Some(format!(
                "carries an unterminated `{{` — the only placeholders are {} and every pair \
                 must spell one of them: {token}",
                PLACEHOLDERS.join(", ")
            ));
        };
        // The pair spans from the `{` through the `}` at `after[close]`.
        let pair = &rest[open..open + close + 2];
        if !PLACEHOLDERS.contains(&pair) {
            return Some(format!(
                "carries the placeholder `{pair}`, which the adapter never substitutes — the \
                 closed set is {}: {token}",
                PLACEHOLDERS.join(", ")
            ));
        }
        rest = &rest[open + close + 2..];
    }
    if rest.contains('}') {
        return Some(format!(
            "carries a stray `}}` outside any placeholder pair: {token}"
        ));
    }
    None
}

/// Tokenize and value-check one raw `foreign_args` value the same way the
/// render tokenizes it: comma-separated, exactly one word per entry, every
/// brace pair a closed placeholder, no harness-owned flag by exact name or
/// strict abbreviation. The scan runs this through the row's
/// [`ExtraWordsContract`], so a hostile word refuses the file at rescan; the
/// adapter runs it again at render (defense in depth).
///
/// [`ExtraWordsContract`]: crate::engine::policy::ExtraWordsContract
///
/// # Errors
///
/// [`EngineError::Rejected`] naming the offending entry.
pub(crate) fn check_foreign_args_value(
    engine: &str,
    model: &str,
    value: &str,
) -> Result<(), EngineError> {
    let rejected = |reason: String| EngineError::Rejected {
        engine: engine.to_string(),
        model: model.to_string(),
        reason,
    };
    let mut saw_host = false;
    let mut saw_port = false;
    for entry in value.split(',') {
        let token = entry.trim();
        if token.is_empty() {
            return Err(rejected(
                "`foreign_args` carries an empty entry: the list is comma-separated with no gaps"
                    .to_string(),
            ));
        }
        if token.chars().any(char::is_whitespace) {
            return Err(rejected(format!(
                "`foreign_args` entries carry exactly one word each (a flag and its value are \
                 separate comma entries, and a path with spaces must not be quoted — move the \
                 engine to a space-free path): {token}"
            )));
        }
        if let Some(refusal) = unknown_placeholder(token) {
            return Err(rejected(format!("`foreign_args` {refusal}")));
        }
        if token.contains("{host}") {
            saw_host = true;
        }
        if token.contains("{port}") {
            saw_port = true;
        }
        let name = token.split('=').next().unwrap_or(token);
        if let Some(flag) = super::policy::forbidden_foreign_flag(name) {
            return Err(rejected(format!(
                "`foreign_args` refuses `{name}` — harness-owned flag: {}; wire the decision \
                 through its placeholder or the owning key instead",
                super::policy::foreign_arg_owner(flag).unwrap_or("the harness writes it")
            )));
        }
    }
    if !saw_host {
        return Err(rejected(
            "`foreign_args` must carry `{host}` at least once: the harness binds loopback and \
             the launch line must state where the bind goes"
                .to_string(),
        ));
    }
    if !saw_port {
        return Err(rejected(
            "`foreign_args` must carry `{port}` at least once: the engine port is \
             harness-assigned from the slot plan and the launch line must state where it goes"
                .to_string(),
        ));
    }
    Ok(())
}

/// Validates one row into a [`ForeignRow`]: the single door the scan and the
/// adapter both pass through, so a launch can never be built from a row the
/// other consumer would refuse.
///
/// # Errors
///
/// [`ForeignRowError::Missing`] for an absent required key,
/// [`ForeignRowError::MissingPath`] for a named path the disk lacks,
/// [`ForeignRowError::Bad`] for a present value the launch refuses.
pub(crate) fn validate_row(model: &ModelEntry) -> Result<ForeignRow, ForeignRowError> {
    // First-slice refusals: keys whose mechanism lands in a later slice. A
    // declaring row meets the refusal at scan and at render, never at spawn
    // after an eviction.
    for reserved in ["foreign_stop", "foreign_container"] {
        if knob(model, reserved).is_some() {
            return Err(bad(
                model,
                reserved,
                "this key names a mechanism of a later foreign slice; the first slice launches \
                 process-mode rows only — remove the line",
            ));
        }
    }
    let exe = {
        let raw = knob(model, "foreign_exe").ok_or_else(|| missing(model, "foreign_exe"))?;
        checked_path(model, "foreign_exe", raw, false)?
    };
    let cwd = match knob(model, "foreign_cwd") {
        None => exe.parent().map(Path::to_path_buf).ok_or_else(|| {
            bad(
                model,
                "foreign_exe",
                format!("has no parent directory to run in: {}", exe.display()),
            )
        })?,
        Some(raw) => checked_path(model, "foreign_cwd", raw, true)?,
    };
    let args: Vec<String> = match knob(model, "foreign_args") {
        // A row without a line has nothing to render: argv would be the bare
        // exe, the engine would pick its own bind and port, and the forced
        // loopback and slot port the adapter exists to guarantee would be a
        // silent engine default. `{host}`/`{port}` are checked on the value,
        // so the value must exist for the check to run at all.
        None => return Err(missing(model, "foreign_args")),
        Some(value) => {
            check_foreign_args_value("foreign", &model.name, value).map_err(
                |error| match error {
                    EngineError::Rejected { reason, .. } => bad(model, "foreign_args", reason),
                    other => bad(model, "foreign_args", other.to_string()),
                },
            )?;
            value.split(',').map(|e| e.trim().to_string()).collect()
        }
    };
    let joined = args.join(",");
    let model_file = match knob(model, "foreign_model") {
        None => None,
        Some(raw) => Some(checked_path(model, "foreign_model", raw, false)?),
    };
    let model_dir = match knob(model, "foreign_model_dir") {
        None => None,
        Some(raw) => Some(checked_path(model, "foreign_model_dir", raw, true)?),
    };
    if joined.contains("{model}") && model_file.is_none() {
        return Err(bad(
            model,
            "foreign_args",
            "`{model}` needs a declared `foreign_model` (an absolute path to an existing file)",
        ));
    }
    if joined.contains("{model-dir}") && model_dir.is_none() {
        return Err(bad(
            model,
            "foreign_args",
            "`{model-dir}` needs a declared `foreign_model_dir` (an absolute path to an \
             existing directory)",
        ));
    }
    let with_key = match knob(model, "foreign_key") {
        None => false,
        Some(raw) => parse_bool(model, "foreign_key", raw)?,
    };
    let key_file = match knob(model, "foreign_key_file") {
        None => {
            if with_key {
                return Err(missing(model, "foreign_key_file"));
            }
            None
        }
        Some(raw) => {
            if !with_key {
                return Err(bad(
                    model,
                    "foreign_key_file",
                    "`foreign_key` is off, so a declared key file is a contradiction — set \
                     `foreign_key: true` or delete the line",
                ));
            }
            Some(checked_key_file(model, raw)?)
        }
    };
    if joined.contains("{key-file}") && !with_key {
        return Err(bad(
            model,
            "foreign_args",
            "`{key-file}` needs `foreign_key: true` and a `foreign_key_file` under the harness \
             key directory",
        ));
    }
    if with_key && !joined.contains("{key-file}") {
        return Err(bad(
            model,
            "foreign_args",
            "`foreign_key: true` requires `{key-file}` in the line so the key location the \
             harness validated actually reaches the engine",
        ));
    }
    let readiness_path = match knob(model, "foreign_readiness_path") {
        None => FOREIGN_READINESS_PATH.to_string(),
        Some(raw) => {
            if !raw.starts_with('/')
                || raw.chars().any(char::is_whitespace)
                || raw.contains('{')
                || raw.contains('}')
            {
                return Err(bad(
                    model,
                    "foreign_readiness_path",
                    format!(
                        "must be a probe path starting with `/` and carrying no whitespace or \
                         placeholders (the probe dials it verbatim): {raw}"
                    ),
                ));
            }
            raw.to_string()
        }
    };
    let readiness_status = match knob(model, "foreign_readiness_status") {
        None => FOREIGN_READINESS_STATUS,
        Some(raw) => {
            let n: u16 = raw.parse().map_err(|_| {
                bad(
                    model,
                    "foreign_readiness_status",
                    format!("must be an HTTP status 100..=599: {raw}"),
                )
            })?;
            if !(100..=599).contains(&n) {
                return Err(bad(
                    model,
                    "foreign_readiness_status",
                    format!("must be 100..=599: {raw}"),
                ));
            }
            n
        }
    };
    let readiness_flag = match knob(model, "foreign_readiness_flag") {
        None => None,
        Some(raw) => {
            if raw.is_empty()
                || raw.chars().any(char::is_whitespace)
                || raw.contains('{')
                || raw.contains('}')
            {
                return Err(bad(
                    model,
                    "foreign_readiness_flag",
                    format!("must be one bare JSON field name without whitespace: {raw}"),
                ));
            }
            Some(raw.to_string())
        }
    };
    // Booking: the row's declared figure is the only source this engine has.
    match model.cost {
        crate::model::CostClass::Fixed => {
            if model.vram_gb.is_none() {
                return Err(missing(model, "vram_gb"));
            }
        }
        crate::model::CostClass::Greedy => {}
        crate::model::CostClass::Exact => {
            return Err(bad(
                model,
                "cost",
                "foreign rows book the declared figure (`cost: fixed`) or run greedy \
                 (`cost: greedy` with the launch floor); the adapter promises no \
                 engine-computed `exact` measurement",
            ));
        }
    }
    Ok(ForeignRow {
        exe,
        cwd,
        args,
        key_file,
        model: model_file,
        model_dir,
        readiness_path,
        readiness_status,
        readiness_flag,
    })
}

/// Foreign adapter: argv from data through the closed placeholder set, typed
/// HTTP readiness, process mode only.
#[derive(Debug, Clone, Default)]
pub struct ForeignAdapter;

impl EngineAdapter for ForeignAdapter {
    fn engine_id(&self) -> &str {
        "foreign"
    }

    fn spec(&self, model: &ModelEntry, port: u16) -> Result<LaunchSpec, EngineError> {
        let row = validate_row(model).map_err(ForeignRowError::into_engine_error)?;
        let rejected = |reason: String| EngineError::Rejected {
            engine: "foreign".to_string(),
            model: model.name.clone(),
            reason,
        };
        let key_file = row
            .key_file
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());
        let model_path = row.model.as_ref().map(|p| p.to_string_lossy().into_owned());
        let model_dir = row
            .model_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned());
        let mut argv = Vec::with_capacity(row.args.len() + 1);
        argv.push(row.exe.to_string_lossy().into_owned());
        for token in &row.args {
            let mut rendered = token.clone();
            // `validate_row` proved every brace pair spells a known
            // placeholder; a pair whose value the row cannot supply is
            // impossible there, so `replace` stands for the full set.
            rendered = rendered.replace("{host}", FOREIGN_HOST);
            rendered = rendered.replace("{port}", &port.to_string());
            if rendered.contains("{key-file}") {
                let Some(path) = &key_file else {
                    return Err(rejected(
                        "`{key-file}` rendered without a validated key file".to_string(),
                    ));
                };
                rendered = rendered.replace("{key-file}", path);
            }
            if rendered.contains("{model-dir}") {
                // Replace the longer spelling first: `{model}` is a prefix
                // of `{model-dir}` and a naive replace would corrupt it.
                let Some(path) = &model_dir else {
                    return Err(rejected(
                        "`{model-dir}` rendered without a declared `foreign_model_dir`".to_string(),
                    ));
                };
                rendered = rendered.replace("{model-dir}", path);
            }
            if rendered.contains("{model}") {
                let Some(path) = &model_path else {
                    return Err(rejected(
                        "`{model}` rendered without a declared `foreign_model`".to_string(),
                    ));
                };
                rendered = rendered.replace("{model}", path);
            }
            // Defense in depth: after every substitution no brace may remain.
            if rendered.contains('{') || rendered.contains('}') {
                return Err(rejected(format!(
                    "`foreign_args` rendered with a brace left standing in `{rendered}`"
                )));
            }
            argv.push(rendered);
        }
        let readiness = match &row.readiness_flag {
            None => ReadinessSpec::Http {
                path: row.readiness_path.clone(),
                expect_status: row.readiness_status,
            },
            Some(field) => ReadinessSpec::HttpFlag {
                path: row.readiness_path.clone(),
                expect_status: row.readiness_status,
                field: field.clone(),
            },
        };
        Ok(LaunchSpec {
            argv,
            cwd: row.cwd,
            env: BTreeMap::new(),
            log_name: model.name.clone(),
            readiness,
            container: None,
            script: None,
            rendered_profile: None,
            // The first slice rides the job object's crash guarantee alone;
            // the custody sweep knows every other custodied engine by id.
            custody: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CategoryId;
    use crate::model::{CostClass, ModelEntry};

    /// A temp install: an engine file, a model file, a model directory, and a
    /// key file under `<dir>/.simpleharn/keys/` — the shape `validate_row`
    /// walks.
    fn fixture(overrides: &[(&str, &str)]) -> (std::path::PathBuf, ModelEntry) {
        let dir = crate::testutil::temp_dir("foreign-row");
        std::fs::write(dir.join("engine.exe"), b"e").expect("engine fixture");
        std::fs::write(dir.join("m.gguf"), b"w").expect("model fixture");
        std::fs::create_dir_all(dir.join("weights")).expect("weights dir");
        let keys = dir.join(".simpleharn").join("keys");
        std::fs::create_dir_all(&keys).expect("keys dir");
        std::fs::write(keys.join("server.key"), b"k").expect("key fixture");
        let exe = dir.join("engine.exe");
        let model_file = dir.join("m.gguf");
        let weights = dir.join("weights");
        let key_file = keys.join("server.key");
        let mut pairs: Vec<(&str, &str)> = vec![
            ("foreign_exe", exe.to_str().expect("utf-8")),
            (
                "foreign_args",
                "--bind, {host}, --lp, {port}, --model-path, {model}, --model-dir-path, {model-dir}, --key-file-path, {key-file}",
            ),
            ("foreign_model", model_file.to_str().expect("utf-8")),
            ("foreign_model_dir", weights.to_str().expect("utf-8")),
            ("foreign_key", "true"),
            ("foreign_key_file", key_file.to_str().expect("utf-8")),
        ];
        pairs.extend(overrides.iter().copied());
        let mut seen: std::collections::BTreeMap<String, String> = BTreeMap::new();
        for (k, v) in pairs {
            seen.insert(k.to_string(), v.to_string());
        }
        let model = ModelEntry {
            name: "foreign-test".to_string(),
            engine: "foreign".to_string(),
            category: CategoryId::Work,
            vram_gb: Some(10.0),
            ram_gb: None,
            gguf_size_gb: None,
            cost: CostClass::Fixed,
            vram_gate: crate::model::VramGate::default(),
            load_timeout_s: None,
            min_turn_s: None,
            measured_gb: None,
            measured_min_gb: None,
            measured_offload: None,
            measured_attribution: None,
            measured_profile: None,
            measured_ram_gb: None,
            measured_ram_min_gb: None,
            fit_gb: None,
            model_ref: None,
            serve_model: None,
            file: None,
            raw: seen,
            gpu: crate::model::GpuPlacement::Auto,
        };
        (dir, model)
    }

    fn spec_of(overrides: &[(&str, &str)]) -> LaunchSpec {
        let (_dir, model) = fixture(overrides);
        ForeignAdapter.spec(&model, 18199).expect("fixture renders")
    }

    fn refused(overrides: &[(&str, &str)]) -> String {
        let (_dir, model) = fixture(overrides);
        let error = match ForeignAdapter.spec(&model, 18199) {
            Ok(spec) => panic!("`{overrides:?}` must refuse, got argv {:?}", spec.argv),
            Err(error) => error,
        };
        error.to_string()
    }

    #[test]
    fn renders_substituted_argv_without_a_shell() {
        let (_dir, model) = fixture(&[]);
        let spec = ForeignAdapter.spec(&model, 18199).expect("fixture renders");
        assert_eq!(spec.argv[0], model.raw["foreign_exe"]);
        assert_eq!(spec.argv[1], "--bind");
        assert_eq!(spec.argv[2], FOREIGN_HOST);
        assert_eq!(spec.argv[3], "--lp");
        assert_eq!(spec.argv[4], "18199");
        let joined = spec.argv.join(" ");
        assert!(
            !joined.contains('{'),
            "no placeholder may survive: {joined}"
        );
        assert!(!spec.argv.iter().any(|t| t == "bash" || t == "cmd"));
        assert!(spec.container.is_none() && spec.script.is_none());
        assert!(spec.rendered_profile.is_none() && spec.custody.is_none());
        assert!(spec.env.is_empty());
    }

    #[test]
    fn cwd_defaults_to_the_exe_parent_and_an_override_wins() {
        let (_dir, model) = fixture(&[]);
        let spec = ForeignAdapter.spec(&model, 18199).expect("renders");
        assert_eq!(spec.cwd, _dir);
        let other = crate::testutil::temp_dir("foreign-cwd");
        let spec = spec_of(&[("foreign_cwd", other.to_str().expect("utf-8"))]);
        assert_eq!(spec.cwd, other);
    }

    #[test]
    fn inline_placeholder_spelling_renders_too() {
        let spec = spec_of(&[
            ("foreign_args", "--bind={host}, --lp={port}"),
            ("foreign_key", "false"),
            ("foreign_key_file", ""),
        ]);
        assert!(spec.argv.contains(&"--bind=127.0.0.1".to_string()));
        assert!(spec.argv.contains(&"--lp=18199".to_string()));
    }

    #[test]
    fn an_unknown_placeholder_refuses_naming_it() {
        let text = refused(&[("foreign_args", "--bind, {host}, --lp, {port}, --x, {gpu}")]);
        assert!(
            text.contains("{gpu}") && text.contains("foreign_args"),
            "{text}"
        );
        let text = refused(&[("foreign_args", "--bind, {host}, --lp, {port}, oops}")]);
        assert!(text.contains("foreign_args"), "{text}");
        let text = refused(&[("foreign_args", "--bind, {host}, --lp {port} --x {")]);
        assert!(
            text.contains("one word") || text.contains("unterminated"),
            "{text}"
        );
    }

    /// The scan-time door (`validate_row`) must refuse the brace shapes the
    /// render floor refuses: a stray `}` before a valid placeholder used to
    /// pass the scan and die only at render — after the eviction. Falsifier:
    /// the pre-`{` segment check removed and `oops}{host}` passes scan.
    #[test]
    fn a_stray_brace_before_a_placeholder_refuses_at_the_scan_door() {
        let (_dir, model) = fixture(&[("foreign_args", "--bind, oops}{host}, --lp, {port}")]);
        let text = validate_row(&model)
            .expect_err("`oops}{host}` must refuse at the scan door")
            .into_engine_error()
            .to_string();
        assert!(
            text.contains("stray") && text.contains("oops}{host}"),
            "{text}"
        );
    }

    /// A braced path value is a placeholder the row cannot carry: the
    /// substitution would reintroduce the brace into the rendered argv, so the
    /// scan door rejects a brace in every `foreign_*` path value, exactly as
    /// the render brace floor would. Falsifier: drop the brace check from
    /// `checked_path`/`checked_key_file` and a braced value passes scan, then
    /// dies at render.
    #[test]
    fn a_brace_in_a_path_value_refuses_naming_the_key() {
        let (base_dir, _model) = fixture(&[]);
        let base = base_dir.to_str().expect("utf-8");
        for key in [
            "foreign_exe",
            "foreign_cwd",
            "foreign_model",
            "foreign_model_dir",
            "foreign_key_file",
        ] {
            let (_dir, model) = fixture(&[(key, &format!("{base}/{{port}}x"))]);
            let text = validate_row(&model)
                .expect_err("`{key}` carrying a brace must refuse at the scan door")
                .into_engine_error()
                .to_string();
            assert!(
                text.contains(key) && text.contains("brace"),
                "`{key}` refused blind or not at all: {text}"
            );
        }
    }

    /// `foreign_args` is required: an absent or blank line would launch the
    /// bare exe on the engine's own default bind and port — the one shape
    /// this adapter exists to make impossible.
    #[test]
    fn absent_and_blank_foreign_args_refuse_naming_the_key() {
        for value in ["", "   "] {
            let (_dir, model) = fixture(&[("foreign_args", value)]);
            let text = validate_row(&model)
                .expect_err("a blank `foreign_args` must refuse")
                .into_engine_error()
                .to_string();
            assert!(
                text.contains("foreign_args"),
                "`{value}` refused blind: {text}"
            );
        }
        let (_dir, mut model) = fixture(&[]);
        model.raw.remove("foreign_args");
        let text = validate_row(&model)
            .expect_err("an absent `foreign_args` must refuse")
            .into_engine_error()
            .to_string();
        assert!(
            text.contains("foreign_args") && text.contains("missing"),
            "the named-missing refusal must name the key: {text}"
        );
    }

    #[test]
    fn host_and_port_placeholders_are_mandatory() {
        let text = refused(&[("foreign_args", "--mp, {model}, --kfp, {key-file}")]);
        assert!(text.contains("{host}"), "{text}");
        let text = refused(&[("foreign_args", "--bind, {host}, --kfp, {key-file}")]);
        assert!(text.contains("{port}"), "{text}");
    }

    #[test]
    fn harness_owned_flags_refuse_by_name_and_by_abbreviation() {
        for word in [
            "--host",
            "--hos",
            "--port",
            "--po",
            "--api-key",
            "--api-",
            "--model",
            "--mod",
            "--model-id",
            "--model-i",
            "--host=0.0.0.0",
        ] {
            let text = refused(&[(
                "foreign_args",
                &format!("--bind, {{host}}, --lp, {{port}}, {word}"),
            )]);
            assert!(
                text.contains("foreign_args") && text.contains(word.split('=').next().unwrap()),
                "`{word}` refused blind or not at all: {text}"
            );
        }
    }

    #[test]
    fn a_longer_engine_option_extending_a_reserved_name_passes() {
        let spec = spec_of(&[
            (
                "foreign_args",
                "--bind, {host}, --lp, {port}, --host-cache-mib, 64",
            ),
            ("foreign_key", "false"),
            ("foreign_key_file", ""),
        ]);
        assert!(spec.argv.contains(&"--host-cache-mib".to_string()));
    }

    #[test]
    fn key_file_requires_the_grant_of_foreign_key_and_its_own_shape() {
        // `{key-file}` without foreign_key refuses.
        let text = refused(&[("foreign_key", "false"), ("foreign_key_file", "")]);
        assert!(text.contains("{key-file}"), "{text}");
        // foreign_key on without a key file refuses.
        let text = refused(&[("foreign_key_file", "")]);
        assert!(text.contains("foreign_key_file"), "{text}");
        // A key file outside the harness key directory refuses.
        let (_dir, _) = fixture(&[]);
        let outside = _dir.join("id_rsa.key");
        std::fs::write(&outside, b"s").expect("outside fixture");
        let text = refused(&[("foreign_key_file", outside.to_str().expect("utf-8"))]);
        assert!(text.contains(".simpleharn/keys"), "{text}");
        // A subdirectory under keys refuses; a bare `.key` word passes.
        let keys = _dir.join(".simpleharn").join("keys");
        let sub = keys.join("sub");
        std::fs::create_dir_all(&sub).expect("sub dir");
        let nested = sub.join("s.key");
        std::fs::write(&nested, b"s").expect("nested fixture");
        let text = refused(&[("foreign_key_file", nested.to_str().expect("utf-8"))]);
        assert!(
            text.contains("subdirectory") || text.contains("directly"),
            "{text}"
        );
    }

    #[test]
    fn model_placeholders_need_their_declared_keys() {
        let text = refused(&[("foreign_model", "")]);
        assert!(
            text.contains("{model}") && text.contains("foreign_model"),
            "{text}"
        );
        let text = refused(&[("foreign_model_dir", "")]);
        assert!(
            text.contains("{model-dir}") && text.contains("foreign_model_dir"),
            "{text}"
        );
    }

    #[test]
    fn readiness_is_typed_with_documented_defaults() {
        let spec = spec_of(&[]);
        assert_eq!(
            spec.readiness,
            ReadinessSpec::Http {
                path: "/health".to_string(),
                expect_status: 200,
            }
        );
        let spec = spec_of(&[("foreign_readiness_flag", "loaded")]);
        assert_eq!(
            spec.readiness,
            ReadinessSpec::HttpFlag {
                path: "/health".to_string(),
                expect_status: 200,
                field: "loaded".to_string(),
            }
        );
        let spec = spec_of(&[
            ("foreign_readiness_path", "/v1/ping"),
            ("foreign_readiness_status", "204"),
        ]);
        assert_eq!(
            spec.readiness,
            ReadinessSpec::Http {
                path: "/v1/ping".to_string(),
                expect_status: 204,
            }
        );
        for (key, value) in [
            ("foreign_readiness_status", "99"),
            ("foreign_readiness_status", "600"),
            ("foreign_readiness_status", "not-a-code"),
            ("foreign_readiness_path", "health"),
            ("foreign_readiness_path", "/a b"),
            ("foreign_readiness_path", "/{port}"),
            ("foreign_readiness_flag", "a b"),
        ] {
            let text = refused(&[(key, value)]);
            assert!(text.contains(key), "{key}={value} refused blind: {text}");
        }
    }

    #[test]
    fn first_slice_refuses_container_and_stop_naming_the_key() {
        for key in ["foreign_stop", "foreign_container"] {
            let text = refused(&[(key, "later.sh")]);
            assert!(text.contains(key) && text.contains("later"), "{text}");
        }
    }

    #[test]
    fn booking_follows_the_declared_figure_rule() {
        let (_dir, mut model) = fixture(&[]);
        model.vram_gb = None;
        let text = ForeignAdapter
            .spec(&model, 18199)
            .expect_err("fixed cost without vram_gb must refuse")
            .to_string();
        assert!(text.contains("vram_gb"), "{text}");
        let (_dir, mut model) = fixture(&[]);
        model.cost = CostClass::Exact;
        let text = ForeignAdapter
            .spec(&model, 18199)
            .expect_err("exact cost must refuse")
            .to_string();
        assert!(text.contains("cost"), "{text}");
    }

    #[test]
    fn missing_exe_refuses_naming_the_key() {
        let text = refused(&[("foreign_exe", "")]);
        assert!(text.contains("foreign_exe"), "{text}");
        let text = refused(&[("foreign_exe", "engine.exe")]);
        assert!(text.contains("absolute"), "{text}");
    }

    #[test]
    fn empty_args_entry_and_whitespace_entry_refuse() {
        let text = refused(&[("foreign_args", "--bind, {host}, --lp, {port},")]);
        assert!(text.contains("empty entry"), "{text}");
        let text = refused(&[("foreign_args", "--bind, {host}, --lp, {port}, --a b")]);
        assert!(text.contains("one word"), "{text}");
    }

    #[test]
    fn a_bad_truthy_value_refuses_naming_the_key() {
        let text = refused(&[("foreign_key", "maybe")]);
        assert!(text.contains("foreign_key"), "{text}");
    }
}
