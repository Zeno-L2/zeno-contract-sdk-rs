//! Runs `cargo zeno build --check` in a copy of this workspace. It
//! needs a zeno-exec binary and the wasm toolchain: the test checks
//! nothing unless `ZENO_EXEC` is set, and fails instead when
//! `ZENO_REQUIRE_WASM_TESTS` is 1.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

type Snapshot = BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)>;

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if matches!(name.to_str(), Some("target" | ".git")) {
            continue;
        }
        let dest = to.join(&name);
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), &dest).unwrap();
        }
    }
}

fn snapshot(dir: &Path, out: &mut Snapshot) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            snapshot(&path, out);
        } else {
            let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
            out.insert(path.clone(), (std::fs::read(&path).unwrap(), modified));
        }
    }
}

fn snap(dir: &Path) -> Snapshot {
    let mut s = Snapshot::new();
    snapshot(dir, &mut s);
    s
}

fn run_check(dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cargo-zeno"))
        .args(["build", "--check"])
        .current_dir(dir)
        .output()
        .unwrap()
}

fn run_build(dir: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cargo-zeno"))
        .arg("build")
        .current_dir(dir)
        .output()
        .unwrap()
}

fn z0207_lines(out: &Output) -> Vec<String> {
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter(|l| l.starts_with("error[Z0207]"))
        .map(String::from)
        .collect()
}

#[test]
fn check_reports_differences_and_never_writes_to_the_workspace() {
    if std::env::var_os("ZENO_EXEC").is_none_or(|v| v.is_empty()) {
        assert_ne!(
            std::env::var("ZENO_REQUIRE_WASM_TESTS").as_deref(),
            Ok("1"),
            "ZENO_EXEC is not set"
        );
        return;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let work = std::env::temp_dir().join(format!(
        "cargo-zeno-check-mode-{}-{nanos}",
        std::process::id()
    ));
    // Exclusive creation with mode 0700 fails if the path exists.
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&work)
        .unwrap();
    copy_tree(&std::fs::canonicalize(ROOT).unwrap(), &work);

    // Committed artifacts match a fresh build, and nothing changes.
    let before = snap(&work);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let out = run_check(&work);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(z0207_lines(&out).is_empty());
    assert!(snap(&work) == before, "a passing check changed the tree");

    // One altered and one missing artifact, each reported once.
    let altered = work.join("examples/counter/artifacts/counter.interface.json");
    let missing = work.join("examples/counter/artifacts/counter-v2.hashes.json");
    let mut bytes = std::fs::read(&altered).unwrap();
    bytes.push(b'x');
    std::fs::write(&altered, bytes).unwrap();
    std::fs::remove_file(&missing).unwrap();
    let before = snap(&work);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let out = run_check(&work);
    assert_eq!(out.status.code(), Some(1));
    let lines = z0207_lines(&out);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines
            .iter()
            .any(|l| l.contains("counter.interface.json")
                && l.contains("differs from a fresh build")),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.contains("counter-v2.hashes.json") && l.contains("is missing")),
        "{lines:?}"
    );
    assert!(snap(&work) == before, "a failing check changed the tree");

    std::fs::remove_dir_all(&work).unwrap();
}

fn lines_with(out: &Output, prefix: &str) -> Vec<String> {
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter(|l| l.starts_with(prefix))
        .map(String::from)
        .collect()
}

/// A private scratch directory holding a copy of this workspace, or
/// `None` when the test must not run.
fn workspace_copy(tag: &str) -> Option<PathBuf> {
    if std::env::var_os("ZENO_EXEC").is_none_or(|v| v.is_empty()) {
        assert_ne!(
            std::env::var("ZENO_REQUIRE_WASM_TESTS").as_deref(),
            Ok("1"),
            "ZENO_EXEC is not set"
        );
        return None;
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let work =
        std::env::temp_dir().join(format!("cargo-zeno-{tag}-{}-{nanos}", std::process::id()));
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&work)
        .unwrap();
    copy_tree(&std::fs::canonicalize(ROOT).unwrap(), &work);
    Some(work)
}

