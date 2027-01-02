use super::*;

#[test]
fn failed_shared_prebuild_is_not_reported_as_an_executable_wait_or_start() {
    let prebuild = CargoGatePrebuild::default();
    let observe = |initialize: fn() -> Result<Vec<u8>, WorkspaceTestError>| {
        let (result, observed) = execution_diagnostics::observe_execution(|| {
            prebuild.acquire_messages(CargoTestClock::observed(prebuild.clock_origin), initialize)
        });
        assert_eq!(result.unwrap_err().detail, "prebuild refused");
        let timing = observed.cargo_test_v1.unwrap();
        assert_eq!(timing.available_executables, None);
        assert!(timing.executables.is_empty());
        timing.prebuild
    };
    let CargoPrebuildObservation::Owner {
        interval,
        ready: false,
    } = observe(|| Err(WorkspaceTestError::new("prebuild refused")))
    else {
        panic!("the initializer must retain the failed prebuild interval");
    };
    let CargoPrebuildObservation::Available {
        at_us,
        ready: false,
    } = observe(|| panic!("the retained failure does not initialize again"))
    else {
        panic!("a later shard found a failed result, not a wait");
    };
    assert!(interval.start_us <= interval.end_us && interval.end_us <= at_us);
}

#[test]
fn a_shard_pins_incremental_off_over_an_inherited_setting() {
    let inherited = Environment::new([(CARGO_INCREMENTAL, "1")]).expect("fixture environment");
    let environment = shard_environment(inherited, &[]).expect("shard environment");
    let entries = environment
        .entries()
        .iter()
        .cloned()
        .collect::<BTreeMap<OsString, OsString>>();
    assert_eq!(
        entries.get(OsStr::new(CARGO_INCREMENTAL)),
        Some(&OsString::from("0"))
    );
}

/// `(CARGO_ENCODED_RUSTFLAGS, RUSTFLAGS)` in the environment of a shard
/// appending `appended` under the `inherited` compiler environment.
fn shard_rustflags(
    inherited: &[(&str, &str)],
    appended: &[String],
) -> (Option<OsString>, Option<OsString>) {
    let inherited = Environment::new(inherited.iter().copied()).expect("fixture environment");
    let environment = shard_environment(inherited, appended).expect("shard environment");
    let entries = environment
        .entries()
        .iter()
        .cloned()
        .collect::<BTreeMap<OsString, OsString>>();
    (
        entries.get(OsStr::new(CARGO_ENCODED_RUSTFLAGS)).cloned(),
        entries.get(OsStr::new(RUSTFLAGS)).cloned(),
    )
}

#[test]
fn a_windows_shard_pins_the_warning_deny_over_inherited_rustflags() {
    let deny = WINDOWS_DENY_WARNINGS.map(str::to_owned);
    assert_eq!(
        shard_rustflags(&[], &deny),
        (Some(OsString::from("-D\u{1f}warnings")), None)
    );
    assert_eq!(
        shard_rustflags(
            &[
                (CARGO_ENCODED_RUSTFLAGS, "-C\u{1f}debuginfo=0"),
                (RUSTFLAGS, "-C opt-level=1"),
            ],
            &deny,
        ),
        (
            Some(OsString::from("-C\u{1f}debuginfo=0\u{1f}-D\u{1f}warnings")),
            Some(OsString::from("-C opt-level=1")),
        )
    );
    assert_eq!(
        shard_rustflags(&[(RUSTFLAGS, " -C  debuginfo=0 ")], &deny),
        (
            Some(OsString::from("-C\u{1f}debuginfo=0\u{1f}-D\u{1f}warnings")),
            Some(OsString::from(" -C  debuginfo=0 ")),
        )
    );
}

#[test]
fn a_host_shard_keeps_inherited_rustflags_as_retained() {
    let inherited = [
        (CARGO_ENCODED_RUSTFLAGS, "-C\u{1f}debuginfo=0"),
        (RUSTFLAGS, "-C opt-level=1"),
    ];
    assert_eq!(
        shard_rustflags(&inherited, &[]),
        (
            Some(OsString::from("-C\u{1f}debuginfo=0")),
            Some(OsString::from("-C opt-level=1")),
        )
    );
    assert_eq!(shard_rustflags(&[], &[]), (None, None));
}

fn generated_outputs(plan: &CargoGateShardPlan) -> BTreeSet<String> {
    plan.typechecks()
        .iter()
        .flat_map(|shard| &shard.compile_time_authorities)
        .flat_map(|authority| &authority.generated_outputs)
        .cloned()
        .collect()
}

