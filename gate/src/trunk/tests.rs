use super::*;

#[test]
fn ordinary_html_does_not_discover_a_trunk_app() {
    let fixture = crate::test_repository::Fixture::repository("plain-html");
    let paths = ["Cargo.toml", "guide.html"].map(str::to_owned);
    fs::write(fixture.join(&paths[0]), "[workspace]\nmembers=[]\n").unwrap();
    fs::write(
        fixture.join(&paths[1]),
        r#"
        <!-- <link data-trunk rel=rust> -->
        <script>const example = '<link data-trunk rel=rust>';</script>
        <textarea><link data-trunk rel=rust></textarea>
        <link rel=stylesheet href="style.css">
    "#,
    )
    .unwrap();
    assert!(discover(fixture.path(), &paths).unwrap().is_empty());
}

#[test]
fn tracked_config_finds_the_entry_but_cannot_authorize_hooks() {
    let fixture = crate::test_repository::Fixture::repository("trunk-config-entry");
    fs::create_dir(fixture.join("viz")).unwrap();
    let paths = ["Cargo.toml", "viz/Trunk.yaml", "viz/dashboard.html"].map(str::to_owned);
    fs::write(fixture.join(&paths[0]), "[workspace]\nmembers=[]\n").unwrap();
    fs::write(
        fixture.join(&paths[1]),
        "build:\n  target: dashboard.html\n  pattern_params:\n    state: '@state.json'\n",
        // Pattern substitutions are inputs even when they have no HTML tag.
    )
    .unwrap();
    fs::write(fixture.join(&paths[2]), "<LINK data-bin='charts' REL=rust data-trunk href='../Cargo.toml' data-initializer='init.js'><link data-trunk rel=copy-dir href=assets>").unwrap();
    let apps = discover(fixture.path(), &paths).unwrap();
    let [app] = apps.as_slice() else {
        panic!("expected only the configured entry")
    };
    assert_eq!(app.entry, "viz/dashboard.html");
    assert_eq!(app.rust[0].manifest, "Cargo.toml");
    assert!(app.reads("viz/assets/icon.svg"));
    assert!(app.reads("viz/init.js"));
    assert!(app.reads("viz/state.json"));
    assert!(!app.reads("viz/other.css"));
    fs::write(
        fixture.join(&paths[1]),
        "build:\n  target: dashboard.html\nhooks:\n  - command: untrusted\n",
    )
    .unwrap();
    let apps = discover(fixture.path(), &paths).unwrap();
    assert_eq!(apps[0].entry, "viz/dashboard.html");
    assert!(
        apps[0]
            .refusal
            .as_deref()
            .unwrap()
            .contains("executable config")
    );
    fs::write(fixture.join(&paths[1]), "build:\n  target: missing.html\n").unwrap();
    let apps = discover(fixture.path(), &paths).unwrap();
    let missing = apps
        .iter()
        .find(|app| app.entry == "viz/missing.html")
        .unwrap();
    assert!(
        missing
            .refusal
            .as_deref()
            .unwrap()
            .contains("untracked entry")
    );
}
