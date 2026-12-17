use super::*;

fn package_and_dependent_fixture(
    fixture: &crate::test_repository::Fixture,
    data: &[&str],
) -> (Inventory, PackageInventory) {
    let root = fs::canonicalize(fixture.path()).expect("canonical fixture root");
    let target = |package: &str, kind: &str, name: &str, source: &str| TargetIdentity {
        package: package.to_owned(),
        kind: kind.to_owned(),
        name: name.to_owned(),
        required_features: Vec::new(),
        source: root.join(source),
        declared_path_sources: Vec::new(),
        source_bytes: 1,
    };
    let targets = vec![
        target("wire", "lib", "wire", "wire/src/lib.rs"),
        target("wire", "test", "absence", "wire/tests/absence.rs"),
    ];
    let package = PackageInventory {
        id: "wire 0.0.0".to_owned(),
        name: "wire".to_owned(),
        root: root.join("wire"),
        dependencies: Vec::new(),
        namespace_context: FileMacroCrateContext::from_metadata("wire", "2024", &[])
            .expect("fixture namespace"),
        compile_time_authority: None,
        declared_targets: targets.clone(),
        removed_targets: Vec::new(),
        targets,
        data_roots: data.iter().map(|data| root.join(data)).collect(),
    };
    let dependent_targets = vec![target("consumer", "lib", "consumer", "consumer/src/lib.rs")];
    let dependent = PackageInventory {
        id: "consumer 0.0.0".to_owned(),
        name: "consumer".to_owned(),
        root: root.join("consumer"),
        dependencies: vec![package.root.clone()],
        namespace_context: FileMacroCrateContext::from_metadata("consumer", "2024", &[])
            .expect("dependent namespace"),
        declared_targets: dependent_targets.clone(),
        targets: dependent_targets,
        ..package.clone()
    };
    let inventory = Inventory {
        packages: vec![package.clone(), dependent],
        durable_sources: Vec::new(),
        moved_package_roots: BTreeMap::new(),
        resolution: CargoResolution::default(),
        binary_outputs: Vec::new(),
        target_directory: root.join("target"),
        build_directory: root.join("target/cargo-build"),
    };
    (inventory, package)
}

/// A package whose test targets, feature-gated test, and check-only bin
/// each compile as their own unit, beside a dependent package.
fn narrowing_fixture(fixture: &crate::test_repository::Fixture) -> Inventory {
    let root = fs::canonicalize(fixture.path()).expect("canonical fixture root");
    let target = |package: &str, kind: &str, name: &str, source: &str, features: &[&str]| {
        fixture.write(source, b"fn fixture() {}\n");
        TargetIdentity {
            package: package.to_owned(),
            kind: kind.to_owned(),
            name: name.to_owned(),
            required_features: features.iter().map(|&feature| feature.to_owned()).collect(),
            source: root.join(source),
            declared_path_sources: Vec::new(),
            source_bytes: 1,
        }
    };
    let tested = vec![
        target("planted", "lib", "planted", "planted/src/lib.rs", &[]),
        target(
            "planted",
            "test",
            "selected",
            "planted/tests/selected.rs",
            &[],
        ),
        target(
            "planted",
            "test",
            "unrelated",
            "planted/tests/unrelated.rs",
            &["unrelated"],
        ),
        target(
            "planted",
            "test",
            "guarded",
            "planted/tests/guarded.rs",
            &["guarded"],
        ),
    ];
    let mut declared = tested.clone();
    declared.push(target(
        "planted",
        "bin",
        "tool",
        "planted/src/bin/tool.rs",
        &[],
    ));
    let planted = PackageInventory {
        id: "planted 0.0.0".to_owned(),
        name: "planted".to_owned(),
        root: root.join("planted"),
        dependencies: Vec::new(),
        namespace_context: FileMacroCrateContext::from_metadata("planted", "2024", &[])
            .expect("fixture namespace"),
        compile_time_authority: None,
        declared_targets: declared,
        removed_targets: Vec::new(),
        targets: tested,
        data_roots: Vec::new(),
    };
    let consumer_targets = vec![target(
        "consumer",
        "lib",
        "consumer",
        "consumer/src/lib.rs",
        &[],
    )];
    let consumer = PackageInventory {
        id: "consumer 0.0.0".to_owned(),
        name: "consumer".to_owned(),
        root: root.join("consumer"),
        dependencies: vec![planted.root.clone()],
        namespace_context: FileMacroCrateContext::from_metadata("consumer", "2024", &[])
            .expect("dependent namespace"),
        declared_targets: consumer_targets.clone(),
        targets: consumer_targets,
        ..planted.clone()
    };
    Inventory {
        packages: vec![planted, consumer],
        durable_sources: Vec::new(),
        moved_package_roots: BTreeMap::new(),
        resolution: CargoResolution::default(),
        binary_outputs: Vec::new(),
        target_directory: root.join("target"),
        build_directory: root.join("target/cargo-build"),
    }
}

