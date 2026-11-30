//! Repository Rust toolchain executables located through rustup.
//!
//! The selected tree's `rust-toolchain.toml` names one channel. Each declared
//! Rust program is the exact toolchain-owned file that
//! `rustup which --toolchain <channel>` reports, so the version probe, the
//! digest, and the analysis all reach that one file, and an analysis whose
//! search path starts at that file's directory reaches the same toolchain's
//! `rustc` and Cargo subcommands. Neither a rustup directory override, the
//! default toolchain, nor the directory an analysis runs in takes part, and
//! rustup may not install anything while the gate observes.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sill::{Argv, Completion, Environment};

use super::{ToolchainSource, resolve};
use crate::measure::{Bounds, spawn};
use crate::toolchain::captured::{Captured, Stream};

const TOOLCHAIN_FILE: &str = "rust-toolchain.toml";
const RUSTUP: &str = "rustup";
const AUTO_INSTALL: &str = "RUSTUP_AUTO_INSTALL";

#[derive(Deserialize)]
struct ToolchainFile {
    toolchain: ToolchainTable,
}

#[derive(Deserialize)]
struct ToolchainTable {
    channel: String,
}

/// The one channel the selected tree declares for its Rust toolchain.
pub(super) fn declared_channel(root: &Path) -> Result<String, String> {
    let path = root.join(TOOLCHAIN_FILE);
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("selected tree {TOOLCHAIN_FILE} could not be read: {error}"))?;
    let file = toml::from_str::<ToolchainFile>(&text).map_err(|error| {
        format!("selected tree {TOOLCHAIN_FILE} declares no toolchain channel: {error}")
    })?;
    if file.toolchain.channel.trim().is_empty() {
        return Err(format!(
            "selected tree {TOOLCHAIN_FILE} declares an empty toolchain channel"
        ));
    }
    Ok(file.toolchain.channel)
}

/// Locate one toolchain-owned program for the selected tree's declared channel.
pub(super) fn locate(
    program: &str,
    source: &ToolchainSource<'_>,
    bounds: &Bounds,
) -> Result<PathBuf, String> {
    let channel = declared_channel(source.root())?;
    let rim = source.rim();
    let rustup = resolve(RUSTUP, rim.directory(), rim.search_path())
        .ok_or_else(|| format!("{RUSTUP} did not resolve on the captured search path"))?;
    let request = format!("{RUSTUP} which --toolchain {channel} {program}");
    let argv = Argv::new(
        &rustup,
        ["which", "--toolchain", &channel, program].map(OsStr::new),
    )
    .map_err(|error| format!("{request} could not be declared: {error}"))?;
    let mut spec = bounds.spec(argv, source.root());
    spec.environment = rustup_environment(source.compiler_environment())
        .map_err(|error| format!("{request} environment was refused: {error}"))?;
    let outcome = spawn(spec)
        .map_err(|error| format!("{request} could not be launched: {error}"))?
        .wait()
        .map_err(|error| format!("{request} could not be observed: {error}"))?;
    let captured = Captured::of(&outcome);
    located(
        &request,
        captured.completion,
        captured.stdout,
        captured.stderr,
    )
}

/// The admitted compiler environment with rustup's implicit installation refused.
fn rustup_environment(inherited: &[(OsString, OsString)]) -> Result<Environment, String> {
    let mut entries = inherited
        .iter()
        .cloned()
        .collect::<BTreeMap<OsString, OsString>>();
    entries.insert(AUTO_INSTALL.into(), "0".into());
    Environment::new(entries).map_err(|error| error.to_string())
}

/// The one absolute path a successful `rustup which` printed.
fn located(
    request: &str,
    completion: &Completion,
    stdout: Option<Stream<'_>>,
    stderr: Option<Stream<'_>>,
) -> Result<PathBuf, String> {
    match completion {
        Completion::Exited(status) if status.success() => {}
        Completion::Exited(status) => {
            let diagnostic = stderr
                .map(|stream| String::from_utf8_lossy(stream.bytes).trim().to_owned())
                .unwrap_or_default();
            return Err(format!("{request} ended with {status}: {diagnostic}"));
        }
        Completion::TimedOut(_) => return Err(format!("{request} outlived its bound")),
        Completion::Cancelled(_) => return Err(format!("{request} was cancelled")),
    }
    let stdout = stdout
        .filter(|stream| stream.whole())
        .ok_or_else(|| format!("{request} printed no complete path"))?;
    let printed = std::str::from_utf8(stdout.bytes)
        .map_err(|_| format!("{request} printed a path that is not UTF-8"))?;
    let line = printed.strip_suffix('\n').unwrap_or(printed);
    let line = line.strip_suffix('\r').unwrap_or(line);
    let path = Path::new(line);
    if line.contains(['\n', '\r']) || !path.is_absolute() {
        return Err(format!(
            "{request} printed {line:?}, which is not one absolute path"
        ));
    }
    Ok(path.to_path_buf())
}

#[cfg(test)]
mod tests;
