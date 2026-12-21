//! Request-scoped scratch shared by the provider and the isolated guest.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Keep the name short because MSVC `link.exe` is not long-path aware.
/// The challenge prefix is unique on a disposable runner.
pub(super) fn root(temp: &Path, challenge: &str) -> PathBuf {
    temp.join(format!("hosted-{}", &challenge[..16]))
}

pub(super) fn create_empty(path: &Path) -> Result<(), String> {
    remove(path)?;
    fs::create_dir(path)
        .map_err(|error| format!("cannot create scratch {}: {error}", path.display()))
}

pub(super) fn remove(path: &Path) -> Result<(), String> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!(
            "cannot tear down scratch {}: {error}",
            path.display()
        )),
    }
}
