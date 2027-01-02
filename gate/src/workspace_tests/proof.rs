//! Stable proof actions for canonical Cargo typecheck and test shards.

use super::*;
use crate::execution_diagnostics::{
    self, CargoPrebuildObservation, CargoTestClock, ExecutionPhase,
};

mod input_provenance;
mod progress;

use input_provenance::selected_package_input_paths;
pub use progress::{CargoGateActivity, CargoGateObserver, CargoGateOutput};
use progress::{notify, observe_cargo};

const DIGEST_HEX_LENGTH: usize = 64;
const RUST_TEST_THREADS: &str = "RUST_TEST_THREADS";
/// A shard compiles its selected tree once, so incremental sessions are
/// never reused; left on, they double the warm output under the lane bound.
const CARGO_INCREMENTAL: &str = "CARGO_INCREMENTAL";
/// Ordinary gate lanes that share one host. Each proof shard schedules its
/// Cargo jobs and harness threads within one lane's share of the host.
const PROOF_HOST_LANES: usize = 4;

/// One lane's share of host parallelism. A scheduling input, never proof
/// content: it reaches the shard only through its execution environment.
fn proof_host_share() -> usize {
    (thread::available_parallelism().map_or(1, usize::from) / PROOF_HOST_LANES).max(1)
}

const WINDOWS_TARGET: &str = "x86_64-pc-windows-msvc";
/// Rustflags each Windows cross-target shard appends to the inherited ones.
/// The host lint pass already runs clippy over every non-`cfg(windows)` line,
/// so the cross-target shard only has to compile the Windows cfg of the same
/// crates: `cargo check` with rustc warnings denied keeps the type-error and
/// Windows-only-diagnostic guarantee at the cost of the check phase alone,
/// instead of clippy's lint pass on top.
const WINDOWS_DENY_WARNINGS: [&str; 2] = ["-D", "warnings"];
const RUSTFLAGS: &str = "RUSTFLAGS";
/// Cargo reads exactly one rustflags source, this one first: ahead of
/// `RUSTFLAGS`, `target.<triple>.rustflags`, and `build.rustflags`. A flag
/// pinned here cannot be displaced by an inherited setting.
const CARGO_ENCODED_RUSTFLAGS: &str = "CARGO_ENCODED_RUSTFLAGS";
/// Cargo's separator between `CARGO_ENCODED_RUSTFLAGS` elements.
const ENCODED_RUSTFLAGS_SEPARATOR: &str = "\u{1f}";
const WINDOWS_TOOLCHAIN_PIN: &str = "dist/windows/msvc.toml";
/// The Windows shard's action scope: the whole workspace, not one package.
const WINDOWS_TYPECHECK_SCOPE: &str = "workspace";
const WINDOWS_TYPECHECK_IDENTITY: &str = "windows-x86_64-pc-windows-msvc-all-targets";

/// Whether one complete staged tree declares the repository Windows toolchain.
#[must_use]
pub fn windows_typechecks_declared_at(root: &Path) -> bool {
    root.join(WINDOWS_TOOLCHAIN_PIN).is_file()
}

/// Logical Cargo work represented by one independently reusable receipt.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CargoGateShardKind {
    Typecheck,
    Test,
}

/// One stable canonical Cargo command and its complete selected-tree closure.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct CargoGateShard {
    kind: CargoGateShardKind,
    action_id: String,
    package: String,
    /// Dispatch priority for this change, never part of receipt authority.
    #[serde(skip)]
    directly_changed: bool,
    /// A test shard's package manifest relative to the selected root.
    #[serde(skip_serializing_if = "Option::is_none")]
    manifest: Option<String>,
    targets: Vec<String>,
    argv: Vec<String>,
    /// Rustflags appended to the inherited ones through Cargo's
    /// highest-precedence source; empty leaves rustflags exactly as retained.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    appended_rustflags: Vec<String>,
    input_paths: Vec<String>,
    compile_time_producers: Vec<CargoCompileTimeProducer>,
    compile_time_authorities: Vec<CargoCompileTimeAuthority>,
    #[serde(skip_serializing_if = "Option::is_none")]
    external_source: Option<CargoExternalSourceAuthority>,
    reuse: CargoShardReuse,
}

/// Immutable Cargo source-store generation covering external package producers.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct CargoExternalSourceAuthority {
    version: u64,
    generation: String,
    manifest: String,
}