/// The Cargo units one changed source compiles, as argument lines.
fn units(
    inventory: &Inventory,
    fixture: &crate::test_repository::Fixture,
    changed: &str,
) -> Vec<String> {
    let checks = cargo_check_selections(inventory, fixture.path(), &[changed.to_owned()])
        .expect("a present owned source selects its checks");
    let reach = WorkspacePackageReach {
        roots: checks.iter().map(|check| check.root.clone()).collect(),
        checks,
    };
    reach
        .cargo_check_units()
        .iter()
        .map(|unit| unit.arguments().join(" "))
        .collect()
}

/// A change lints only the target it reaches: no sibling target, no
/// dependent package, the exact package-qualified features a gated target
/// requires so Cargo does not skip it, and the test profile only for a
/// target whose tests run.
#[test]
fn a_changed_target_source_compiles_only_its_own_target() {
    let fixture = crate::test_repository::Fixture::repository("reach-narrowing");
    let inventory = narrowing_fixture(&fixture);
    let tail = "--message-format=json-render-diagnostics -- -D warnings";

    assert_eq!(
        units(&inventory, &fixture, "planted/tests/selected.rs"),
        [format!(
            "clippy --locked --package planted --test selected --profile test {tail}"
        )],
    );
    assert_eq!(
        units(&inventory, &fixture, "planted/tests/guarded.rs"),
        [format!(
            "clippy --locked --package planted --test guarded --features planted/guarded \
                 --profile test {tail}"
        )],
    );
    assert_eq!(
        units(&inventory, &fixture, "planted/src/bin/tool.rs"),
        [format!(
            "clippy --locked --package planted --bin tool {tail}"
        )],
    );
    assert_eq!(
        units(&inventory, &fixture, "Cargo.toml"),
        [
            format!("clippy --locked --package planted --bin tool {tail}"),
            format!(
                "clippy --locked --package planted --lib --test selected --profile test {tail}"
            ),
            format!(
                "clippy --locked --package planted --test guarded --features planted/guarded \
                 --profile test {tail}"
            ),
            format!(
                "clippy --locked --package planted --test unrelated --features planted/unrelated \
                 --profile test {tail}"
            ),
            format!("clippy --locked --package consumer --lib --profile test {tail}"),
        ],
    );
}

/// Fixture data a test reads at run time is owned by no Cargo target, so
/// deleting it must select the coverage that can actually observe the
/// deletion rather than demand an owner that never existed.
#[test]
fn removing_rust_data_no_target_compiled_selects_its_package() {
    let fixture = crate::test_repository::Fixture::repository("removed-rust-data");
    let (inventory, package) = package_and_dependent_fixture(&fixture, &[]);
    let data = ["wire/tests/fixture/absence/bare.rs".to_owned()];

    let selected = cargo_check_selections(&inventory, fixture.path(), &data)
        .expect("removed uncompiled data selects its package");

    let [selection] = selected.as_slice() else {
        panic!("one package answers for its own data, found {selected:?}");
    };
    assert_eq!(selection.name, package.name);
    assert_eq!(selection.targets.len(), package.targets.len());
}

/// The same path still present is a source whose owner this scanner failed
/// to find, and that stays fail-closed.
#[test]
fn an_unowned_rust_file_still_on_disk_is_refused() {
    let fixture = crate::test_repository::Fixture::repository("unowned-rust-source");
    let (inventory, _) = package_and_dependent_fixture(&fixture, &[]);
    fixture.write("wire/tests/fixture/absence/bare.rs", b"pub struct Draft;\n");
    let present = ["wire/tests/fixture/absence/bare.rs".to_owned()];

    cargo_check_selections(&inventory, fixture.path(), &present)
        .expect_err("a present unowned Rust source is refused");

    // Unix reports a path through a regular file as "not a directory";
    // Windows reports it as absent, so only Unix has this other error.
    #[cfg(unix)]
    {
        let inaccessible = ["wire/tests/fixture/absence/bare.rs/child.rs".to_owned()];
        cargo_check_selections(&inventory, fixture.path(), &inaccessible)
            .expect_err("a filesystem error other than absence must remain a refusal");
    }
}

/// A deleted package's paths are gone and outside every current package,
/// so they select nothing; a stray still on disk there keeps refusing.
#[test]
fn a_deleted_package_selects_nothing_but_a_present_stray_is_refused() {
    let fixture = crate::test_repository::Fixture::repository("deleted-package");
    let (inventory, _) = package_and_dependent_fixture(&fixture, &[]);
    let deleted = ["retired/Cargo.toml", "retired/src/lib.rs"].map(str::to_owned);

    let selected = cargo_check_selections(&inventory, fixture.path(), &deleted)
        .expect("a deleted package's paths are admitted");
    assert!(selected.is_empty(), "{selected:?}");

    fixture.write("retired/src/lib.rs", b"pub struct Stray;\n");
    cargo_check_selections(&inventory, fixture.path(), &deleted)
        .expect_err("a present source outside every package is refused");
}

