use super::*;

/// Live diagnostic activity, never part of proof evidence.
pub enum CargoGateActivity<'a> {
    /// This shard needs the workspace's shared build artifacts.
    AwaitingPrebuild,
    /// This shard owns the Cargo test prebuild.
    Prebuild,
    /// This shard is running a Cargo typecheck.
    Typecheck,
    /// The named prebuilt test executable is about to run.
    TestExecutable(&'a OsStr),
    /// The latest compile or check reported by Cargo.
    Compile(&'a str),
    /// Cargo reported a file-lock wait.
    LockWait(&'a str),
    /// The child processes finished; proof admission has not happened yet.
    ExecutionFinished,
}

/// A bounded activity sink. It must not wait on terminal or file I/O: Cargo's
/// stderr reader delivers records independently of the caller's progress UI.
pub type CargoGateObserver = Arc<dyn Fn(CargoGateActivity<'_>) + Send + Sync>;

/// The full bounded capture and optional live diagnostics of one shard.
pub struct CargoGateOutput<'a, W> {
    /// Captured output written in command order.
    pub capture: &'a mut W,
    /// Best-effort progress, separate from the complete capture.
    pub activity: Option<CargoGateObserver>,
}

pub(super) fn notify(observer: Option<&CargoGateObserver>, activity: CargoGateActivity<'_>) {
    if let Some(observer) = observer {
        observer(activity);
    }
}

struct CargoStderr(CargoGateObserver);

impl RecordObserver for CargoStderr {
    fn observe(&self, record: ObservedRecord<'_>) -> Result<(), ObserveError> {
        static SGR: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"\x1b\[[0-9;]*m").expect("valid Cargo color pattern")
        });
        let text = String::from_utf8_lossy(record.bytes());
        let text = SGR.replace_all(&text, "");
        let line = text.trim();
        if line.starts_with("Blocking waiting for file lock ") {
            (self.0)(CargoGateActivity::LockWait(line));
        } else if line.starts_with("Compiling ") || line.starts_with("Checking ") {
            (self.0)(CargoGateActivity::Compile(line));
        }
        Ok(())
    }
}

pub(super) fn observe_cargo(observer: Option<&CargoGateObserver>) -> Option<Observation> {
    // The full capture has its own, larger byte limit. Live records only need
    // enough space for a Cargo stage label, even for a long compiler diagnostic.
    const STATUS_FRAME_LIMIT: usize = 1024;
    const STATUS_QUEUE_CAPACITY: usize = 32;
    observer.map(|observer| {
        Observation::best_effort(
            OutputStream::Stderr,
            STATUS_FRAME_LIMIT,
            STATUS_QUEUE_CAPACITY,
            Arc::new(CargoStderr(Arc::clone(observer))),
        )
        .expect("Cargo stderr observation uses nonzero bounds")
    })
}