impl CargoExternalSourceAuthority {
    pub fn new(generation: String, manifest: String) -> Result<Self, WorkspaceTestError> {
        if !canonical_digest(&generation) || !canonical_digest(&manifest) {
            return Err(WorkspaceTestError::new(
                "Cargo external source authority requires canonical generation and manifest digests",
            ));
        }
        Ok(Self {
            version: 1,
            generation,
            manifest,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
enum CargoShardReuse {
    Reusable,
    NonCacheable { reason: String },
}

/// One executable compile-time target in the shard's resolved Cargo graph.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CargoCompileTimeProducer {
    package_id: String,
    package: String,
    target: String,
    kind: String,
    external: bool,
    selected_tree_authority: bool,
    source_generation_eligible: bool,
}

/// Closed executable compile-time derivation reached by one Cargo shard.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CargoCompileTimeAuthority {
    pub(super) package: String,
    pub(super) target: String,
    pub(super) kind: String,
    pub(super) input_paths: Vec<String>,
    pub(super) environment: Vec<String>,
    pub(super) generated_outputs: Vec<String>,
}

impl CargoGateShard {
    #[must_use]
    pub const fn kind(&self) -> CargoGateShardKind {
        self.kind
    }

    #[must_use]
    pub fn action_id(&self) -> &str {
        &self.action_id
    }

    #[must_use]
    pub fn package(&self) -> &str {
        &self.package
    }

    /// Whether this host shard proves a package directly reached by a changed source.
    #[must_use]
    pub const fn directly_changed(&self) -> bool {
        self.directly_changed
    }

    #[must_use]
    pub fn targets(&self) -> &[String] {
        &self.targets
    }

    #[must_use]
    pub fn argv(&self) -> &[String] {
        &self.argv
    }

    #[must_use]
    pub fn input_paths(&self) -> &[String] {
        &self.input_paths
    }

    /// Why this shard must not derive or consult reusable proof identity.
    #[must_use]
    pub fn non_cacheable_reason(&self) -> Option<&str> {
        match &self.reuse {
            CargoShardReuse::Reusable => None,
            CargoShardReuse::NonCacheable { reason } => Some(reason),
        }
    }
}

/// Canonical Cargo actions selected from one immutable source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CargoGateShardPlan {
    typechecks: Vec<CargoGateShard>,
    tests: Vec<CargoGateShard>,
}

/// Authorities required to derive canonical Cargo proof shards.
pub struct CargoGateShardPlanning<'a> {
    pub root: &'a Path,
    pub base: Option<&'a Path>,
    pub source: wire::Digest,
    pub changed_sources: &'a [String],
    pub selected_paths: &'a [String],
    pub include_windows_typechecks: bool,
    pub environment: Environment,
    pub cargo: &'a OsStr,
    pub external_source: Option<CargoExternalSourceAuthority>,
    pub include_tests: bool,
}

impl CargoGateShardPlan {
    #[must_use]
    pub fn typechecks(&self) -> &[CargoGateShard] {
        &self.typechecks
    }

    #[must_use]
    pub fn tests(&self) -> &[CargoGateShard] {
        &self.tests
    }
}

/// Typed successful result committed to one Cargo shard receipt.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct CargoGateShardResult {
    action_id: String,
    completion: String,
}

/// Plan package-and-target Cargo proof actions from canonical metadata and reach.
///
/// `selected_paths` must be the complete regular-file inventory of `root`.
/// Package closures include the package, transitive local workspace dependencies,
/// workspace Cargo authorities, declared compile-time path inputs, and every
/// changed path whose provenance selected the shard.
pub fn plan_cargo_gate_shards_at(
    planning: CargoGateShardPlanning<'_>,
) -> Result<CargoGateShardPlan, WorkspaceTestError> {
    let environment = planning.environment.clone();
    let cargo = planning.cargo;
    plan_cargo_gate_shards(planning, |root| {
        acquire_resolved_inventory(root, &environment, cargo)
    })
}

