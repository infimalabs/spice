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
        request.baseline,
        request.stage_only,
        request.release_symbols,
        output,
    )
    .map(|_| ())
    .map_err(Into::into)
}

/// One `dispatch-hosted-release` request: `--notes FILE` and optional
/// `--baseline TAG`, `--stage-only`, and `--symbols`, each at most once.
#[derive(Debug, Default, Eq, PartialEq)]
struct DispatchArguments<'a> {
    notes: &'a str,
    baseline: Option<&'a str>,
    stage_only: bool,
    release_symbols: bool,
}

impl<'a> DispatchArguments<'a> {
    fn parse(arguments: &[&'a str]) -> Option<Self> {
        let mut notes = None;
        let mut request = Self::default();
        let mut remaining = arguments.iter();
        while let Some(argument) = remaining.next() {
            let fresh = match *argument {
                "--notes" => notes.replace(*remaining.next()?).is_none(),
                "--baseline" => request.baseline.replace(*remaining.next()?).is_none(),
                "--stage-only" => !std::mem::replace(&mut request.stage_only, true),
                "--symbols" => !std::mem::replace(&mut request.release_symbols, true),
                _ => false,
            };
            if !fresh {
                return None;
            }
        }
        request.notes = notes?;
        Some(request)
    }
}

pub(super) fn run_rebuild_release_symbols(
    arguments: Vec<OsString>,
    ambient: &Ambient,
    output: &mut impl io::Write,
    error_output: &mut impl io::Write,
) -> CommandResult {
    let [recipe, released_binary, destination] = arguments.as_slice() else {
        eprintln!("{}", help());
        return Err(usage_error().into());
    };
    let execution = ambient.environment()?;
    xtask::rebuild_release_symbols(
        Path::new(recipe),
        Path::new(released_binary),
        Path::new(destination),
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
    fn dispatch_takes_each_option_once_in_any_order_and_requires_notes() {
        assert_eq!(
            DispatchArguments::parse(&["--symbols", "--baseline", "v0.7.1", "--notes", "n.md"]),
            Some(DispatchArguments {
                notes: "n.md",
                baseline: Some("v0.7.1"),
                stage_only: false,
                release_symbols: true,
            })
        );
        for refused in [
            &["--baseline", "v0.7.1"][..],
            &["--notes", "n.md", "--baseline"],
            &[
                "--notes",
                "n.md",
                "--baseline",
                "v0.7.1",
                "--baseline",
                "v0.7.2",
            ],
            &["--notes", "n.md", "--stage-only", "--stage-only"],
            &["--notes", "n.md", "extra"],
        ] {
            assert_eq!(DispatchArguments::parse(refused), None, "{refused:?}");
        }
    }
}