/// Data that arrives, moves, or changes is present on disk, so absence
/// cannot classify it and the package's own declaration must.
#[test]
fn declared_data_on_disk_selects_the_package_that_reads_it() {
    let fixture = crate::test_repository::Fixture::repository("declared-rust-data");
    let (inventory, package) = package_and_dependent_fixture(&fixture, &["wire/tests/fixture"]);
    fixture.write("wire/tests/fixture/absence/bare.rs", b"pub struct Draft;\n");
    let added = ["wire/tests/fixture/absence/bare.rs".to_owned()];

    let selected = cargo_check_selections(&inventory, fixture.path(), &added)
        .expect("declared data selects its package");

    let [selection] = selected.as_slice() else {
        panic!("one package answers for its own data, found {selected:?}");
    };
    assert_eq!(selection.name, package.name);
    assert_eq!(selection.targets.len(), package.targets.len());
}

/// The declaration states what is not compiled, so it cannot be used to
/// hide source that is.
#[test]
fn a_data_declaration_covering_compiled_source_is_refused() {
    let fixture = crate::test_repository::Fixture::repository("data-over-source");
    fixture.write("wire/Cargo.toml", b"[package]\nname = \"wire\"\n");
    fixture.write("wire/src/lib.rs", b"pub mod absence;\n");
    fixture.write("wire/src/absence.rs", b"pub struct Draft;\n");
    let manifest = fixture.join("wire/Cargo.toml");

    package_inventory(
        serde_json::from_value(serde_json::json!({
            "id": "wire 0.0.0",
            "name": "wire",
            "edition": "2024",
            "manifest_path": manifest,
            "targets": [{
                "name": "wire",
                "kind": ["lib"],
                "test": true,
                "src_path": fixture.join("wire/src/lib.rs"),
            }],
            "metadata": {"spice": {"data": ["src"]}},
        }))
        .expect("fixture package metadata"),
        fixture.path(),
    )
    .expect_err("a data declaration over compiled source is refused");
}

/// Workspace metadata can add a local suite for a public module, but a bad
/// declaration refuses even when today's change reaches a different target.
#[test]
fn workspace_test_reach_adds_local_proofs_and_refuses_a_missing_target() {
    let fixture = crate::test_repository::Fixture::repository("local-test-reach");
    fixture.write("src/lib.rs", b"pub mod contract;\n");
    fixture.write("src/contract.rs", b"pub struct Contract;\n");
    fixture.write("examples/demo.rs", b"fn main() {}\n");
    fixture.write("tests/suite.rs", b"#[test] fn contract() {}\n");
    let root = fs::canonicalize(fixture.path()).expect("canonical fixture root");
    let inventory = |target| {
        let mut metadata = serde_json::json!({
            "packages": [{
                "id": "example 0.0.0",
                "name": "example",
                "edition": "2024",
                "manifest_path": root.join("Cargo.toml"),
                "targets": [
                    {"name": "example", "kind": ["lib"], "test": true,
                     "src_path": root.join("src/lib.rs")},
                    {"name": "demo", "kind": ["example"], "test": true,
                     "src_path": root.join("examples/demo.rs")},
                    {"name": "suite", "kind": ["test"], "test": true,
                     "src_path": root.join("tests/suite.rs")},
                ],
            }],
            "workspace_members": ["example 0.0.0"],
        });
        if let Some(target) = target {
            metadata["metadata"] = serde_json::json!({"spice": {"test-reach": [{
                "source": "src/contract.rs",
                "package": "example",
                "library": "example",
                "supplemental": [{"kind": "test", "name": target}],
            }]}});
        }
        let metadata = serde_json::from_value(metadata).expect("Cargo metadata");
        inventory_from_metadata(metadata, &root, false).expect("workspace inventory")
    };
    let source = wire::Digest::compute(wire::Domain::GateTree, b"local-test-reach");
    let report = selection_plan(
        &inventory(Some("suite")),
        &root,
        source.clone(),
        &["src/contract.rs".to_owned()],
    )
    .expect("valid declaration")
    .into_report();
    assert_eq!(
        report.tests(),
        ["example::lib:example", "example::test:suite"]
    );

    let error = selection_plan(
        &inventory(Some("missing")),
        &root,
        source.clone(),
        &["tests/suite.rs".to_owned()],
    )
    .expect_err("invalid declaration refuses before any selection");
    assert!(error.to_string().contains("example::test:missing"));

    let report = selection_plan(
        &inventory(None),
        &root,
        source,
        &["examples/demo.rs".to_owned()],
    )
    .expect("an undeclared registry does not affect normal Cargo reach")
    .into_report();
    assert_eq!(report.tests(), ["example::example:demo"]);
}