/// The `cargo metadata` document Cargo reports for the planning fixture.
fn fixture_metadata(root: &Path) -> serde_json::Value {
    let path = |relative: &str| root.join(relative);
    let id = format!("path+file://{}#plan-source-analysis@0.1.0", root.display());
    serde_json::json!({
        "packages": [{
            "id": id,
            "name": "plan-source-analysis",
            "version": "0.1.0",
            "edition": "2024",
            "source": null,
            "dependencies": [],
            "targets": [
                {"kind": ["lib"], "name": "plan_source_analysis", "test": true,
                 "src_path": path("src/lib.rs")},
                {"kind": ["bin"], "name": "plan-source-analysis", "test": true,
                 "src_path": path("src/main.rs")},
                {"kind": ["custom-build"], "name": "build-script-build", "test": false,
                 "src_path": path("build.rs")},
            ],
            "features": {},
            "manifest_path": path("Cargo.toml"),
            "metadata": {"spice": {"cargo-proof": {"version": 1, "complete": true}}},
        }],
        "workspace_members": [id],
        "resolve": {"nodes": [{"id": id, "dependencies": []}]},
        "target_directory": path("target"),
        "build_directory": path("target"),
    })
}

/// The manifest and lock file that metadata describes.
fn write_manifest(fixture: &crate::test_repository::Fixture) {
    fixture.write(
        "Cargo.toml",
        concat!(
            "[package]\n",
            "name = \"plan-source-analysis\"\n",
            "version = \"0.1.0\"\n",
            "edition = \"2024\"\n",
            "build = \"build.rs\"\n\n",
            "[[bin]]\n",
            "name = \"plan-source-analysis\"\n",
            "path = \"src/main.rs\"\n\n",
            "[package.metadata.spice.cargo-proof]\n",
            "version = 1\n",
            "complete = true\n",
        ),
    );
    fixture.write(
        "Cargo.lock",
        concat!(
            "# This file is automatically @generated by Cargo.\n",
            "version = 4\n\n",
            "[[package]]\n",
            "name = \"plan-source-analysis\"\n",
            "version = \"0.1.0\"\n",
        ),
    );
}

const WINDOWS_FIXTURE_PACKAGES: [&str; 3] = ["app", "sill", "spice"];

fn windows_fixture_metadata(root: &Path) -> serde_json::Value {
    let path = |relative: &str| root.join(relative);
    let id = |package: &str| format!("path+file://{}/{package}#{package}@0.0.0", root.display());
    let packages = WINDOWS_FIXTURE_PACKAGES.map(|package| {
        let mut targets = vec![serde_json::json!(
            {"kind": ["lib"], "name": package, "test": true,
             "src_path": path(&format!("{package}/src/lib.rs"))}
        )];
        if package == "spice" {
            targets.push(serde_json::json!(
                {"kind": ["bin"], "name": "spice", "test": true,
                 "src_path": path("spice/src/main.rs")}
            ));
        }
        let dependencies = if package == "app" {
            vec![serde_json::json!({"name": "sill", "path": path("sill")})]
        } else {
            Vec::new()
        };
        serde_json::json!({
            "id": id(package),
            "name": package,
            "version": "0.0.0",
            "edition": "2024",
            "source": null,
            "dependencies": dependencies,
            "targets": targets,
            "features": {},
            "manifest_path": path(&format!("{package}/Cargo.toml")),
            "metadata": {"spice": {"cargo-proof": {"version": 1, "complete": true}}},
        })
    });
    let members = WINDOWS_FIXTURE_PACKAGES.map(id);
    let nodes = WINDOWS_FIXTURE_PACKAGES.map(|package| {
        let dependencies: Vec<_> = (package == "app").then(|| id("sill")).into_iter().collect();
        serde_json::json!({"id": id(package), "dependencies": dependencies})
    });
    serde_json::json!({
        "packages": packages,
        "workspace_members": members,
        "resolve": {"nodes": nodes},
        "target_directory": path("target"),
        "build_directory": path("target"),
    })
}

