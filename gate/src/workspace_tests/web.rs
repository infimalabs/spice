//! Match each staged Trunk Rust pipeline to its exact Cargo target.

use super::*;
use crate::trunk::{App, RustEntry};

#[derive(Debug)]
pub(crate) struct WebCheck {
    pub entry: String,
    pub config: Option<String>,
    pub cargo: Vec<Vec<String>>,
}

pub(crate) fn web_checks_at(
    root: &Path,
    base: Option<(&Path, &[App])>,
    apps: &[App],
    changes: &[String],
    environment: &Environment,
    cargo: &OsStr,
) -> Result<Vec<WebCheck>, WorkspaceTestError> {
    if apps.is_empty() {
        return Ok(Vec::new());
    }
    let root = canonical_root(root);
    let inventory = acquire_inventory(&root, environment, cargo)
        .map_err(|error| entry_error(&apps[0], error))?;
    let base_inventory = base
        .filter(|(root, apps)| !apps.is_empty() && root.join("Cargo.toml").is_file())
        .map(|(root, apps)| {
            let root = canonical_root(root);
            let inventory = acquire_inventory(&root, environment, cargo)
                .map_err(|error| entry_error(&apps[0], error))?;
            Ok::<_, WorkspaceTestError>((root, inventory, apps))
        })
        .transpose()?;
    select_web_checks(&root, &inventory, base_inventory.as_ref(), apps, changes)
}

fn canonical_root(root: &Path) -> PathBuf {
    fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf())
}

fn select_web_checks(
    root: &Path,
    inventory: &Inventory,
    base: Option<&(PathBuf, Inventory, &[App])>,
    apps: &[App],
    changes: &[String],
) -> Result<Vec<WebCheck>, WorkspaceTestError> {
    let all = changes.is_empty() || changes.iter().any(|change| workspace_authority(change));
    let mut checks = Vec::new();
    for app in apps {
        if !all
            && !reaches(app, root, inventory, changes)
            && !base.is_some_and(|(root, inventory, apps)| {
                apps.iter()
                    .find(|previous| previous.entry == app.entry)
                    .is_some_and(|previous| reaches(previous, root, inventory, changes))
            })
        {
            continue;
        }
        if let Some(reason) = &app.refusal {
            return Err(entry_error(app, reason));
        }
        checks.push(WebCheck {
            entry: app.entry.clone(),
            config: app.config.clone(),
            cargo: targets(app, root, inventory)?
                .into_iter()
                .map(|(rust, package, target)| clippy(rust, package, target))
                .collect(),
        });
    }
    Ok(checks)
}

fn workspace_authority(path: &str) -> bool {
    matches!(
        path,
        "Cargo.toml"
            | "Cargo.lock"
            | "rust-toolchain"
            | "rust-toolchain.toml"
            | ".cargo/config.toml"
            | ".cargo/config"
    )
}

type WebTarget<'a> = (&'a RustEntry, &'a PackageInventory, &'a TargetIdentity);

fn targets<'a>(
    app: &'a App,
    root: &Path,
    inventory: &'a Inventory,
) -> Result<Vec<WebTarget<'a>>, WorkspaceTestError> {
    app.rust.iter().map(|rust| {
        let package = package_for(root, inventory, rust)
            .ok_or_else(|| entry_error(app, format!("{} is not a Cargo workspace member manifest", rust.manifest)))?;
        check_dependency_boundary(app, package, inventory)?;
        let target = target_for(package, rust).ok_or_else(|| {
            entry_error(app, format!("{} has no unique WASM target for the Rust link; name a bin, example, or artifact", rust.manifest))
        })?;
        Ok((rust, package, target))
    }).collect()
}

fn package_for<'a>(
    root: &Path,
    inventory: &'a Inventory,
    rust: &RustEntry,
) -> Option<&'a PackageInventory> {
    let manifest = root.join(&rust.manifest);
    inventory
        .packages
        .iter()
        .find(|package| package.root.join("Cargo.toml") == manifest)
}

fn target_for<'a>(package: &'a PackageInventory, rust: &RustEntry) -> Option<&'a TargetIdentity> {
    let mut matching = package
        .declared_targets
        .iter()
        .filter(|target| wasm_target(rust, target));
    matching.next().filter(|_| matching.next().is_none())
}

