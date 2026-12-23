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

/// What `cargo zeno <command>` says in this workspace about its build,
/// with the script that gives `answer` first on PATH: the lines of its
/// error, and those of a warning about the target.
fn said(tag: &str, answer: &str, command: &str) -> (Vec<String>, Vec<String>) {
    let dir = fake_rustc(tag, answer);
    let out = run(&dir, command);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let text = String::from_utf8_lossy(&out.stderr);
    let from = |start: &str| {
        let lines = text.lines().skip_while(|l| !l.starts_with(start));
        lines.take(2).map(String::from).collect()
    };
    (from("error[Z"), from("warning[Z0215]"))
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

const FAILED: &str = "error[Z0209]: cargo build for artifact `counter` exited with";

#[test]
fn a_failed_build_names_a_compiler_without_the_target_and_the_way_out() {
    let absent = "printf '%s\\n' /opt/homebrew/Cellar/rust/1.100.1 /opt/homebrew/Cellar/rust/1.100.1/none/lib; exit 0";
    for command in ["build", "test"] {
        let (error, warning) = said(&format!("absent-{command}"), absent, command);
        assert!(error[0].starts_with(FAILED), "{error:?}");
        assert_eq!(warning.len(), 2, "{warning:?}");
        assert_eq!(
            warning[0],
            "warning[Z0215]: the rustc in /opt/homebrew/Cellar/rust/1.100.1 has no wasm32v1-none target"
        );
        assert!(
            warning[1].starts_with("fix: ") && warning[1].contains("`rustup which rustc`"),
            "{warning:?}"
        );
    }
}

#[test]
fn so_does_one_that_does_not_know_the_target() {
    let (error, warning) = said(
        "unknown",
        "echo 'error: no such target' >&2; exit 1",
        "build",
    );
    assert!(error[0].starts_with(FAILED), "{error:?}");
    assert_eq!(
        warning[0],
        "warning[Z0215]: the rustc on PATH has no wasm32v1-none target"
    );
}

#[test]
fn another_failure_says_nothing_of_the_target() {
    // With the target, and with a compiler that crashes.
    for (tag, answer) in [
        ("present", "printf '%s\\n' / /; exit 0"),
        ("crash", "kill -ABRT $$"),
        ("panic", "exit 101"),
    ] {
        let (error, warning) = said(tag, answer, "build");
        assert!(error[0].starts_with(FAILED), "{tag}: {error:?}");
        assert!(warning.is_empty(), "{tag}: {warning:?}");
    }
}
