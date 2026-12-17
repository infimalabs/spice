use super::{BTreeSet, Build, Html, relative};

pub(super) fn collect(
    html: Html,
    entry_dir: &str,
    config_dir: &str,
    build: &Build,
    refusal: &mut Option<String>,
) -> BTreeSet<String> {
    if let Some(asset) = html.executable_asset {
        refusal.get_or_insert_with(|| {
            format!(
                "uses unadmitted execution options for {asset:?}; use a separately trusted verifier"
            )
        });
    }
    if let Some(output) = html.invalid_output {
        refusal.get_or_insert_with(|| format!("has a non-contained data-target-path {output:?}"));
    }
    if build.accept_invalid_certs {
        refusal.get_or_insert_with(|| "disables TLS verification".to_owned());
    }
    let mut paths = html
        .assets
        .iter()
        .filter_map(|href| relative(entry_dir, href))
        .collect::<BTreeSet<_>>();
    let config_inputs = build
        .pattern_params
        .values()
        .filter_map(|value| value.strip_prefix('@'))
        .chain(build.root_certificate.as_deref());
    for (directory, input) in html
        .trunk_inputs
        .iter()
        .map(|p| (entry_dir, p.as_str()))
        .chain(config_inputs.map(|p| (config_dir, p)))
    {
        match relative(directory, input) {
            Some(path) => {
                paths.insert(path);
            }
            None => {
                refusal.get_or_insert_with(|| format!("names a non-contained input {input:?}"));
            }
        }
    }
    paths
}