fn windows_fixture() -> (crate::test_repository::Fixture, Vec<String>) {
    let fixture = crate::test_repository::Fixture::repository("cargo-windows-typecheck");
    fixture.write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"app\", \"sill\", \"spice\"]\nresolver = \"3\"\n",
    );
    fixture.write("Cargo.lock", "version = 4\n");
    fixture.write(WINDOWS_TOOLCHAIN_PIN, "version = 1\n");
    let mut selected_paths = vec![
        "Cargo.lock".to_owned(),
        "Cargo.toml".to_owned(),
        WINDOWS_TOOLCHAIN_PIN.to_owned(),
        "spice/src/main.rs".to_owned(),
    ];
    for package in WINDOWS_FIXTURE_PACKAGES {
        fixture.write(
            &format!("{package}/Cargo.toml"),
            format!("[package]\nname = \"{package}\"\nversion = \"0.0.0\"\nedition = \"2024\"\n"),
        );
        fixture.write(&format!("{package}/src/lib.rs"), "pub fn library() {}\n");
        selected_paths.push(format!("{package}/Cargo.toml"));
        selected_paths.push(format!("{package}/src/lib.rs"));
    }
    fixture.write(
        "app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\
         [dependencies]\nsill = { path = \"../sill\" }\n",
    );
    fixture.write("spice/src/main.rs", "fn main() {}\n");
    selected_paths.sort();
    (fixture, selected_paths)
}

#[test]
fn the_windows_cross_check_is_one_workspace_shard_every_member_edit_reaches() {
    let (fixture, selected_paths) = windows_fixture();
    let root = fs::canonicalize(fixture.path()).expect("canonical fixture root");
    let metadata = serde_json::from_value(windows_fixture_metadata(&root))
        .expect("fixture metadata has Cargo's shape");
    let inventory =
        inventory_from_metadata(metadata, &root, true).expect("resolve fixture inventory");
    let plan = |changed: &[&str], paths: &[String]| {
        let changed = changed
            .iter()
            .map(|path| (*path).to_owned())
            .collect::<Vec<_>>();
        let provenance =
            typecheck_provenance(&inventory, &root, &changed).expect("attribute changes");
        windows_typecheck_shard(
            &inventory,
            &root,
            &provenance,
            paths,
            &mut CompileTimeSourceAnalysis::default(),
            None,
        )
        .expect("plan the Windows cross-target check")
    };
    let carries = |shard: &CargoGateShard, wanted: &str| {
        shard.input_paths().iter().any(|path| path == wanted)
    };

    let shard = plan(&["spice/src/lib.rs"], &selected_paths);
    assert_eq!(
        shard.argv(),
        [
            "check",
            "--locked",
            "--workspace",
            "--all-targets",
            "--target",
            "x86_64-pc-windows-msvc",
            "--message-format=json-render-diagnostics",
        ]
    );
    assert_eq!(
        shard_rustflags(&[(RUSTFLAGS, "-C debuginfo=0")], &shard.appended_rustflags).0,
        Some(OsString::from("-C\u{1f}debuginfo=0\u{1f}-D\u{1f}warnings"))
    );
    let without_pin = selected_paths
        .iter()
        .filter(|path| path.as_str() != WINDOWS_TOOLCHAIN_PIN)
        .cloned()
        .collect::<Vec<_>>();
    assert!(windows_typechecks_declared_at(&root));
    assert_eq!(
        plan(&["spice/src/lib.rs"], &without_pin),
        shard,
        "the toolchain pin is the shard's input whether or not the selection names it"
    );

    for member in ["app/src/lib.rs", "sill/src/lib.rs", "spice/src/main.rs"] {
        assert!(
            carries(&plan(&[member], &selected_paths), member),
            "an edit to {member} reaches the Windows check of every workspace target"
        );
    }
    for global in ["Cargo.lock", WINDOWS_TOOLCHAIN_PIN] {
        assert!(
            carries(&plan(&[global], &selected_paths), global),
            "{global} is the Windows shard's input"
        );
    }
}