/// Plan Cargo proof shards from the resolved inventory `acquire` reports for
/// the selected root and, when removed Rust source requires it, the base root.
fn plan_cargo_gate_shards(
    planning: CargoGateShardPlanning<'_>,
    mut acquire: impl FnMut(&Path) -> Result<Inventory, WorkspaceTestError>,
) -> Result<CargoGateShardPlan, WorkspaceTestError> {
    let CargoGateShardPlanning {
        root,
        base,
        source,
        changed_sources,
        selected_paths,
        include_windows_typechecks,
        environment: _,
        cargo: _,
        external_source,
        include_tests,
    } = planning;
    let mut inventory = acquire(root)?;
    if cargo_workspace_base_inventory_required(root, changed_sources)? {
        let base = base.ok_or_else(|| {
            WorkspaceTestError::new(
                "removed Rust source requires exact base-tree Cargo ownership inventory",
            )
        })?;
        let base_inventory = acquire(base)?;
        inventory.retain_removed_target_ownership(root, &base_inventory, base, changed_sources)?;
    }

    let mut source_analysis = CompileTimeSourceAnalysis::default();
    let provenance = typecheck_provenance(&inventory, root, changed_sources)?;
    let mut typechecks = typecheck_shards(
        &inventory,
        root,
        changed_sources,
        &provenance,
        selected_paths,
        &mut source_analysis,
        external_source.as_ref(),
    )?;
    if include_windows_typechecks {
        typechecks.push(windows_typecheck_shard(
            &inventory,
            root,
            &provenance,
            selected_paths,
            &mut source_analysis,
            external_source.as_ref(),
        )?);
    }

    let mut tests = if include_tests {
        let report = selection_plan(&inventory, root, source, changed_sources)?.into_report();
        let selected = inventory.selected(root, report.tests())?;
        let by_target = report.edges().iter().fold(
            BTreeMap::<String, Vec<String>>::new(),
            |mut sources, edge| {
                sources
                    .entry(edge.test().to_owned())
                    .or_default()
                    .push(edge.source().to_owned());
                sources
            },
        );
        let test_packages = partition_with_target_limit(&selected, PROOF_TARGETS_PER_SHARD);
        validate_partition_with_target_limit(&selected, &test_packages, PROOF_TARGETS_PER_SHARD)?;
        let test_sources = TestSources {
            by_target,
            direct_packages: typechecks
                .iter()
                .filter(|shard| shard.directly_changed())
                .map(CargoGateShard::package)
                .collect(),
        };
        test_packages
            .iter()
            .map(|package| {
                test_shard(
                    &inventory,
                    root,
                    package,
                    selected_paths,
                    &test_sources,
                    &mut source_analysis,
                    external_source.as_ref(),
                )
            })
            .collect::<Result<Vec<_>, _>>()?
    } else {
        Vec::new()
    };

    typechecks.sort_by(|left, right| left.action_id.cmp(&right.action_id));
    tests.sort_by(|left, right| left.action_id.cmp(&right.action_id));
    Ok(CargoGateShardPlan { typechecks, tests })
}

fn typecheck_shards(
    inventory: &Inventory,
    root: &Path,
    changed_sources: &[String],
    sources: &BTreeMap<(String, String), Vec<String>>,
    selected_paths: &[String],
    source_analysis: &mut CompileTimeSourceAnalysis,
    external_source: Option<&CargoExternalSourceAuthority>,
) -> Result<Vec<CargoGateShard>, WorkspaceTestError> {
    let reach = selection::cargo_check_selections(inventory, root, changed_sources)?;
    let mut shards = Vec::new();
    for check in &reach {
        for targets in check.target_groups() {
            let provenance = targets
                .iter()
                .filter_map(|target| sources.get(&(check.name.clone(), target.identity.clone())))
                .flatten()
                .cloned()
                .collect::<Vec<_>>();
            let authority = package_input_authority(
                inventory,
                root,
                &check.name,
                selected_paths,
                &provenance,
                source_analysis,
                external_source,
            )?;
            shards.push(CargoGateShard {
                kind: CargoGateShardKind::Typecheck,
                action_id: format!(
                    "cargo:typecheck:{}::{}",
                    check.name,
                    check_identity(&targets)
                ),
                package: check.name.clone(),
                directly_changed: check.directly_changed,
                manifest: None,
                targets: targets
                    .iter()
                    .map(|target| target.identity.clone())
                    .collect(),
                argv: CargoTargetSelection::clippy_arguments(&check.name, &targets),
                appended_rustflags: Vec::new(),
                input_paths: authority.input_paths,
                compile_time_producers: authority.producers,
                compile_time_authorities: authority.compile_time,
                external_source: authority.external_source,
                reuse: authority.reuse,
            });
        }
    }
    Ok(shards)
}

