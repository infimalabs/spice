//! Discovery over one materialized Git tree, before resolving any Trunk tool.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer};
use serde::Deserialize;

mod inputs;

// The pinned Trunk release uses the first present config in this order.
const CONFIG_NAMES: &[&str] = &[
    "Trunk.toml",
    ".trunk.toml",
    "Trunk.yaml",
    ".trunk.yaml",
    "Trunk.json",
    ".trunk.json",
];

pub(crate) fn candidate(path: &str) -> bool {
    let (_, name) = split_path(path);
    name.ends_with(".html") || name.ends_with(".htm") || CONFIG_NAMES.contains(&name)
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Config {
    build: Build,
    hooks: Vec<serde_json::Value>,
    node_packages: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(default)]
struct Build {
    target: String,
    example: Option<String>,
    #[serde(deserialize_with = "build_features")]
    features: Vec<String>,
    all_features: bool,
    no_default_features: bool,
    cargo_profile: Option<String>,
    pattern_params: BTreeMap<String, String>,
    root_certificate: Option<String>,
    accept_invalid_certs: bool,
}

impl Default for Build {
    fn default() -> Self {
        Self {
            target: "index.html".to_owned(),
            example: None,
            features: Vec::new(),
            all_features: false,
            no_default_features: false,
            cargo_profile: None,
            pattern_params: BTreeMap::new(),
            root_certificate: None,
            accept_invalid_certs: false,
        }
    }
}

fn build_features<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Features {
        Csv(String),
        List(Vec<String>),
    }
    Ok(match Features::deserialize(input)? {
        Features::List(values) => values,
        Features::Csv(values) => split_features(&values),
    })
}

fn split_features(values: &str) -> Vec<String> {
    values
        .split(',')
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect()
}

