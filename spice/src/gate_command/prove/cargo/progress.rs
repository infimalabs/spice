use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc::SyncSender};
use std::time::Duration;

use gate::{CargoGateActivity, CargoGateObserver};

use super::output::{Phase, Progress, clip};

const LABEL_CHARS: usize = 160;

pub(in crate::gate_command::prove) fn watch<T>(
    progress: &Progress,
    step: &str,
    work: impl FnOnce(Option<CargoGateObserver>) -> T,
) -> (T, Duration) {
    let phase = Phase::new("preparing Cargo shard");
    progress.watching_lines(
        || format!("{step}: {}", phase.get()),
        |lines| {
            let activity = Arc::new(LiveCargo {
                step: step.to_owned(),
                phase: phase.clone(),
                lines,
                first_compile: AtomicBool::new(true),
            });
            // A bounded child drain can abandon its observer; it cannot keep
            // the progress reporter alive after this execution returns.
            let weak = Arc::downgrade(&activity);
            let result = work(Some(Arc::new(move |event| {
                if let Some(activity) = weak.upgrade() {
                    activity.record(event);
                }
            })));
            drop(activity);
            result
        },
    )
}

struct LiveCargo {
    step: String,
    phase: Phase,
    lines: SyncSender<String>,
    first_compile: AtomicBool,
}

impl LiveCargo {
    fn record(&self, event: CargoGateActivity<'_>) {
        let (label, immediate) = match event {
            CargoGateActivity::AwaitingPrebuild => {
                ("waiting for shared Cargo prebuild".into(), false)
            }
            CargoGateActivity::Prebuild => ("running Cargo test prebuild".into(), true),
            CargoGateActivity::Typecheck => ("running Cargo typecheck".into(), true),
            CargoGateActivity::TestExecutable(executable) => {
                let binary = Path::new(executable).file_name().unwrap_or(executable);
                (
                    clip(&format!("running test executable {binary:?}"), LABEL_CHARS),
                    true,
                )
            }
            CargoGateActivity::ExecutionFinished => ("validating shard evidence".into(), false),
            CargoGateActivity::Compile(line) => (
                status_label(line),
                self.first_compile.swap(false, Ordering::Relaxed),
            ),
            CargoGateActivity::LockWait(line) => (status_label(line), true),
        };
        let notice = immediate.then(|| format!("{}: {label}", self.step));
        self.phase.set(label);
        if let Some(notice) = notice {
            // A slow or closed terminal must not backpressure the Cargo reader.
            let _ = self.lines.try_send(notice);
        }
    }
}

fn status_label(line: &str) -> String {
    let mut label = clip(line, LABEL_CHARS);
    if label.chars().any(char::is_control) {
        label = label
            .chars()
            .map(|ch| {
                if ch.is_control() {
                    char::REPLACEMENT_CHARACTER
                } else {
                    ch
                }
            })
            .collect();
    }
    label
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::sync::mpsc;

    #[test]
    fn live_cargo_keeps_lock_waits_and_test_executable_visible() {
        let (lines, received) = mpsc::sync_channel(4);
        let live = LiveCargo {
            step: "cargo:test:pkg".into(),
            phase: Phase::new("preparing"),
            lines,
            first_compile: AtomicBool::new(true),
        };
        live.record(CargoGateActivity::LockWait(
            "Blocking waiting for file lock on artifact directory",
        ));
        assert_eq!(
            received.try_recv().unwrap(),
            "cargo:test:pkg: Blocking waiting for file lock on artifact directory"
        );
        live.record(CargoGateActivity::Compile("Compiling first v0.0.0"));
        live.record(CargoGateActivity::Compile("Compiling second v0.0.0"));
        assert_eq!(live.phase.get(), "Compiling second v0.0.0");
        assert_eq!(
            received.try_recv().unwrap(),
            "cargo:test:pkg: Compiling first v0.0.0"
        );
        live.record(CargoGateActivity::TestExecutable(OsStr::new(
            "target/pkg-tests",
        )));
        assert_eq!(
            received.try_recv().unwrap(),
            "cargo:test:pkg: running test executable \"pkg-tests\""
        );
    }
}
