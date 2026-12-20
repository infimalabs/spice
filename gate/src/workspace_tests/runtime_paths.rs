//! Runtime test fixtures are relative to the selected package, not the build checkout.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use proc_macro2::{Delimiter, TokenStream, TokenTree};

use super::{DeclaredPathSourceOrigin, PackageInventory, WorkspaceTestError, proof::path_text};

pub(super) fn validate(
    root: &Path,
    packages: &[PackageInventory],
) -> Result<(), WorkspaceTestError> {
    let sources = packages
        .iter()
        .flat_map(|package| {
            // Cargo links the package's library into its other test targets
            // even when the library's own unit harness is disabled.
            let linked = package.declared_targets.iter().filter(|target| {
                target
                    .kind
                    .split('+')
                    .any(|kind| matches!(kind, "lib" | "rlib" | "dylib"))
            });
            package
                .targets
                .iter()
                .map(|target| (target, true))
                .chain(linked.map(|target| (target, false)))
        })
        .flat_map(|(target, test_harness)| {
            std::iter::once(target.source.as_path()).chain(
                target
                    .declared_path_sources
                    .iter()
                    .filter_map(move |source| {
                        ((test_harness || !source.test_only)
                            && source
                                .origins
                                .iter()
                                .any(|origin| *origin != DeclaredPathSourceOrigin::FileMacro))
                        .then_some(source.path.as_path())
                    }),
            )
        })
        .collect::<BTreeSet<_>>();
    if sources.is_empty() {
        return Ok(());
    }
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    for source in sources {
        let relative = source.strip_prefix(&root).map_err(|_| {
            WorkspaceTestError::new(format!(
                "Rust test source {} is outside the selected tree",
                source.display(),
            ))
        })?;
        let document = fs::read_to_string(source).map_err(|error| {
            WorkspaceTestError::new(format!(
                "read selected Rust test source {}: {error}",
                relative.display(),
            ))
        })?;
        if !document.contains("env") {
            continue;
        }
        let tokens = document.parse::<TokenStream>().map_err(|error| {
            WorkspaceTestError::new(format!(
                "tokenize selected Rust test source {}: {error}",
                relative.display(),
            ))
        })?;
        if let Some(variable) = embedded_checkout(tokens) {
            let path = path_text(relative)?;
            return Err(WorkspaceTestError::new(format!(
                "Rust test source {path:?} embeds {variable} as a runtime value; \
                 read fixtures relative to the selected Cargo package, or include their contents at compile time",
            )));
        }
    }
    Ok(())
}

fn embedded_checkout(tokens: TokenStream) -> Option<&'static str> {
    let trees = tokens.into_iter().collect::<Vec<_>>();
    let mut index = 0;
    while index < trees.len() {
        if let [
            TokenTree::Ident(name),
            TokenTree::Punct(bang),
            TokenTree::Group(args),
            ..,
        ] = &trees[index..]
            && bang.as_char() == '!'
            && standard_macro_path(&trees[..index])
        {
            let name = super::source_reach::ident_name(name);
            match name.as_str() {
                "env" | "option_env" => {
                    if let Some(variable) = checkout_variable(args.stream()) {
                        return Some(variable);
                    }
                }
                // File-macro inputs are independently admitted by Rust source reach.
                "include" | "include_bytes" | "include_str" | "stringify" => {
                    index += 3;
                    continue;
                }
                _ => {}
            }
        }
        if let TokenTree::Group(group) = &trees[index]
            && !attribute_group(&trees[..index], group.delimiter())
            && let Some(variable) = embedded_checkout(group.stream())
        {
            return Some(variable);
        }
        index += 1;
    }
    None
}

fn standard_macro_path(prefix: &[TokenTree]) -> bool {
    let [rest @ .., TokenTree::Punct(first), TokenTree::Punct(second)] = prefix else {
        return true;
    };
    if first.as_char() != ':' || second.as_char() != ':' {
        return true;
    }
    matches!(rest.last(), Some(TokenTree::Ident(namespace)) if namespace == "std" || namespace == "core")
}

fn attribute_group(prefix: &[TokenTree], delimiter: Delimiter) -> bool {
    if delimiter != Delimiter::Bracket {
        return false;
    }
    matches!(prefix, [.., TokenTree::Punct(hash)] if hash.as_char() == '#')
        || matches!(prefix, [.., TokenTree::Punct(hash), TokenTree::Punct(bang)]
            if hash.as_char() == '#' && bang.as_char() == '!')
}

fn checkout_variable(tokens: TokenStream) -> Option<&'static str> {
    let TokenTree::Literal(name) = tokens.into_iter().next()? else {
        return None;
    };
    let name = syn::parse_str::<syn::LitStr>(&name.to_string()).ok()?;
    match name.value().as_str() {
        "CARGO_MANIFEST_DIR" => Some("CARGO_MANIFEST_DIR"),
        "CARGO_MANIFEST_PATH" => Some("CARGO_MANIFEST_PATH"),
        _ => None,
    }
}