#[derive(Debug)]
pub(crate) struct App {
    pub entry: String,
    /// Config authority; `Cargo.toml` uses Trunk's native package metadata lookup.
    pub config: Option<String>,
    pub assets: BTreeSet<String>,
    pub rust: Vec<RustEntry>,
    pub refusal: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct RustEntry {
    pub manifest: String,
    pub bin: Option<String>,
    pub example: Option<String>,
    pub target_name: Option<String>,
    pub profile: Option<String>,
    pub features: Vec<String>,
    pub all_features: bool,
    pub no_default_features: bool,
}

impl App {
    pub(crate) fn reads(&self, path: &str) -> bool {
        path == self.entry
            || self.config.as_deref() == Some(path)
            || self.assets.contains(path)
            || self.assets.iter().any(|asset| {
                path.strip_prefix(asset)
                    .is_some_and(|tail| tail.starts_with('/'))
            })
    }
}

/// Scan only admitted paths. Explicit config makes an entry discoverable even
/// when it uses Trunk's implicit Rust pipeline rather than an explicit link.
pub(crate) fn discover(root: &Path, paths: &[String]) -> Result<Vec<App>, String> {
    if !paths.iter().any(|path| path == "Cargo.toml") {
        return Ok(Vec::new());
    }
    let mut configs = BTreeMap::new();
    let mut entries = BTreeMap::<String, (bool, Option<&str>)>::new();
    for path in paths {
        let (dir, name) = split_path(path);
        if let Some(order) = CONFIG_NAMES.iter().position(|candidate| *candidate == name) {
            let selected = configs.entry(dir).or_insert((order, path));
            if order < selected.0 {
                *selected = (order, path);
            }
        }
        if name == "Cargo.toml" {
            configs.entry(dir).or_insert((CONFIG_NAMES.len(), path));
        }
        if name.ends_with(".html") || name.ends_with(".htm") {
            entries.insert(path.clone(), (true, None));
        }
    }
    let mut loaded = BTreeMap::new();
    for (&dir, &(_, path)) in &configs {
        let config = if split_path(path).1 == "Cargo.toml" {
            let Some(config) = manifest_config(root, path)? else {
                continue;
            };
            config
        } else {
            load(root, path)?
        };
        let entry = relative(dir, &config.build.target).ok_or_else(|| {
            format!(
                "Trunk config {path:?} names an invalid entry {:?}",
                config.build.target
            )
        })?;
        let owner = entries
            .entry(entry.clone())
            .or_insert_with(|| (paths.contains(&entry), None));
        if let Some(previous) = owner.1.replace(path) {
            return Err(format!(
                "Trunk entry {entry:?} has two configs: {previous:?} and {path:?}"
            ));
        }
        loaded.insert(path.as_str(), config);
    }
    let mut apps = Vec::new();
    for (entry, (tracked, config_path)) in entries {
        let (parsed, refusal) = if let Some(path) = config_path.filter(|_| !tracked) {
            (
                Html::default(),
                Some(format!("config {path:?} names an untracked entry")),
            )
        } else {
            (html(&read(root, &entry)?), None)
        };
        if parsed.rust.is_empty() && config_path.is_none() {
            continue;
        }
        let (dir, _) = split_path(&entry);
        let config_path = config_path.or_else(|| configs.get(dir).map(|(_, path)| path.as_str()));
        let defaults = Config::default();
        let config = config_path
            .and_then(|path| loaded.get(path))
            .unwrap_or(&defaults);
        apps.push(app(
            entry,
            config_path.map(str::to_owned),
            parsed,
            config,
            refusal,
        ));
    }
    Ok(apps)
}

fn app(
    entry: String,
    config_path: Option<String>,
    parsed: Html,
    config: &Config,
    mut refusal: Option<String>,
) -> App {
    if !config.hooks.is_empty() || !config.node_packages.is_empty() {
        refusal.get_or_insert_with(|| {
            format!(
                "uses executable config {config_path:?}; packaged gates cannot run Trunk hooks or node package commands"
            )
        });
    }
    let (dir, _) = split_path(&entry);
    let empty = BTreeMap::new();
    let tags = if parsed.rust.is_empty() {
        std::slice::from_ref(&empty)
    } else {
        parsed.rust.as_slice()
    };
    let rust = tags
        .iter()
        .filter_map(|tag| rust_entry(dir, tag, &config.build, &mut refusal))
        .collect();
    let config_dir = config_path.as_deref().map_or("", |path| split_path(path).0);
    let assets = inputs::collect(parsed, dir, config_dir, &config.build, &mut refusal);
    App {
        entry,
        config: config_path,
        assets,
        rust,
        refusal,
    }
}

fn rust_entry(
    dir: &str,
    tag: &BTreeMap<String, String>,
    build: &Build,
    refusal: &mut Option<String>,
) -> Option<RustEntry> {
    if tag.contains_key("data-trunk-skip") {
        refusal.get_or_insert_with(|| "declares a skipped Rust build".to_owned());
    }
    let href = tag.get("href").map_or("Cargo.toml", String::as_str);
    let Some(mut manifest) = relative(dir, href) else {
        refusal.get_or_insert_with(|| format!("names an invalid manifest {href:?}"));
        return None;
    };
    if split_path(&manifest).1 != "Cargo.toml" {
        manifest = join(&manifest, "Cargo.toml");
    }
    let mut all_features = tag.contains_key("data-cargo-all-features");
    let mut no_default_features = tag.contains_key("data-cargo-no-default-features");
    let mut features = tag
        .get("data-cargo-features")
        .map(|value| split_features(value));
    if !all_features && !no_default_features && features.is_none() {
        all_features = build.all_features;
        no_default_features = build.no_default_features;
        features = Some(build.features.clone());
    }
    let features = features.unwrap_or_default();
    if all_features && (no_default_features || !features.is_empty()) {
        refusal.get_or_insert_with(|| "names conflicting Cargo feature options".to_owned());
    }
    Some(RustEntry {
        manifest,
        bin: tag.get("data-bin").cloned(),
        target_name: tag.get("data-target-name").cloned(),
        example: build.example.clone(),
        profile: tag
            .get("data-cargo-profile-dev")
            .or_else(|| tag.get("data-cargo-profile"))
            .cloned()
            .or_else(|| build.cargo_profile.clone()),
        features,
        no_default_features,
        all_features,
    })
}

fn load(root: &Path, path: &str) -> Result<Config, String> {
    let text = read(root, path)?;
    let invalid = |error: &dyn std::fmt::Display| format!("Trunk config {path:?}: {error}");
    match Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
    {
        Some("toml") => toml::from_str(&text).map_err(|error| invalid(&error)),
        Some("json") => serde_json::from_str(&text).map_err(|error| invalid(&error)),
        Some("yaml") => serde_yaml_ng::from_str(&text).map_err(|error| invalid(&error)),
        _ => unreachable!("tracked Trunk configuration extension"),
    }
}

fn manifest_config(root: &Path, path: &str) -> Result<Option<Config>, String> {
    #[derive(Deserialize)]
    struct Manifest {
        package: Option<Package>,
    }
    #[derive(Deserialize)]
    struct Package {
        metadata: Option<Metadata>,
    }
    #[derive(Deserialize)]
    struct Metadata {
        trunk: Option<Config>,
    }
    let manifest: Manifest = toml::from_str(&read(root, path)?)
        .map_err(|error| format!("Trunk manifest config {path:?}: {error}"))?;
    Ok(manifest
        .package
        .and_then(|package| package.metadata)
        .and_then(|metadata| metadata.trunk))
}

fn read(root: &Path, path: &str) -> Result<String, String> {
    fs::read_to_string(root.join(path))
        .map_err(|error| format!("read tracked Trunk input {path:?}: {error}"))
}

fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

fn join(dir: &str, path: &str) -> String {
    if dir.is_empty() {
        path.to_owned()
    } else {
        format!("{dir}/{path}")
    }
}

fn relative(dir: &str, href: &str) -> Option<String> {
    if href.starts_with('/') || href.contains(['\\', ':', '?', '#', '\0']) {
        return None;
    }
    let mut parts = dir
        .split('/')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>();
    for part in href.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

#[derive(Default)]
struct Html {
    rust: Vec<BTreeMap<String, String>>,
    assets: BTreeSet<String>,
    trunk_inputs: BTreeSet<String>,
    executable_asset: Option<String>,
    invalid_output: Option<String>,
}

struct Sink(RefCell<Html>);

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _: u64) -> TokenSinkResult<()> {
        let Token::TagToken(tag) = token else {
            return TokenSinkResult::Continue;
        };
        if tag.kind != TagKind::StartTag {
            return TokenSinkResult::Continue;
        }
        let attr = |name: &str| {
            tag.attrs
                .iter()
                .find(|attr| attr.name.local.as_ref() == name)
                .map(|attr| attr.value.as_ref())
        };
        let name = tag.name.as_ref();
        let mut html = self.0.borrow_mut();
        if attr("data-trunk").is_some() && matches!(name, "link" | "script") {
            let rel = attr("rel");
            let rust = name == "link" && rel == Some("rust");
            if rust {
                html.rust.push(
                    tag.attrs
                        .iter()
                        .map(|attr| (attr.name.local.to_string(), attr.value.to_string()))
                        .collect(),
                );
            }
            let input = if rust {
                attr("data-initializer")
            } else if name == "link" {
                attr("href")
            } else {
                attr("src")
            };
            html.trunk_inputs.extend(input.map(str::to_owned));
            if matches!(rel, Some("tailwind-css" | "tailwind-css-extra"))
                || (rust && attr("data-wasm-opt-params").is_some())
            {
                html.executable_asset = Some(rel.unwrap_or("script").to_owned());
            }
            if let Some(output) = attr("data-target-path")
                && (relative("", output).is_none() || output.split('/').any(|part| part == ".."))
            {
                html.invalid_output = Some(output.to_owned());
            }
        } else if let Some(path) = match name {
            "link" => attr("href"),
            "script" | "img" | "source" | "video" | "audio" | "iframe" => attr("src"),
            _ => None,
        } {
            html.assets.insert(path.to_owned());
        }
        match name {
            "script" => TokenSinkResult::RawData(RawKind::ScriptData),
            "style" | "xmp" | "iframe" | "noembed" | "noframes" => {
                TokenSinkResult::RawData(RawKind::Rawtext)
            }
            "title" | "textarea" => TokenSinkResult::RawData(RawKind::Rcdata),
            "plaintext" => TokenSinkResult::Plaintext,
            _ => TokenSinkResult::Continue,
        }
    }
}

fn html(source: &str) -> Html {
    let input = BufferQueue::default();
    input.push_back(StrTendril::from(source));
    let tokenizer = Tokenizer::new(Sink(RefCell::new(Html::default())), Default::default());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    tokenizer.sink.0.into_inner()
}

#[cfg(test)]
mod tests;
