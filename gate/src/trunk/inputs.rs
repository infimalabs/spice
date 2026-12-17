use super::{BTreeSet, Build, Html, relative, split_path};

pub(super) fn collect(
    html: Html,
    config_dir: &str,
    build: &Build,
    entry: &str,
    enforce: bool,
) -> Result<BTreeSet<String>, String> {
    if enforce {
        if let Some(asset) = html.executable_asset {
            return Err(format!(
                "Trunk entry {entry:?} uses unadmitted execution options for {asset:?}; use a separately trusted verifier"
            ));
        }
        if let Some(output) = html.invalid_output {
            return Err(format!(
                "Trunk entry {entry:?} has a non-contained data-target-path {output:?}"
            ));
        }
        if build.accept_invalid_certs {
            return Err(format!("Trunk entry {entry:?} disables TLS verification"));
        }
    }
    let (dir, _) = split_path(entry);
    let mut paths = html
        .assets
        .iter()
        .filter_map(|href| relative(dir, href))
        .collect::<BTreeSet<_>>();
    let config_inputs = build
        .pattern_params
        .values()
        .filter_map(|value| value.strip_prefix('@'))
        .chain(build.root_certificate.as_deref());
    for (directory, input) in html
        .trunk_inputs
        .iter()
        .map(|p| (dir, p.as_str()))
        .chain(config_inputs.map(|p| (config_dir, p)))
    {
        match relative(directory, input) {
            Some(path) => {
                paths.insert(path);
            }
            None if enforce => {
                return Err(format!(
                    "Trunk entry {entry:?} names a non-contained input {input:?}"
                ));
            }
            None => {}
        }
    }
    Ok(paths)
}
