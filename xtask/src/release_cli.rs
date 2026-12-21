use std::ffi::OsString;
use std::io;
use std::path::Path;

use spice::ambient::Ambient;

use super::{CommandResult, help, release_environment, usage_error};

pub(super) fn run_dispatch_hosted_release(
    arguments: Vec<OsString>,
    output: &mut impl io::Write,
) -> CommandResult {
    let arguments = arguments
        .iter()
        .map(|argument| argument.to_str())
        .collect::<Option<Vec<_>>>()
        .ok_or_else(usage_error)?;
    let Some(request) = DispatchArguments::parse(&arguments) else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    xtask::dispatch_hosted_release(
        Path::new(request.notes),
        request.source,
        request.baseline,
        request.release_symbols,
        output,
    )
    .map(|_| ())
    .map_err(Into::into)
}

/// One `dispatch-hosted-release` request: required `--source COMMIT` and
/// `--notes FILE`, plus optional `--baseline TAG` and `--symbols`, each at most
/// once.
#[derive(Debug, Default, Eq, PartialEq)]
struct DispatchArguments<'a> {
    notes: &'a str,
    source: &'a str,
    baseline: Option<&'a str>,
    release_symbols: bool,
}

impl<'a> DispatchArguments<'a> {
    fn parse(arguments: &[&'a str]) -> Option<Self> {
        let mut notes = None;
        let mut source = None;
        let mut request = Self::default();
        let mut remaining = arguments.iter();
        while let Some(argument) = remaining.next() {
            let fresh = match *argument {
                "--notes" => notes.replace(*remaining.next()?).is_none(),
                "--source" => source.replace(*remaining.next()?).is_none(),
                "--baseline" => request.baseline.replace(*remaining.next()?).is_none(),
                "--symbols" => !std::mem::replace(&mut request.release_symbols, true),
                _ => false,
            };
            if !fresh {
                return None;
            }
        }
        request.notes = notes?;
        request.source = source?;
        Some(request)
    }
}

pub(super) fn run_rebuild_release_symbols(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
    error_output: &mut impl io::Write,
) -> CommandResult {
    let (recipe, released_binary, artifact, windows_evidence) = match arguments.as_slice() {
        [recipe, released_binary, artifact] => (recipe, released_binary, artifact, None),
        [recipe, released_binary, artifact, flag, evidence] if flag == "--windows-evidence" => {
            (recipe, released_binary, artifact, Some(Path::new(evidence)))
        }
        _ => {
            eprintln!("{}", help());
            return Err(usage_error().into());
        }
    };
    let execution = ambient.environment()?;
    xtask::rebuild_release_symbols(
        Path::new(recipe),
        Path::new(released_binary),
        xtask::SymbolDestination {
            artifact: Path::new(artifact),
            windows_evidence,
        },
        release_environment(ambient),
        &execution,
        output,
        error_output,
    )
    .map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::DispatchArguments;

    #[test]
    fn dispatch_takes_each_option_once_in_any_order_and_requires_source_and_notes() {
        assert_eq!(
            DispatchArguments::parse(&[
                "--symbols",
                "--baseline",
                "v0.7.1",
                "--source",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "--notes",
                "n.md",
            ]),
            Some(DispatchArguments {
                notes: "n.md",
                source: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                baseline: Some("v0.7.1"),
                release_symbols: true,
            })
        );
        for refused in [
            &["--source", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"][..],
            &["--notes", "n.md"][..],
            &["--source", "--notes", "n.md"][..],
            &["--notes", "n.md", "--baseline"][..],
            &[
                "--notes",
                "n.md",
                "--source",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "--source",
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            ],
            &[
                "--notes",
                "n.md",
                "--source",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "--baseline",
                "v0.7.1",
                "--baseline",
                "v0.7.2",
            ],
            &[
                "--notes",
                "n.md",
                "--source",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "--symbols",
                "--symbols",
            ],
            &[
                "--notes",
                "n.md",
                "--source",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "--stage-only",
            ],
            &[
                "--notes",
                "n.md",
                "--source",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                "extra",
            ],
        ] {
            assert_eq!(DispatchArguments::parse(refused), None, "{refused:?}");
        }
    }
}