#[test]
fn cargo_proof_prioritizes_direct_packages_without_promoting_dependents() {
    let (fixture, selected_paths) = windows_fixture();
    let root = fs::canonicalize(fixture.path()).expect("canonical fixture root");
    let changed_sources = ["sill/src/lib.rs".to_owned()];
    let plan = plan_cargo_gate_shards(
        CargoGateShardPlanning {
            root: &root,
            base: None,
            source: wire::Digest::compute(wire::Domain::GateTree, b"direct edit"),
            changed_sources: &changed_sources,
            selected_paths: &selected_paths,
            environment: Environment::new(std::iter::empty::<(OsString, OsString)>()).unwrap(),
            cargo: OsStr::new("cargo"),
            external_source: None,
            include_tests: true,
            include_windows_typechecks: true,
        },
        |selected| {
            let metadata = serde_json::from_value(windows_fixture_metadata(selected)).unwrap();
            inventory_from_metadata(metadata, selected, true)
        },
    )
    .expect("plan the dependency and its dependent");
    let priorities = |shards: &[CargoGateShard]| {
        shards
            .iter()
            .map(|shard| (shard.package().to_owned(), shard.directly_changed()))
            .collect::<BTreeSet<_>>()
    };
    let host = BTreeSet::from([("app".to_owned(), false), ("sill".to_owned(), true)]);
    assert_eq!(priorities(plan.tests()), host);
    let mut all = host;
    all.insert((WINDOWS_TYPECHECK_SCOPE.to_owned(), false));
    assert_eq!(priorities(plan.typechecks()), all);
}

#[test]
fn reached_targets_share_a_check_and_its_generated_source_authority() {
    let fixture = crate::test_repository::Fixture::repository("cargo-plan-source-analysis");
    write_manifest(&fixture);
    fixture.write(
        "build.rs",
        "fn main() { println!(\"cargo::rerun-if-changed=build.rs\"); }\n",
    );
    fixture.write(
        "src/lib.rs",
        "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));\n",
    );
    fixture.write("src/main.rs", "fn main() {}\n");
    let selected_paths = [
        "Cargo.lock",
        "Cargo.toml",
        "build.rs",
        "src/lib.rs",
        "src/main.rs",
    ]
    .map(str::to_owned);
    let changed_sources = ["src/lib.rs".to_owned(), "src/main.rs".to_owned()];
    let root = fs::canonicalize(fixture.path()).expect("canonical fixture root");
    let metadata = fixture_metadata(&root);
    let environment = Environment::new(std::iter::empty::<(OsString, OsString)>())
        .expect("empty environment is valid");
    let plan = || {
        plan_cargo_gate_shards(
            CargoGateShardPlanning {
                root: &root,
                base: None,
                source: wire::Digest::compute(wire::Domain::GateTree, b"source-a"),
                changed_sources: &changed_sources,
                selected_paths: &selected_paths,
                environment: environment.clone(),
                cargo: OsStr::new("cargo"),
                external_source: None,
                include_tests: false,
                include_windows_typechecks: false,
            },
            |selected| {
                let metadata = serde_json::from_value(metadata.clone())
                    .expect("fixture metadata has Cargo's shape");
                inventory_from_metadata(metadata, selected, true)
            },
        )
    };

    let first = plan().expect("plan fixture Cargo shards");
    let [shard] = first.typechecks() else {
        panic!("the compatible reached library and binary must share one check");
    };
    assert_eq!(
        shard.targets(),
        ["bin:plan-source-analysis", "lib:plan_source_analysis"]
    );
    assert!(first.tests().is_empty());
    assert_eq!(plan().expect("replan equivalent Cargo shards"), first);

    fixture.write(
        "src/lib.rs",
        "include!(concat!(env!(\"OUT_DIR\"), \"/changed.rs\"));\n",
    );
    let changed = plan().expect("replan changed Cargo source");
    assert_eq!(
        generated_outputs(&first),
        BTreeSet::from(["generated.rs".to_owned()])
    );
    assert_eq!(
        generated_outputs(&changed),
        BTreeSet::from(["changed.rs".to_owned()])
    );

    fixture.write("src/lib.rs", "pub fn malformed( {\n");
    let malformed = plan().expect_err("malformed changed source must be refused");
    let malformed = malformed.to_string();
    let source = Path::new("src").join("lib.rs");
    assert!(
        malformed.contains("parse") && malformed.contains(&*source.to_string_lossy()),
        "unexpected malformed-source refusal: {malformed}"
    );
}

