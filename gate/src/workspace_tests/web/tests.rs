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
    fs::write(entry("Cargo.toml"), "[workspace]\nmembers=[]\n").unwrap();
    fs::write(entry("app/index.html"), "<link data-trunk rel=rust>").unwrap();
    let write_viz = |bin: &str| {
        fs::write(
            entry("viz/dashboard.html"),
            format!(
                "<link data-trunk rel=rust data-bin={bin}><link data-trunk rel=css href=theme.css>"
            ),
        )
        .unwrap();
    };
    let mut paths = [
        "Cargo.toml",
        "app/Cargo.toml",
        "app/index.html",
        "viz/Cargo.toml",
        "viz/dashboard.html",
    ]
    .map(str::to_owned)
    .to_vec();
    let select = |apps: &[App], source: &str| {
        select_web_checks(&root, &inventory, None, apps, &[source.to_owned()])
    };
    write_viz("charts");
    let apps = crate::trunk::discover(&root, &paths).unwrap();
    let changed = |source: &str| select(&apps, source).unwrap();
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
    write_viz("missing");
    let apps = crate::trunk::discover(&root, &paths).unwrap();
    let checks = select(&apps, "app/index.html").unwrap();
    let [check] = checks.as_slice() else {
        panic!("only the console is affected by its entry edit")
    };
    assert_eq!(check.entry, "app/index.html");
    for source in ["viz/dashboard.html", "units/src/lib.rs"] {
        let refused = select(&apps, source).unwrap_err().to_string();
        assert!(refused.contains("Trunk entry \"viz/dashboard.html\""));
        assert!(refused.contains("no unique WASM target"));
    }
    fs::write(
        entry("viz/Trunk.toml"),
        "[build]\ntarget='dashboard.html'\n[[hooks]]\ncommand='untrusted'\n",
    )
    .unwrap();
    paths.push("viz/Trunk.toml".into());
    let apps = crate::trunk::discover(&root, &paths).unwrap();
    let checks = select(&apps, "app/index.html").unwrap();
    let [check] = checks.as_slice() else {
        panic!("unaffected executable config must not block the console")
    };
    assert_eq!(check.entry, "app/index.html");
    assert!(
        select(&apps, "viz/theme.css")
            .unwrap_err()
            .to_string()
            .contains("Trunk entry \"viz/dashboard.html\": uses executable config")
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