fn check_dependency_boundary(
    app: &App,
    owner: &PackageInventory,
    inventory: &Inventory,
) -> Result<(), WorkspaceTestError> {
    let mut pending = vec![owner];
    let mut seen = BTreeSet::from([&owner.root]);
    while let Some(package) = pending.pop() {
        for path in &package.dependencies {
            if seen.insert(path) {
                let dependency = inventory.packages.iter().find(|candidate| candidate.root == *path)
                    .ok_or_else(|| entry_error(app, format!("package {:?} names a path dependency outside the selected Cargo workspace: {}", package.name, path.display())))?;
                pending.push(dependency);
            }
        }
    }
    Ok(())
}

fn wasm_target(rust: &RustEntry, target: &TargetIdentity) -> bool {
    let kind = |name| target.kind.split('+').any(|kind| kind == name);
    if let Some(name) = &rust.target_name
        && name != &target.name
    {
        return false;
    }
    match (&rust.bin, &rust.example) {
        (Some(name), None) => kind("bin") && name == &target.name,
        (None, Some(name)) => kind("example") && name == &target.name,
        (None, None) => kind("bin") || kind("cdylib"),
        (Some(_), Some(_)) => false,
    }
}

fn reaches(app: &App, root: &Path, inventory: &Inventory, changes: &[String]) -> bool {
    changes.iter().any(|path| app.reads(path))
        || app.rust.iter().any(|rust| {
            let Some(owner) = package_for(root, inventory, rust) else {
                // A missing member cannot supply metadata. Its named manifest
                // and directory still matter if staged changes can repair it.
                let manifest = Path::new(&rust.manifest);
                return changes.iter().any(|change| {
                    change == &rust.manifest
                        || manifest.parent().is_some_and(|dir| {
                            !dir.as_os_str().is_empty() && Path::new(change).starts_with(dir)
                        })
                });
            };
            let target = target_for(owner, rust);
            let mut seen = BTreeSet::new();
            let mut pending = vec![owner];
            while let Some(package) = pending.pop() {
                if !seen.insert(&package.id) {
                    continue;
                }
                if changes
                    .iter()
                    .any(|change| cargo_input(root, change, package, owner, target))
                {
                    return true;
                }
                pending.extend(
                    inventory
                        .packages
                        .iter()
                        .filter(|dependency| package.dependencies.contains(&dependency.root)),
                );
            }
            false
        })
}

fn cargo_input(
    root: &Path,
    change: &str,
    package: &PackageInventory,
    owner: &PackageInventory,
    target: Option<&TargetIdentity>,
) -> bool {
    let path = root.join(change);
    if path == package.root.join("Cargo.toml") {
        return true;
    }
    package
        .declared_targets
        .iter()
        .filter(|candidate| {
            candidate.kind.split('+').any(|kind| {
                matches!(
                    kind,
                    "lib" | "rlib" | "cdylib" | "proc-macro" | "custom-build"
                )
            }) || (package.id == owner.id && target.is_none_or(|target| *candidate == target))
        })
        .any(|candidate| {
            path == candidate.source
                || candidate
                    .declared_path_sources
                    .iter()
                    .any(|declared| !declared.test_only && declared.path == path)
        })
}

fn clippy(rust: &RustEntry, package: &PackageInventory, target: &TargetIdentity) -> Vec<String> {
    let mut args = vec![
        "clippy".into(),
        "--locked".into(),
        "--package".into(),
        package.name.clone(),
        "--target=wasm32-unknown-unknown".into(),
    ];
    if target.kind.split('+').any(|kind| kind == "bin") {
        args.extend(["--bin".into(), target.name.clone()]);
    } else if target.kind.split('+').any(|kind| kind == "example") {
        args.extend(["--example".into(), target.name.clone()]);
    } else {
        args.push("--lib".into());
    }
    if let Some(profile) = &rust.profile {
        args.push(format!("--profile={profile}"));
    }
    if rust.all_features {
        args.push("--all-features".into());
    } else {
        if rust.no_default_features {
            args.push("--no-default-features".into());
        }
        if !rust.features.is_empty() {
            args.extend(["--features".into(), rust.features.join(",")]);
        }
    }
    args.extend(["--".into(), "-D".into(), "warnings".into()]);
    args
}

fn entry_error(app: &App, error: impl fmt::Display) -> WorkspaceTestError {
    WorkspaceTestError::new(format!("Trunk entry {:?}: {error}", app.entry))
}

#[cfg(test)]
mod tests;
