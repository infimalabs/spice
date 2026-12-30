//! Derive display identity once per resident, without asking a remote.

use std::io::Read as _;
use std::path::Path;

use gix::bstr::ByteSlice as _;
use serve::ProjectName;

use super::Repository;

pub(super) fn name(repository: &Repository, config: &serve::Config) -> Option<ProjectName> {
    config.project_name().cloned().or_else(|| {
        let origin = gix::open(repository.worktree_root()).ok().and_then(|git| {
            origin_name(git.config_snapshot().string("remote.origin.url")?.as_ref())
        });
        discover(repository.worktree_root(), repository.common_dir(), origin)
    })
}

fn discover(root: &Path, common: &Path, origin: Option<ProjectName>) -> Option<ProjectName> {
    origin.or_else(|| package_name(root)).or_else(|| {
        let directory = if common.ends_with(".git") {
            common.parent().unwrap_or(root)
        } else {
            root
        };
        directory_name(directory)
    })
}

fn directory_name(root: &Path) -> Option<ProjectName> {
    ProjectName::new(root.file_name()?.to_str()?)
}

fn origin_name(configured: &gix::bstr::BStr) -> Option<ProjectName> {
    use gix::url::Scheme;

    // `helper::argument` is not a repository path. Reject the helper syntax
    // before the Git URL parser can take it for an SSH shorthand.
    let specified = configured.to_str().ok()?;
    if specified
        .split_once(':')
        .is_some_and(|(prefix, rest)| !prefix.contains(['/', '\\', '[']) && rest.starts_with(':'))
    {
        return None;
    }
    let url = gix::url::Url::from_bytes(configured).ok()?;
    let path = url.path.to_str().ok()?;
    let path = match url.scheme {
        Scheme::Http | Scheme::Https => path.split(['?', '#']).next()?,
        Scheme::Ssh | Scheme::Git | Scheme::File => path,
        _ => return None,
    };
    let name = path
        .trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    if matches!(name, "." | "..") {
        return None;
    }
    ProjectName::new(name)
}

fn manifest(root: &Path, basename: &str) -> Option<String> {
    let file = sill::authority::open_unfollowed(&root.join(basename)).ok()?;
    let metadata = file.metadata().ok()?;
    let limit = spice::config::DOCUMENT_BYTE_LIMIT;
    if !metadata.is_file() || sill::authority::is_link_like(&metadata) || metadata.len() > limit {
        return None;
    }
    let mut text = String::new();
    file.take(limit + 1).read_to_string(&mut text).ok()?;
    (text.len() as u64 <= limit).then_some(text)
}

fn package_name(root: &Path) -> Option<ProjectName> {
    #[derive(serde::Deserialize)]
    struct Package {
        name: String,
    }

    manifest(root, "package.json")
        .and_then(|text| serde_json::from_str::<Package>(&text).ok())
        .and_then(|package| ProjectName::new(&package.name))
        .or_else(|| {
            [("pyproject.toml", "project"), ("Cargo.toml", "package")]
                .into_iter()
                .find_map(|(basename, table)| {
                    let document = manifest(root, basename)?.parse::<toml::Table>().ok()?;
                    ProjectName::new(document.get(table)?.get("name")?.as_str()?)
                })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_labels_omit_transport_authority_and_url_parameters() {
        for origin in [
            "https://user:password@example.test/team/paint-box.git?token=/secret#part",
            "git@example.test:team/paint-box.git",
            "ssh://git@example.test:2222/team/paint-box.git/",
            "../team/paint-box.git",
        ] {
            assert_eq!(
                origin_name(origin.as_bytes().as_bstr()).unwrap().as_str(),
                "paint-box"
            );
        }
        for origin in [
            "https://user:password@example.test/?token=/secret",
            "ext::anything",
            "../..",
        ] {
            assert!(
                origin_name(origin.as_bytes().as_bstr()).is_none(),
                "{origin}"
            );
        }
    }

    #[test]
    fn repository_name_falls_back_from_origin_through_package_to_shared_directory() {
        let scratch = crate::resident::runtime::canvas_selection_tests::Scratch::new();
        let root = scratch.path();
        let common = root.join("shared/.git");
        std::fs::write(root.join("package.json"), "{broken").unwrap();
        std::fs::write(
            root.join("pyproject.toml"),
            "[project]\nname = 'python-package'\n",
        )
        .unwrap();
        let title = |origin| discover(root, &common, origin).unwrap().as_str().to_owned();
        let origin = origin_name(b"git@example.test:team/origin.git".as_bstr());
        assert_eq!(title(origin), "origin");
        assert_eq!(title(None), "python-package");
        std::fs::write(
            root.join("package.json"),
            r#"{"name":"@scope/web-package","private":true}"#,
        )
        .unwrap();
        assert_eq!(title(None), "@scope/web-package");
        std::fs::remove_file(root.join("package.json")).unwrap();
        std::fs::remove_file(root.join("pyproject.toml")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = 'rust-package'\n",
        )
        .unwrap();
        assert_eq!(title(None), "rust-package");
        std::fs::remove_file(root.join("Cargo.toml")).unwrap();
        assert_eq!(title(None), "shared");
    }
}
