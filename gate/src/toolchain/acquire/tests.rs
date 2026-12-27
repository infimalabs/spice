use super::*;
use crate::toolchain::{
    ArmMeasurement, exit_status, measure_toolchain_arm, validate_external_tool_outcome,
};

mod environment;
mod scanners;

/// One scratch tree beside one rim, listing exactly the paths written into it.
struct Fixture {
    root: PathBuf,
    tree: PathBuf,
    paths: Vec<String>,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let root = crate::toolchain::exclusive_scratch_root(label);
        fs::create_dir_all(root.join("rim").join("bin")).expect("create fixture rim");
        let tree = root.join("tree");
        fs::create_dir(&tree).expect("create fixture tree");
        Self {
            root,
            tree,
            paths: Vec::new(),
        }
    }

    fn write(&mut self, path: &str, text: &str) {
        let file = self.tree.join(path);
        fs::create_dir_all(file.parent().expect("a fixture file has a parent"))
            .expect("create fixture directory");
        fs::write(&file, text).expect("write fixture file");
        if let Err(at) = self
            .paths
            .binary_search_by(|known| known.as_str().cmp(path))
        {
            self.paths.insert(at, path.to_owned());
        }
    }

    /// One launchable rim program with exact bytes, executable by the host's
    /// own rule: the mode's execute bits on Unix, the extension on Windows.
    fn program(&self, name: &str, bytes: &[u8]) -> PathBuf {
        #[cfg(unix)]
        let path = self.program_with_mode(name, bytes, 0o755);
        #[cfg(windows)]
        let path = {
            let path = self
                .root
                .join("rim")
                .join("bin")
                .join(name)
                .with_extension("exe");
            fs::write(&path, bytes).expect("write fixture program");
            path
        };
        path
    }

    /// One rim program with exact bytes and the requested Unix mode.
    #[cfg(unix)]
    fn program_with_mode(&self, name: &str, bytes: &[u8], mode: u32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt as _;

        let path = self.root.join("rim").join("bin").join(name);
        fs::write(&path, bytes).expect("write fixture program");
        fs::set_permissions(&path, fs::Permissions::from_mode(mode))
            .expect("set fixture program mode");
        path
    }

    fn source(&self, changes: &[&str]) -> ToolchainSource<'_> {
        ToolchainSource {
            tree: None,
            root: &self.tree,
            repository: &self.root,
            paths: &self.paths,
            rim: RimCapture::new(
                self.root.join("rim"),
                Some(OsString::from("bin")),
                changes.iter().map(|path| (*path).to_owned()),
            )
            .expect("the fixture rim is absolute"),
            reached_paths: None,
            baselines: None,
            compiler_environment: &[],
            rust_programs: Mutex::default(),
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).expect("remove toolchain fixture");
    }
}

/// Observe and admit one arm whose compiled analysis declares no program.
fn admitted(
    source: &ToolchainSource<'_>,
    id: GateId,
    environment_names: &[String],
) -> ArmMeasurement {
    let declaration = TOOLCHAIN_ARMS
        .into_iter()
        .find(|declaration| declaration.id == id)
        .expect("the arm is declared");
    assert!(
        declaration.tools.is_empty(),
        "{} declares programs, so its analysis is not reached in process",
        id.as_str()
    );
    let bounds = crate::input::current_bounds().expect("compiled bounds are valid");
    let observation = observe(
        scoped_declaration(declaration, source),
        source,
        &bounds,
        environment_names,
    );
    measure_toolchain_arm(observation).expect("the observation is admitted")
}

/// The one-based character column of `needle` within `line`.
fn column(line: &str, needle: &str) -> u32 {
    let start = line
        .find(needle)
        .expect("the fixture line names the needle");
    u32::try_from(line[..start].chars().count() + 1).expect("a fixture column fits")
}

fn requirement_for(program: &str) -> &'static ToolRequirement {
    TOOLCHAIN_ARMS
        .iter()
        .flat_map(|declaration| declaration.tools)
        .find(|requirement| requirement.program == program)
        .expect("a declaration requires the program")
}

/// One declared program resolved on the rim search path at a fixed version.
fn exact_requirement() -> &'static ToolRequirement {
    requirement_for("trunk")
}

fn bounds() -> Bounds {
    crate::input::current_bounds().expect("compiled bounds are valid")
}