/// Windows is checked by one Cargo invocation over every workspace target.
/// Per-package invocations each re-resolved features and rebuilt the shared
/// dependency graph; one invocation checks the graph once and leaves no
/// crate's Windows-only code or tests unchecked. Its changed-source
/// provenance is every source a host check selection reaches; files any
/// package reads at compile time stay inputs whatever changed.
fn windows_typecheck_shard(
    inventory: &Inventory,
    root: &Path,
    provenance: &BTreeMap<(String, String), Vec<String>>,
    selected_paths: &[String],
    source_analysis: &mut CompileTimeSourceAnalysis,
    external_source: Option<&CargoExternalSourceAuthority>,
) -> Result<CargoGateShard, WorkspaceTestError> {
    let changed_sources = provenance
        .values()
        .flatten()
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let packages = inventory.packages.iter().collect::<Vec<_>>();
    let mut authority = packages_input_authority(
        inventory,
        root,
        &packages,
        selected_paths,
        &changed_sources,
        source_analysis,
        external_source,
    )?;
    authority.input_paths.push(WINDOWS_TOOLCHAIN_PIN.to_owned());
    authority.input_paths.sort();
    authority.input_paths.dedup();
    Ok(CargoGateShard {
        kind: CargoGateShardKind::Typecheck,
        action_id: format!(
            "cargo:typecheck:{WINDOWS_TYPECHECK_SCOPE}::{WINDOWS_TYPECHECK_IDENTITY}"
        ),
        package: WINDOWS_TYPECHECK_SCOPE.to_owned(),
        directly_changed: false,
        manifest: None,
        targets: vec![WINDOWS_TYPECHECK_IDENTITY.to_owned()],
        argv: [
            "check",
            "--locked",
            "--workspace",
            "--all-targets",
            "--target",
            WINDOWS_TARGET,
            "--message-format=json-render-diagnostics",
        ]
        .map(str::to_owned)
        .to_vec(),
        appended_rustflags: WINDOWS_DENY_WARNINGS.map(str::to_owned).to_vec(),
        input_paths: authority.input_paths,
        compile_time_producers: authority.producers,
        compile_time_authorities: authority.compile_time,
        external_source: authority.external_source,
        reuse: authority.reuse,
    })
}

fn typecheck_provenance(
    inventory: &Inventory,
    root: &Path,
    changed_sources: &[String],
) -> Result<BTreeMap<(String, String), Vec<String>>, WorkspaceTestError> {
    let mut provenance = BTreeMap::<(String, String), Vec<String>>::new();
    for source in changed_sources {
        for check in
            selection::cargo_check_selections(inventory, root, std::slice::from_ref(source))?
        {
            for target in check.targets {
                provenance
                    .entry((check.name.clone(), target.identity))
                    .or_default()
                    .push(source.clone());
            }
        }
    }
    Ok(provenance)
}

struct TestSources<'a> {
    by_target: BTreeMap<String, Vec<String>>,
    direct_packages: BTreeSet<&'a str>,
}

