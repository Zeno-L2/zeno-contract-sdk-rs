//! What a failed build says when the compiler on PATH has no wasm
//! target. A script stands in for the compiler and for `zeno-exec`, so
//! the tests need neither the target nor a download.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

/// A private directory with a `rustc` that answers the question for the
/// target's library with `answer`, compiles nothing for the target and
/// hands every other call to the real one.
fn fake_rustc(tag: &str, answer: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cargo-zeno-target-{tag}-{}", std::process::id()));
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&dir)
        .unwrap();
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("rustc"))
        .find(|p| p.is_file())
        .unwrap();
    let version = r#"{"version":"0.0.0","revision":"0000000000000000000000000000000000000001","modified":false}"#;
    let script = dir.join("rustc");
    std::fs::write(
        &script,
        format!(
            r#"#!/bin/sh
case "$*" in
  version) echo '{version}'; exit 0 ;;
  '--print sysroot --print target-libdir --target wasm32v1-none') {answer} ;;
  *'--target wasm32v1-none'*) echo "error[E0463]: can't find crate for core" >&2; exit 1 ;;
esac
exec '{}' "$@"
"#,
            real.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    dir
}

/// The errors and fixes of `cargo zeno <command>` in this workspace, with the
/// script that gives `answer` first on PATH.
fn errors(tag: &str, answer: &str, command: &str) -> Vec<String> {
    let dir = fake_rustc(tag, answer);
    let out = run(&dir, command);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let text = String::from_utf8_lossy(&out.stderr);
    // The script's zeno-exec is not the pinned one, which is a warning
    // with a fix of its own.
    text.lines()
        .skip_while(|l| !l.starts_with("error[Z"))
        .filter(|l| l.starts_with("error[Z") || l.starts_with("fix: "))
        .map(String::from)
        .collect()
}

fn run(dir: &Path, command: &str) -> Output {
    let mut path = vec![dir.to_path_buf()];
    path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    Command::new(env!("CARGO_BIN_EXE_cargo-zeno"))
        .arg(command)
        .env("PATH", std::env::join_paths(path).unwrap())
        .env("ZENO_EXEC", dir.join("rustc"))
        .current_dir(ROOT)
        .output()
        .unwrap()
}

#[test]
fn a_failed_build_names_a_compiler_without_the_target_and_the_way_out() {
    let absent = "printf '%s\\n' /opt/homebrew/Cellar/rust/1.100.1 /opt/homebrew/Cellar/rust/1.100.1/none/lib; exit 0";
    for command in ["build", "test"] {
        let errors = errors(&format!("absent-{command}"), absent, command);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert_eq!(
            errors[0],
            "error[Z0215]: the rustc in /opt/homebrew/Cellar/rust/1.100.1 has no wasm32v1-none target"
        );
        assert!(errors[1].contains("`rustup which rustc`"), "{errors:?}");
    }
}

#[test]
fn so_does_one_that_does_not_know_the_target() {
    let errors = errors(
        "unknown",
        "echo 'error: no such target' >&2; exit 1",
        "build",
    );
    assert_eq!(
        errors[0],
        "error[Z0215]: the rustc on PATH has no wasm32v1-none target"
    );
}

#[test]
fn another_failure_keeps_its_own_error() {
    // With the target, and with a compiler that crashes.
    for (tag, answer) in [
        ("present", "printf '%s\\n' / /; exit 0"),
        ("crash", "kill -ABRT $$"),
        ("panic", "exit 101"),
    ] {
        let errors = errors(tag, answer, "build");
        assert!(
            errors[0].starts_with("error[Z0209]: cargo build for artifact"),
            "{tag}: {errors:?}"
        );
    }
}