fn whole(bytes: &[u8]) -> Option<Stream<'_>> {
    Some(Stream {
        bytes,
        truncated: false,
        complete: true,
    })
}

#[test]
fn executable_authority_moves_with_exact_bytes_without_launching() {
    let mut fixture = Fixture::new("gate-tool-byte-authority");
    fixture.write(
        "Cargo.toml",
        "[package]\nname = 'fixture'\nversion = '0.1.0'\n",
    );
    fixture.write("index.html", "<link data-trunk rel=rust href=Cargo.toml>");
    fixture.program("trunk", b"first executable authority");
    let source = fixture.source(&[]);
    let (before, _) = toolchain_executable_authority(&source, &bounds()).unwrap();
    fixture.program("trunk", b"second and longer executable authority");
    let (after, _) = toolchain_executable_authority(&source, &bounds()).unwrap();

    assert_ne!(before, after);
}

#[test]
fn python_proof_authority_moves_when_the_same_launcher_reports_a_new_version() {
    let mut fixture = Fixture::new("gate-pyright-version-authority");
    fixture.write("pyproject.toml", "[tool.pyright]\n");
    fixture.write("src/subject.py", "value: int = 1\n");
    fixture.program("pyright", b"unchanged Pyright launcher");
    let source = fixture.source(&["src/subject.py"]);
    let authority = |reported: &str| {
        toolchain_executable_authority_with(&source, &bounds(), &|_, _| Ok(reported.to_owned()))
            .expect("identify Python proof authority")
            .0
    };

    assert_ne!(
        authority("pyright 1.1.411\n"),
        authority("pyright 1.1.412\n")
    );
}

/// A Rust tree that declares no toolchain refuses its Rust arms with the exact
/// reason, rather than measuring whatever proxy or default the host supplies.
#[test]
fn a_rust_tree_without_a_declared_toolchain_refuses_instead_of_using_the_host_default() {
    let mut fixture = Fixture::new("gate-tool-undeclared-toolchain");
    fixture.program("rustfmt", b"host rustup proxy");
    fixture.write("src/lib.rs", "pub fn declared() {}\n");
    let source = fixture.source(&[]);
    let declaration = TOOLCHAIN_ARMS
        .into_iter()
        .find(|declaration| declaration.id == GateId::Formatters)
        .expect("the formatter arm is declared");

    let observation = observe(
        scoped_declaration(declaration, &source),
        &source,
        &bounds(),
        &[],
    );

    assert_eq!(observation.outcome, ArmOutcome::ToolUnavailable);
    assert!(
        observation.reason.contains("rust-toolchain.toml"),
        "{}",
        observation.reason
    );
    assert_eq!(
        observation.tools,
        [ToolEvidence::Missing {
            name: "rustfmt".to_owned(),
            requested_program: "rustfmt".to_owned(),
        }]
    );
    measure_toolchain_arm(observation).expect("the refusal is admitted evidence");
}

/// The bytes hashed are the bytes of the file that answered, and what it
/// printed is retained exactly rather than a cleaned-up rendering of it.
#[test]
fn an_identified_program_carries_its_resolved_bytes_and_exact_printed_version() {
    let fixture = Fixture::new("gate-tool-identity");
    let requirement = exact_requirement();
    let bytes = b"fixture trunk executable";
    let resolved = fixture.program(requirement.program, bytes);
    let printed = format!(
        "{} \n",
        requirement.exact_version().expect("trunk is pinned")
    );
    let asked = std::cell::RefCell::new(Vec::new());

    let evidence = probe_with(
        requirement,
        &fixture.source(&[]),
        read_program,
        &|program, _| {
            asked.borrow_mut().push(program.to_path_buf());
            Ok(printed.clone())
        },
    );

    assert_eq!(*asked.borrow(), std::slice::from_ref(&resolved));
    assert_eq!(
        evidence,
        ToolEvidence::Identified {
            name: requirement.name.to_owned(),
            requested_program: requirement.program.to_owned(),
            resolved_program: resolved.to_string_lossy().into_owned(),
            version: printed,
            digest: Digest::compute(Domain::GateTool, bytes).as_str().to_owned(),
        }
    );
}