#[test]
fn selected_test_sources_cannot_embed_the_cargo_checkout() {
    let fixture = crate::test_repository::Fixture::repository("cargo-local-test-fixtures");
    write_manifest(&fixture);
    let test_source = r#"
        #[cfg(test)]
        mod helper;
        #[test]
        fn reads_fixture() {
            let included = include_str!("fixture.txt");
            assert_eq!(std::fs::read_to_string("src/fixture.txt").unwrap(), included);
            helper::check();
        }
    "#;
    fixture.write("src/lib.rs", test_source);
    fixture.write("src/helper.rs", "pub fn check() {}\n");
    fixture.write("src/main.rs", "fn main() {}\n");
    fixture.write("build.rs", "fn main() {}\n");
    fixture.write("src/fixture.txt", r#"env!("CARGO_MANIFEST_DIR")"#);
    let root = fs::canonicalize(fixture.path()).expect("canonical fixture root");
    let select = || {
        let metadata = serde_json::from_value(fixture_metadata(&root)).expect("fixture metadata");
        let inventory = inventory_from_metadata(metadata, &root, true)?;
        inventory.selected(
            &root,
            &["plan-source-analysis::lib:plan_source_analysis".to_owned()],
        )
    };

    let selected = select().expect("relative and included fixtures are admitted");
    assert_eq!(selected.packages[0].targets[0].name, "plan_source_analysis");
    fixture.write(
        "src/helper.rs",
        r#"pub fn check() { drop(format!("{:?}", std::option_env!(r"CARGO_MANIFEST_PATH"))); }"#,
    );
    let helper_error = select()
        .expect_err("reject a checkout path in a reached helper")
        .to_string();
    assert!(helper_error.contains("src/helper.rs") && helper_error.contains("CARGO_MANIFEST_PATH"));
    fixture.write("src/helper.rs", "pub fn check() {}\n");
    fixture.write(
        "src/lib.rs",
        format!("{test_source}\nconst CHECKOUT: &str = env!(\"CARGO_MANIFEST_DIR\");"),
    );
    let test_error = select()
        .expect_err("reject a checkout path in the test target")
        .to_string();
    assert!(test_error.contains("src/lib.rs") && test_error.contains("CARGO_MANIFEST_DIR"));
}

#[test]
fn an_integration_test_checks_its_library_without_a_unit_harness() {
    let fixture = crate::test_repository::Fixture::repository("cargo-integration-library");
    write_manifest(&fixture);
    fixture.write("src/lib.rs", "mod helper;\npub use helper::check;\n");
    fixture.write("src/main.rs", "fn main() {}\n");
    fixture.write("build.rs", "fn main() {}\n");
    fixture.write(
        "tests/catalog.rs",
        "#[test]\nfn catalog() { plan_source_analysis::check(); }\n",
    );
    fixture.write("src/fixture.txt", r#"env!("CARGO_MANIFEST_DIR")"#);
    fixture.write(
        "src/helper.rs",
        r#"pub fn check() {
            assert_eq!(std::fs::read_to_string("src/fixture.txt").unwrap(), include_str!("fixture.txt"));
        }"#,
    );
    let root = fs::canonicalize(fixture.path()).expect("canonical fixture root");
    let mut metadata = fixture_metadata(&root);
    let targets = metadata["packages"][0]["targets"].as_array_mut().unwrap();
    targets[0]["test"] = false.into();
    targets.push(serde_json::json!({
        "kind": ["test"], "name": "catalog", "test": true,
        "src_path": root.join("tests/catalog.rs"),
    }));
    let select = || {
        let metadata = serde_json::from_value(metadata.clone()).expect("fixture metadata");
        let inventory = inventory_from_metadata(metadata, &root, true)?;
        inventory.selected(&root, &["plan-source-analysis::test:catalog".to_owned()])
    };
    let selected = select().expect("the linked library may read relative or included fixtures");
    assert_eq!(selected.packages[0].targets.len(), 1);
    assert_eq!(selected.packages[0].targets[0].display(), "test:catalog");

    fixture.write(
        "src/helper.rs",
        r#"pub fn check() { let _ = std::fs::read_dir(env!("CARGO_MANIFEST_DIR")); }"#,
    );
    let error = select()
        .expect_err("refuse the unchecked library helper")
        .to_string();
    assert!(error.contains("src/helper.rs") && error.contains("CARGO_MANIFEST_DIR"));
}

#[test]
fn a_shards_executables_spend_one_execution_deadline() {
    let started = Instant::now();
    let deadline = started + SHARD_DEADLINE;
    assert_eq!(shard_remaining(deadline, started), Some(SHARD_DEADLINE));
    let first_used = Duration::from_secs(150);
    assert_eq!(
        shard_remaining(deadline, started + first_used),
        Some(SHARD_DEADLINE - first_used),
        "the next executable gets only what the first left"
    );
    assert_eq!(shard_remaining(deadline, deadline), None);
    assert_eq!(
        shard_remaining(deadline, deadline + Duration::from_secs(1)),
        None,
        "a spent deadline starts no further executable"
    );
}