fn test_shard(
    inventory: &Inventory,
    root: &Path,
    package: &PackageInventory,
    selected_paths: &[String],
    test_sources: &TestSources<'_>,
    source_analysis: &mut CompileTimeSourceAnalysis,
    external_source: Option<&CargoExternalSourceAuthority>,
) -> Result<CargoGateShard, WorkspaceTestError> {
    // Every test shard names the same workspace-wide prebuild so dependency
    // features unify across the workspace. Job and test-thread limits are
    // scheduling, not proof content.
    let mut argv = prebuild::workspace_test_arguments(inventory);
    argv.extend([
        "--no-run".to_owned(),
        "--message-format=json-render-diagnostics".to_owned(),
    ]);
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let manifest = relative_manifest(&canonical_root, package)?;
    let targets = package
        .targets
        .iter()
        .map(TargetIdentity::display)
        .collect::<Vec<_>>();
    let identity = targets.join(",");
    let provenance = targets
        .iter()
        .flat_map(|target| {
            test_sources
                .by_target
                .get(&format!("{}::{target}", package.name))
                .into_iter()
                .flatten()
                .cloned()
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    let mut authority = package_input_authority(
        inventory,
        root,
        &package.name,
        selected_paths,
        &provenance,
        source_analysis,
        external_source,
    )?;
    // Workspace-wide feature unification lets any member manifest change the
    // features this shard's units compile with.
    for member in &inventory.packages {
        authority
            .input_paths
            .push(relative_manifest(&canonical_root, member)?);
    }
    authority.input_paths.sort();
    authority.input_paths.dedup();
    Ok(CargoGateShard {
        kind: CargoGateShardKind::Test,
        action_id: format!("cargo:test:{}::{identity}", package.name),
        package: package.name.clone(),
        directly_changed: test_sources.direct_packages.contains(package.name.as_str()),
        manifest: Some(manifest),
        targets,
        argv,
        appended_rustflags: Vec::new(),
        input_paths: authority.input_paths,
        compile_time_producers: authority.producers,
        compile_time_authorities: authority.compile_time,
        external_source: authority.external_source,
        reuse: authority.reuse,
    })
}

/// `package`'s manifest relative to the canonical selected root.
fn relative_manifest(
    canonical_root: &Path,
    package: &PackageInventory,
) -> Result<String, WorkspaceTestError> {
    let relative = package.root.strip_prefix(canonical_root).map_err(|_| {
        WorkspaceTestError::new(format!(
            "Cargo package {:?} root {} escapes selected root {}",
            package.name,
            package.root.display(),
            canonical_root.display(),
        ))
    })?;
    path_text(&relative.join("Cargo.toml"))
}

struct CargoPackageInputAuthority {
    input_paths: Vec<String>,
    producers: Vec<CargoCompileTimeProducer>,
    compile_time: Vec<CargoCompileTimeAuthority>,
    external_source: Option<CargoExternalSourceAuthority>,
    reuse: CargoShardReuse,
}

fn package_input_authority(
    inventory: &Inventory,
    root: &Path,
    package_name: &str,
    selected_paths: &[String],
    changed_sources: &[String],
    source_analysis: &mut CompileTimeSourceAnalysis,
    external_source: Option<&CargoExternalSourceAuthority>,
) -> Result<CargoPackageInputAuthority, WorkspaceTestError> {
    let package = inventory
        .packages
        .iter()
        .find(|package| package.name == package_name)
        .ok_or_else(|| {
            WorkspaceTestError::new(format!("Cargo package {package_name:?} vanished"))
        })?;
    packages_input_authority(
        inventory,
        root,
        &[package],
        selected_paths,
        changed_sources,
        source_analysis,
        external_source,
    )
}

/// The selected-tree closure one Cargo invocation over `packages` compiles.
fn packages_input_authority(
    inventory: &Inventory,
    root: &Path,
    packages: &[&PackageInventory],
    selected_paths: &[String],
    changed_sources: &[String],
    source_analysis: &mut CompileTimeSourceAnalysis,
    external_source: Option<&CargoExternalSourceAuthority>,
) -> Result<CargoPackageInputAuthority, WorkspaceTestError> {
    let canonical_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut roots = BTreeSet::new();
    let mut external_local_dependencies = BTreeSet::new();
    let mut producers = Vec::new();
    for package in packages {
        let (reached, external) = reached_local_package_roots(inventory, &canonical_root, package);
        roots.extend(reached);
        external_local_dependencies.extend(external);
        producers.extend(resolved_compile_time_producers(inventory, &package.id)?);
    }
    producers.sort();
    producers.dedup();
    let mut inputs = selected_package_input_paths(
        inventory,
        &canonical_root,
        &roots,
        selected_paths,
        changed_sources,
    )?;
    let unsafe_authorities = unsafe_compile_time_authorities(
        &producers,
        CompileTimeExternal {
            local_dependencies: &external_local_dependencies,
            source: external_source,
        },
    );
    let (compile_time, reuse) = compile_time_reuse(&unsafe_authorities, || {
        compile_time_authorities(
            inventory,
            &canonical_root,
            &roots,
            selected_paths,
            &mut inputs,
            source_analysis,
        )
    });
    let uses_external_source = producers
        .iter()
        .any(|producer| producer.source_generation_eligible);
    Ok(CargoPackageInputAuthority {
        input_paths: inputs.into_iter().collect(),
        producers,
        compile_time,
        external_source: uses_external_source
            .then(|| external_source.cloned())
            .flatten(),
        reuse,
    })
}

fn reached_local_package_roots(
    inventory: &Inventory,
    canonical_root: &Path,
    package: &PackageInventory,
) -> (BTreeSet<PathBuf>, BTreeSet<PathBuf>) {
    let mut roots = BTreeSet::new();
    let mut pending = VecDeque::from([package.root.clone()]);
    let mut external = BTreeSet::new();
    while let Some(package_root) = pending.pop_front() {
        if !roots.insert(package_root.clone()) {
            continue;
        }
        let Some(package) = inventory
            .packages
            .iter()
            .find(|candidate| candidate.root == package_root)
        else {
            continue;
        };
        for dependency in &package.dependencies {
            if dependency.starts_with(canonical_root) {
                pending.push_back(dependency.clone());
            } else {
                external.insert(dependency.clone());
            }
        }
    }
    (roots, external)
}

struct CompileTimeExternal<'a> {
    local_dependencies: &'a BTreeSet<PathBuf>,
    source: Option<&'a CargoExternalSourceAuthority>,
}

/// Every producer or dependency that denies compile-time reuse, named for
/// the refusal.
fn unsafe_compile_time_authorities(
    producers: &[CargoCompileTimeProducer],
    external: CompileTimeExternal<'_>,
) -> Vec<String> {
    let mut unsafe_authorities = producers
        .iter()
        .filter(|producer| {
            (!producer.selected_tree_authority && !producer.source_generation_eligible)
                || (producer.source_generation_eligible && external.source.is_none())
        })
        .map(|producer| {
            format!(
                "{} {}::{} ({})",
                if producer.external {
                    "external"
                } else {
                    "non-workspace"
                },
                producer.package,
                producer.target,
                producer.kind,
            )
        })
        .collect::<Vec<_>>();
    unsafe_authorities.extend(external.local_dependencies.iter().map(|dependency| {
        format!(
            "external local dependency {}",
            dependency
                .file_name()
                .unwrap_or(dependency.as_os_str())
                .to_string_lossy(),
        )
    }));
    unsafe_authorities
}

/// Decide shard reuse: an empty `unsafe_authorities` list admits the
/// compile-time authorities `authorities` derives; anything else, or a
/// derivation failure, makes the shard non-cacheable with that reason.
fn compile_time_reuse(
    unsafe_authorities: &[String],
    authorities: impl FnOnce() -> Result<Vec<CargoCompileTimeAuthority>, WorkspaceTestError>,
) -> (Vec<CargoCompileTimeAuthority>, CargoShardReuse) {
    if unsafe_authorities.is_empty() {
        match authorities() {
            Ok(authorities) => (authorities, CargoShardReuse::Reusable),
            Err(error) => (
                Vec::new(),
                CargoShardReuse::NonCacheable {
                    reason: error.to_string(),
                },
            ),
        }
    } else {
        (
            Vec::new(),
            CargoShardReuse::NonCacheable {
                reason: format!(
                    "resolved Cargo graph reaches dependencies or executable compile-time producers without bounded selected-tree authority: {}",
                    unsafe_authorities.join(", "),
                ),
            },
        )
    }
}

fn resolved_compile_time_producers(
    inventory: &Inventory,
    package_id: &str,
) -> Result<Vec<CargoCompileTimeProducer>, WorkspaceTestError> {
    let mut pending = VecDeque::from([package_id.to_owned()]);
    let mut visited = BTreeSet::new();
    let mut producers = Vec::new();
    while let Some(id) = pending.pop_front() {
        if !visited.insert(id.clone()) {
            continue;
        }
        let package = inventory.resolution.packages.get(&id).ok_or_else(|| {
            WorkspaceTestError::new(format!(
                "Cargo shard root or dependency {id:?} is absent from resolved package inventory",
            ))
        })?;
        for target in &package.compile_time_targets {
            producers.push(CargoCompileTimeProducer {
                package_id: package.authority_id.clone(),
                package: package.name.clone(),
                target: target.name.clone(),
                kind: target.kind.clone(),
                external: package.external,
                selected_tree_authority: inventory
                    .packages
                    .iter()
                    .any(|workspace| workspace.id == package.id),
                source_generation_eligible: package.external
                    && !package.authority_id.starts_with("external-path#"),
            });
        }
        let dependencies = inventory.resolution.edges.get(&id).ok_or_else(|| {
            WorkspaceTestError::new(format!(
                "Cargo shard package {id:?} is absent from the resolved dependency graph",
            ))
        })?;
        pending.extend(dependencies.iter().cloned());
    }
    producers.sort();
    producers.dedup();
    Ok(producers)
}

pub(super) fn path_text(path: &Path) -> Result<String, WorkspaceTestError> {
    path.to_str()
        .map(|path| path.replace(std::path::MAIN_SEPARATOR, "/"))
        .ok_or_else(|| {
            WorkspaceTestError::new(format!("Cargo input path {} is not UTF-8", path.display()))
        })
}

fn canonical_digest(value: &str) -> bool {
    value.len() == DIGEST_HEX_LENGTH
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

/// The environment every shard's Cargo and test executables run under: the
/// ambient compiler environment with its output roots, wrappers, job share,
/// and incremental switch pinned, whatever the inherited values were. A shard
/// that appends rustflags also pins `CARGO_ENCODED_RUSTFLAGS`; any other shard
/// keeps the retained rustflags untouched.
fn shard_environment(
    environment: Environment,
    appended_rustflags: &[String],
) -> Result<Environment, WorkspaceTestError> {
    let mut entries = environment
        .entries()
        .iter()
        .cloned()
        .collect::<BTreeMap<OsString, OsString>>();
    entries.insert(OsString::from(RUSTC_WRAPPER), OsString::new());
    entries.insert(OsString::from("RUSTC_WORKSPACE_WRAPPER"), OsString::new());
    entries.insert(OsString::from(CARGO_INCREMENTAL), OsString::from("0"));
    let share = proof_host_share().to_string();
    entries.insert(OsString::from(CARGO_BUILD_JOBS), OsString::from(&share));
    entries.insert(OsString::from(RUST_TEST_THREADS), OsString::from(share));
    if !appended_rustflags.is_empty() {
        let rustflags = pinned_rustflags(&entries, appended_rustflags)?;
        entries.insert(OsString::from(CARGO_ENCODED_RUSTFLAGS), rustflags);
    }
    Environment::new(entries).map_err(|error| WorkspaceTestError::new(error.to_string()))
}

/// The rustflags Cargo would have read from `entries`, followed by
/// `appended`, encoded for `CARGO_ENCODED_RUSTFLAGS`. The inherited flags are
/// `CARGO_ENCODED_RUSTFLAGS` when present, else `RUSTFLAGS` split as Cargo
/// splits it, else none.
fn pinned_rustflags(
    entries: &BTreeMap<OsString, OsString>,
    appended: &[String],
) -> Result<OsString, WorkspaceTestError> {
    let mut flags = if let Some(encoded) = entries.get(OsStr::new(CARGO_ENCODED_RUSTFLAGS)) {
        encoded.clone()
    } else if let Some(flags) = entries.get(OsStr::new(RUSTFLAGS)) {
        let flags = flags
            .to_str()
            .ok_or_else(|| WorkspaceTestError::new(format!("{RUSTFLAGS} is not valid UTF-8")))?;
        OsString::from(
            flags
                .split(' ')
                .map(str::trim)
                .filter(|flag| !flag.is_empty())
                .collect::<Vec<_>>()
                .join(ENCODED_RUSTFLAGS_SEPARATOR),
        )
    } else {
        OsString::new()
    };
    for flag in appended {
        if !flags.is_empty() {
            flags.push(ENCODED_RUSTFLAGS_SEPARATOR);
        }
        flags.push(flag);
    }
    Ok(flags)
}

/// Shared compilation source and prebuild for every Cargo shard of one proof.
/// Hold the native cache lease until the last test has read its executable.
pub struct CargoGatePrebuild {
    workspace: std::sync::OnceLock<Result<crate::toolchain::RustWorkspace, String>>,
    messages: std::sync::OnceLock<Result<Vec<u8>, WorkspaceTestError>>,
    clock_origin: Instant,
}

impl Default for CargoGatePrebuild {
    fn default() -> Self {
        Self {
            workspace: std::sync::OnceLock::new(),
            messages: std::sync::OnceLock::new(),
            clock_origin: Instant::now(),
        }
    }
}

impl CargoGatePrebuild {
    fn acquire_messages(
        &self,
        clock: Option<CargoTestClock>,
        initialize: impl FnOnce() -> Result<Vec<u8>, WorkspaceTestError>,
    ) -> Result<&[u8], WorkspaceTestError> {
        let result = if let Some(result) = self.messages.get() {
            if let Some(clock) = clock {
                clock.prebuild(CargoPrebuildObservation::Available {
                    at_us: clock.offset(),
                    ready: result.is_ok(),
                });
            }
            result
        } else {
            let awaiting = clock.map(CargoTestClock::offset);
            let mut owned = false;
            let result = self.messages.get_or_init(|| {
                owned = true;
                let start = clock.map(CargoTestClock::offset);
                let result = initialize();
                if let Some((clock, start)) = clock.zip(start) {
                    clock.prebuild(CargoPrebuildObservation::Owner {
                        interval: clock.interval(start),
                        ready: result.is_ok(),
                    });
                }
                result
            });
            if !owned && let Some((clock, start)) = clock.zip(awaiting) {
                clock.prebuild(CargoPrebuildObservation::Awaiting {
                    interval: clock.interval(start),
                    ready: result.is_ok(),
                });
            }
            result
        };
        result
            .as_deref()
            .map_err(|error| WorkspaceTestError::new(error.detail.clone()))
    }
}

/// Execute one planned Cargo shard with fixed proof-runner bounds.
pub fn run_cargo_gate_shard_at(
    root: &Path,
    writable_root: &Path,
    environment: Environment,
    cargo: &OsStr,
    shard: &CargoGateShard,
    prebuild: &CargoGatePrebuild,
    output: CargoGateOutput<'_, impl Write>,
) -> Result<CargoGateShardResult, WorkspaceTestError> {
    let CargoGateOutput { capture, activity } = output;
    let activity = activity.as_ref();
    let workspace = prebuild
        .workspace
        .get_or_init(|| crate::toolchain::RustWorkspace::create(root, writable_root))
        .as_ref()
        .map_err(|error| WorkspaceTestError::new(error.clone()))?;
    let environment = shard_environment(
        super::reuse_environment(environment, workspace, None)?,
        &shard.appended_rustflags,
    )?;
    let clock = (shard.kind == CargoGateShardKind::Test)
        .then(|| CargoTestClock::observed(prebuild.clock_origin))
        .flatten();
    let runs = if shard.kind == CargoGateShardKind::Test {
        notify(activity, CargoGateActivity::AwaitingPrebuild);
        // Only the shard that runs Cargo owns its diagnostics. Other shards
        // consume the same artifacts under their own execution deadlines.
        let messages = prebuild.acquire_messages(clock, || {
            notify(activity, CargoGateActivity::Prebuild);
            let started = Instant::now();
            let messages = prebuild::capture_workspace_test_prebuild(
                &workspace.source,
                &environment,
                cargo,
                &shard.argv,
                shard.action_id(),
                capture,
                observe_cargo(activity),
            )?;
            execution_diagnostics::record_phase(ExecutionPhase::Prebuild, started.elapsed());
            execution_diagnostics::record_cargo_messages(&messages);
            Ok(messages)
        })?;
        let package = shard.manifest.as_deref().ok_or_else(|| {
            WorkspaceTestError::new(format!("{} names no package manifest", shard.action_id))
        })?;
        let manifest = workspace.source.join(package);
        let package_root = root.join(Path::new(package).parent().unwrap_or(Path::new("")));
        let executables = prebuild::package_test_executables(messages, &manifest, &shard.targets)?;
        if let Some(clock) = clock {
            clock.available_executables(executables.len());
        }
        executables
            .into_iter()
            .map(|executable| {
                (
                    executable.into_os_string(),
                    Vec::new(),
                    package_root.clone(),
                )
            })
            .collect()
    } else {
        notify(activity, CargoGateActivity::Typecheck);
        vec![(
            cargo.to_owned(),
            shard.argv.clone(),
            workspace.source.clone(),
        )]
    };
    let execution_started = Instant::now();
    let deadline = execution_started + SHARD_DEADLINE;
    for (program, arguments, cwd) in runs {
        let remaining = shard_remaining(deadline, Instant::now()).ok_or_else(|| {
            WorkspaceTestError::new(format!(
                "{} ended as timeout before {} started",
                shard.action_id,
                Path::new(&program).display(),
            ))
        })?;
        let spec = process_spec(
            &program,
            arguments,
            &cwd,
            environment.clone(),
            remaining,
            Cancellation::Never,
            shard.action_id(),
        )?;
        let observation = if shard.kind == CargoGateShardKind::Test {
            notify(activity, CargoGateActivity::TestExecutable(&program));
            None
        } else {
            observe_cargo(activity)
        };
        run_shard_process(shard, spec, capture, observation, clock)?;
    }
    execution_diagnostics::record_phase(ExecutionPhase::Execution, execution_started.elapsed());
    notify(activity, CargoGateActivity::ExecutionFinished);
    Ok(CargoGateShardResult {
        action_id: shard.action_id.clone(),
        completion: "passed".to_owned(),
    })
}

/// What is left of a shard's one execution deadline at `now`, or `None` once
/// it is spent. Every executable of a shard runs within the same
/// [`SHARD_DEADLINE`], so a shard's tests cannot outgrow it by splitting
/// across targets.
fn shard_remaining(deadline: Instant, now: Instant) -> Option<Duration> {
    Some(deadline.saturating_duration_since(now)).filter(|remaining| !remaining.is_zero())
}

fn run_shard_process(
    shard: &CargoGateShard,
    spec: Spec,
    output: &mut impl Write,
    observation: Option<Observation>,
    clock: Option<CargoTestClock>,
) -> Result<(), WorkspaceTestError> {
    let start = clock.map(CargoTestClock::offset);
    let running = crate::measure::spawn_observed(spec, observation).map_err(|error| {
        if let Some((clock, start)) = clock.zip(start) {
            clock.executable(start, None);
        }
        WorkspaceTestError::new(format!("{} launch failed: {error}", shard.action_id))
    })?;
    let outcome = running.wait();
    if let Some((clock, start)) = clock.zip(start) {
        clock.executable(
            start,
            Some(
                outcome
                    .as_ref()
                    .map(|outcome| outcome.completion())
                    .map_err(|_| ()),
            ),
        );
    }
    let outcome = outcome.map_err(|error| {
        WorkspaceTestError::new(format!("{} wait failed: {error}", shard.action_id))
    })?;
    for captured in [outcome.stdout(), outcome.stderr()].into_iter().flatten() {
        output.write_all(captured.bytes()).map_err(output_error)?;
        if captured.truncated() || !captured.complete() {
            return Err(WorkspaceTestError::new(format!(
                "{} output exceeded its capture bound",
                shard.action_id,
            )));
        }
    }
    // A test shard runs test executables; only Cargo itself speaks its JSON.
    if shard.kind != CargoGateShardKind::Test
        && let Some(stdout) = outcome.stdout()
    {
        execution_diagnostics::record_cargo_messages(stdout.bytes());
    }
    output.flush().map_err(output_error)?;
    if !outcome.outputs_drained() {
        return Err(WorkspaceTestError::new(format!(
            "{} output did not drain",
            shard.action_id,
        )));
    }
    match outcome.completion() {
        Completion::Exited(status) if status.success() => Ok(()),
        completion => Err(WorkspaceTestError::new(format!(
            "{} ended as {}",
            shard.action_id,
            completion_name(completion),
        ))),
    }
}

#[cfg(test)]
mod tests;
