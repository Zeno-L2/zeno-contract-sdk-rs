//! What the commands that compile say when the compiler on PATH has no
//! wasm target. A script stands in for the compiler.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// A private directory with a `rustc` that answers the question for the
/// target's library with `answer` and hands every other call to the
/// real one.
fn fake_rustc(tag: &str, answer: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cargo-zeno-target-{tag}-{}", std::process::id()));
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&dir)
        .unwrap();
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("rustc"))
        .find(|p| p.is_file())
        .unwrap();
    let script = dir.join("rustc");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\ncase \"$*\" in *' target-libdir --target wasm32v1-none') {answer};; esac\nexec '{}' \"$@\"\n",
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    dir
}

/// `cargo zeno <args>` in this workspace with `dir` first on PATH. The
/// script stands in for zeno-exec too, so nothing is downloaded, and a
/// run that passes the target check ends at the version it cannot give.
fn run(dir: &Path, args: &[&str]) -> Output {
    let mut path = vec![dir.to_path_buf()];
    path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    Command::new(env!("CARGO_BIN_EXE_cargo-zeno"))
        .args(args)
        .env("PATH", std::env::join_paths(path).unwrap())
        .env("ZENO_EXEC", dir.join("rustc"))
        .current_dir(ROOT)
        .output()
        .unwrap()
}

fn errors(out: &Output) -> Vec<String> {
    let text = String::from_utf8_lossy(&out.stderr);
    let mut lines = text.lines();
    let mut found = Vec::new();
    while let Some(line) = lines.next() {
        if line.starts_with("error[") {
            found.push(line.to_string());
            found.extend(lines.next().map(String::from));
        }
    }
    found
}

#[test]
fn every_command_that_compiles_names_the_compiler_and_the_way_out() {
    let dir = fake_rustc(
        "absent",
        "printf '%s\\n' /opt/homebrew/Cellar/rust/1.100.1 /opt/homebrew/Cellar/rust/1.100.1/none/lib; exit 0",
    );
    for args in [&["build"][..], &["build", "--check"], &["test"]] {
        let out = run(&dir, args);
        assert_eq!(out.status.code(), Some(1), "{out:?}");
        let errors = errors(&out);
        assert_eq!(errors.len(), 2, "{args:?}: {out:?}");
        assert_eq!(
            errors[0],
            "error[Z0215]: the rustc in /opt/homebrew/Cellar/rust/1.100.1 has no wasm32v1-none target"
        );
        assert!(errors[1].contains("`rustup which rustc`"), "{errors:?}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_compiler_that_does_not_know_the_target_is_refused_too() {
    let dir = fake_rustc("unknown", "echo 'error: target not found' >&2; exit 1");
    let out = run(&dir, &["build"]);
    assert_eq!(
        errors(&out)[0],
        "error[Z0215]: the rustc on PATH has no wasm32v1-none target",
        "{out:?}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_compiler_with_the_target_goes_on() {
    let dir = fake_rustc("present", "printf '%s\\n' / /; exit 0");
    let out = run(&dir, &["build"]);
    let errors = errors(&out);
    assert!(errors[0].contains("rustc version exited"), "{out:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}