#[test]
fn repository_owned_rust_tool_versions_are_not_compared_to_the_spice_toolchain() {
    let requirement = requirement_for("cargo");
    assert_eq!(
        requirement.selection,
        ToolSelection::RepositoryRustToolchain
    );
    let evidence = ToolEvidence::Identified {
        name: requirement.name.to_owned(),
        requested_program: requirement.program.to_owned(),
        resolved_program: "/repository/toolchain/bin/cargo".to_owned(),
        version: "cargo selected by the repository toolchain\n".to_owned(),
        digest: "repository-tool-digest".to_owned(),
    };

    assert!(
        refusal_for(
            GateId::RustTypecheck,
            std::slice::from_ref(requirement),
            std::slice::from_ref(&evidence),
        )
        .is_none()
    );
    validate_external_tool_outcome(
        GateId::RustTypecheck,
        std::slice::from_ref(requirement),
        &ArmOutcome::Passed,
        std::slice::from_ref(&evidence),
    )
    .expect("repository-selected Cargo is admitted");
}

/// An absent program and an unusable one are different facts about the
/// machine: only the absent one is missing, and the unusable one keeps the
/// exact file it resolved to.
#[test]
fn an_unresolved_program_is_missing_and_an_unusable_one_keeps_its_resolution() {
    let fixture = Fixture::new("gate-tool-unusable");
    let requirement = exact_requirement();
    let never: VersionProbe<'_> =
        &|program, _| panic!("{} was probed without being launchable", program.display());

    assert_eq!(
        probe_with(requirement, &fixture.source(&[]), read_program, never),
        ToolEvidence::Missing {
            name: requirement.name.to_owned(),
            requested_program: requirement.program.to_owned(),
        }
    );

    // A program the host would not launch is resolved but never probed. Only
    // Unix keeps that apart from launchability by name, through the mode.
    #[cfg(unix)]
    {
        let resolved = fixture.program_with_mode(requirement.program, b"not executable", 0o644);
        assert_eq!(
            probe_with(requirement, &fixture.source(&[]), read_program, never),
            ToolEvidence::Unprobed {
                name: requirement.name.to_owned(),
                requested_program: requirement.program.to_owned(),
                resolved_program: resolved.to_string_lossy().into_owned(),
                failure: ProbeFailure::NotStarted,
            }
        );
    }

    let resolved = fixture.program(requirement.program, b"refusing");
    assert_eq!(
        probe_with(requirement, &fixture.source(&[]), read_program, &|_, _| {
            Err(ProbeFailure::Refused { code: 41 })
        }),
        ToolEvidence::Unprobed {
            name: requirement.name.to_owned(),
            requested_program: requirement.program.to_owned(),
            resolved_program: resolved.to_string_lossy().into_owned(),
            failure: ProbeFailure::Refused { code: 41 },
        }
    );
}

#[test]
fn a_version_probe_identifies_only_a_clean_whole_decodable_version() {
    let exited = |code: i32| Completion::Exited(exit_status::exited(code));
    let printed = "cargo 1.0.0 (fixture)\n";

    assert_eq!(
        printed_version(&exited(0), whole(printed.as_bytes())),
        Ok(printed.to_owned())
    );
    assert_eq!(
        printed_version(&exited(41), whole(printed.as_bytes())),
        Err(ProbeFailure::Refused { code: 41 })
    );
    // Only Unix reports an exit without a code, which is termination by signal.
    #[cfg(unix)]
    assert_eq!(
        printed_version(
            &Completion::Exited(exit_status::terminated()),
            whole(printed.as_bytes())
        ),
        Err(ProbeFailure::Signaled)
    );
    assert_eq!(
        printed_version(&Completion::TimedOut(exit_status::terminated()), None),
        Err(ProbeFailure::TimedOut)
    );
    assert_eq!(
        printed_version(&Completion::Cancelled(exit_status::terminated()), None),
        Err(ProbeFailure::Signaled)
    );
    assert_eq!(
        printed_version(&exited(0), None),
        Err(ProbeFailure::Incomplete)
    );
    for (truncated, complete) in [(true, true), (false, false)] {
        assert_eq!(
            printed_version(
                &exited(0),
                Some(Stream {
                    bytes: printed.as_bytes(),
                    truncated,
                    complete,
                })
            ),
            Err(ProbeFailure::Incomplete)
        );
    }
    assert_eq!(
        printed_version(&exited(0), whole(b"cargo \xff\n")),
        Err(ProbeFailure::Undecodable)
    );
    for empty in [&b"\n"[..], b"\r\n", b""] {
        assert_eq!(
            printed_version(&exited(0), whole(empty)),
            Err(ProbeFailure::Incomplete)
        );
    }
}
