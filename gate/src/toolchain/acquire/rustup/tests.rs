use super::*;
use crate::toolchain::{exclusive_scratch_root, exit_status};

const REQUEST: &str = "rustup which --toolchain stable cargo";
const REFUSED: i32 = 1;

fn whole(bytes: &[u8]) -> Option<Stream<'_>> {
    Some(Stream {
        bytes,
        truncated: false,
        complete: true,
    })
}

fn exited(code: i32) -> Completion {
    Completion::Exited(exit_status::exited(code))
}

struct Tree(PathBuf);

impl Tree {
    fn declaring(label: &str, declaration: Option<&str>) -> Self {
        let root = exclusive_scratch_root(label);
        fs::create_dir_all(&root).expect("create toolchain fixture tree");
        if let Some(declaration) = declaration {
            fs::write(root.join(TOOLCHAIN_FILE), declaration).expect("write toolchain fixture");
        }
        Self(root)
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).expect("remove toolchain fixture tree");
    }
}

#[test]
fn the_selected_tree_declares_the_exact_channel_or_refuses() {
    let declared = Tree::declaring(
        "gate-rust-channel-declared",
        Some("[toolchain]\nchannel = \"stable\"\ncomponents = [\"rustfmt\"]\n"),
    );
    assert_eq!(declared_channel(&declared.0), Ok("stable".to_owned()));

    for (label, declaration) in [
        ("gate-rust-channel-absent", None),
        (
            "gate-rust-channel-unnamed",
            Some("[toolchain]\nprofile = \"minimal\"\n"),
        ),
        (
            "gate-rust-channel-empty",
            Some("[toolchain]\nchannel = \" \"\n"),
        ),
    ] {
        let tree = Tree::declaring(label, declaration);
        let refusal = declared_channel(&tree.0).expect_err("no usable channel is declared");
        assert!(refusal.contains(TOOLCHAIN_FILE), "{refusal}");
    }
}

#[test]
fn only_one_absolute_path_printed_by_a_successful_lookup_locates_a_program() {
    let path = if cfg!(windows) {
        "C:\\rustup\\toolchains\\stable\\bin\\cargo.exe"
    } else {
        "/rustup/toolchains/stable/bin/cargo"
    };
    for printed in [format!("{path}\n"), format!("{path}\r\n"), path.to_owned()] {
        assert_eq!(
            located(REQUEST, &exited(0), whole(printed.as_bytes()), None),
            Ok(PathBuf::from(path))
        );
    }

    for printed in [
        "relative/bin/cargo\n".to_owned(),
        format!("{path}\n{path}\n"),
        "\n".to_owned(),
    ] {
        assert!(located(REQUEST, &exited(0), whole(printed.as_bytes()), None).is_err());
    }
    let truncated = Some(Stream {
        bytes: path.as_bytes(),
        truncated: true,
        complete: true,
    });
    assert!(located(REQUEST, &exited(0), truncated, None).is_err());
}

#[test]
fn a_failed_lookup_refuses_with_what_rustup_said() {
    let diagnostic = "error: toolchain 'stable' is not installed";
    let refusal = located(
        REQUEST,
        &exited(REFUSED),
        whole(b""),
        whole(format!("{diagnostic}\n").as_bytes()),
    )
    .expect_err("a failed lookup locates nothing");
    assert!(refusal.contains(diagnostic), "{refusal}");
    assert!(refusal.contains(REQUEST), "{refusal}");
}
