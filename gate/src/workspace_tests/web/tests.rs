use super::*;

#[test]
fn entry_assets_and_transitive_rust_select_only_the_affected_app() {
    let fixture = crate::test_repository::Fixture::repository("web-cargo-reach");
    let root = canonical_root(fixture.path());
    let entry = |name: &str| root.join(name);
    let metadata = serde_json::json!({
        "workspace_members": ["viewer", "console", "common", "units"],
        "target_directory": entry("target"),
        "packages": [
            metadata_package(&root, "viewer", "viz", "bin", "charts", &["common"]),
            metadata_package(&root, "console", "app", "cdylib", "console", &[]),
            metadata_package(&root, "common", "common", "lib", "common", &["units"]),
            metadata_package(&root, "units", "units", "lib", "units", &[]),
        ],
    });
    let inventory =
        inventory_from_metadata(serde_json::from_value(metadata).unwrap(), &root, false).unwrap();
    let mut apps = [
        App {
            entry: "viz/dashboard.html".into(),
            config: None,
            assets: BTreeSet::from(["viz/theme.css".into()]),
            rust: vec![RustEntry {
                manifest: "viz/Cargo.toml".into(),
                bin: Some("charts".into()),
                ..RustEntry::default()
            }],
        },
        App {
            entry: "app/index.html".into(),
            config: None,
            assets: BTreeSet::new(),
            rust: vec![RustEntry {
                manifest: "app/Cargo.toml".into(),
                ..RustEntry::default()
            }],
        },
    ];
    let changed = |source: &str| {
        select_web_checks(&root, &inventory, None, &apps, &[source.to_owned()]).unwrap()
    };
    for source in ["viz/theme.css", "units/src/lib.rs"] {
        let checks = changed(source);
        let [check] = checks.as_slice() else {
            panic!("expected only the dashboard for {source}")
        };
        assert_eq!(check.entry, "viz/dashboard.html");
        assert_eq!(
            check.cargo,
            [[
                "clippy",
                "--locked",
                "--package",
                "viewer",
                "--target=wasm32-unknown-unknown",
                "--bin",
                "charts",
                "--",
                "-D",
                "warnings"
            ]]
        );
    }
    let checks = changed("app/index.html");
    let [check] = checks.as_slice() else {
        panic!("expected only the console")
    };
    assert_eq!(check.entry, "app/index.html");
    assert!(check.cargo[0].iter().any(|arg| arg == "--lib"));
    assert!(changed("guide.html").is_empty());
    apps[0].rust[0].bin = Some("missing".into());
    let refused = select_web_checks(
        &root,
        &inventory,
        None,
        &apps,
        &["viz/dashboard.html".into()],
    )
    .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("Trunk entry \"viz/dashboard.html\"")
    );
}

fn metadata_package(
    root: &Path,
    name: &str,
    directory: &str,
    kind: &str,
    target: &str,
    dependencies: &[&str],
) -> serde_json::Value {
    let package = root.join(directory);
    fs::create_dir_all(package.join("src")).unwrap();
    let source = package.join(if kind == "bin" {
        "src/main.rs"
    } else {
        "src/lib.rs"
    });
    fs::write(
        &source,
        if kind == "bin" {
            "fn main() {}"
        } else {
            "pub fn entry() {}"
        },
    )
    .unwrap();
    let manifest = package.join("Cargo.toml");
    fs::write(&manifest, format!("[package]\nname={name:?}\n")).unwrap();
    serde_json::json!({
        "id": name,
        "name": name,
        "edition": "2024",
        "manifest_path": manifest,
        "dependencies": dependencies.iter().map(|dep| serde_json::json!({"name": dep, "path": root.join(dep)})).collect::<Vec<_>>(),
        "targets": [{"name": target, "kind": [kind], "src_path": source, "test": false}],
    })
}