#[test]
fn a_release_profile_in_a_config_file_fails_check() {
    let Some(work) = workspace_copy("check-config") else {
        return;
    };
    let config = work.join(".cargo/config.toml");
    let mut text = std::fs::read_to_string(&config).unwrap();
    text.push_str("\n[profile.release]\nopt-level = 3\n");
    std::fs::write(&config, text).unwrap();
    let before = snap(&work);
    let out = run_check(&work);
    assert_eq!(out.status.code(), Some(1));
    let lines = lines_with(&out, "error[Z0203]");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains(".cargo/config.toml"), "{lines:?}");
    assert!(lines_with(&out, "error[Z0207]").is_empty());
    assert!(snap(&work) == before, "a failing check changed the tree");
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn a_symlinked_artifacts_directory_fails_check() {
    let Some(work) = workspace_copy("check-link") else {
        return;
    };
    let moved = std::env::temp_dir().join(format!(
        "cargo-zeno-check-moved-{}-{}",
        std::process::id(),
        work.file_name().unwrap().to_string_lossy()
    ));
    let artifacts = work.join("examples/counter/artifacts");
    std::fs::rename(&artifacts, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &artifacts).unwrap();
    let altered = moved.join("counter.interface.json");
    let mut bytes = std::fs::read(&altered).unwrap();
    bytes.push(b'x');
    std::fs::write(&altered, bytes).unwrap();
    let before = snap(&moved);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let out = run_check(&work);
    assert_eq!(out.status.code(), Some(1));
    let lines = lines_with(&out, "error[Z0214]");
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("examples/counter/artifacts"), "{lines:?}");
    assert!(snap(&moved) == before, "the check wrote through the link");
    std::fs::remove_dir_all(&work).unwrap();
    std::fs::remove_dir_all(&moved).unwrap();
}

#[test]
fn a_failed_build_leaves_every_artifacts_directory_unchanged() {
    let Some(work) = workspace_copy("build-staged") else {
        return;
    };
    let artifacts = ["examples/counter", "examples/vault", "tests/vault-shape"]
        .map(|krate| work.join(krate).join("artifacts"));
    let counter_wasm = work.join("examples/counter/artifacts/counter.wasm");
    std::fs::write(&counter_wasm, "stale").unwrap();
    let source = work.join("examples/counter/src/lib.rs");
    let mut text = std::fs::read_to_string(&source).unwrap();
    text.push_str("\n#[cfg(feature = \"v2\")]\ncompile_error!(\"broken v2\");\n");
    std::fs::write(&source, text).unwrap();
    let before: Vec<Snapshot> = artifacts.iter().map(|dir| snap(dir)).collect();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let out = run_build(&work);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(std::fs::read(&counter_wasm).unwrap(), b"stale");
    for (dir, want) in artifacts.iter().zip(&before) {
        assert!(snap(dir) == *want, "{} changed", dir.display());
    }
    std::fs::remove_dir_all(&work).unwrap();
}

/// A `zeno-exec` stand-in that reports `version_json` for `version` and
/// otherwise runs the binary named by `ZENO_EXEC`.
fn fake_exec(dir: &Path, version_json: &str) -> PathBuf {
    let real = std::env::var("ZENO_EXEC").unwrap();
    let path = dir.join("fake-zeno-exec");
    std::fs::write(
        &path,
        format!("#!/bin/sh\nif [ \"$1\" = version ]; then echo '{version_json}'; exit 0; fi\nexec '{real}' \"$@\"\n"),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    path
}

#[test]
fn check_refuses_a_zeno_exec_off_the_pin() {
    // build --check compares the binary's SHA-256 with the pin before it
    // asks for the revision, so on a platform with a pinned checksum any
    // other binary fails on the checksum alone.
    let pinned_platform = matches!(
        (std::env::consts::OS, std::env::consts::ARCH),
        ("macos" | "linux", "x86_64" | "aarch64")
    );
    if !pinned_platform {
        return;
    }
    let Some(work) = workspace_copy("check-pin") else {
        return;
    };
    let json = r#"{"version":"0.1.1","revision":"0000000000000000000000000000000000000001","modified":false}"#;
    let exec = fake_exec(&work, json);
    let out = Command::new(env!("CARGO_BIN_EXE_cargo-zeno"))
        .args(["build", "--check"])
        .env("ZENO_EXEC", &exec)
        .current_dir(&work)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(lines_with(&out, "error[Z0202]").len(), 1, "{out:?}");
    assert_eq!(lines_with(&out, "error[").len(), 1, "{out:?}");
    std::fs::remove_dir_all(&work).unwrap();
}
