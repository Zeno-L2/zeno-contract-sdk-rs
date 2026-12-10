//! `cargo zeno test`: builds the artifacts, then runs each contract
//! crate's tests against `zeno-exec`.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::Stdio;

use crate::build::{self, ContractCrate, Workspace, cargo_bin, cargo_command};
use crate::diag::{Diag, Report, TestReport};
use crate::explain;

/// `test <name> ... ok` gives `(name, true)` and `... FAILED` gives
/// `(name, false)`. Any other line gives `None`.
fn parse_test_line(line: &str) -> Option<(&str, bool)> {
    let rest = line.strip_prefix("test ")?;
    if let Some(name) = rest.strip_suffix(" ... ok") {
        Some((name, true))
    } else {
        rest.strip_suffix(" ... FAILED").map(|name| (name, false))
    }
}

/// `name=code_hash` for each artifact of `krate`, from this run's
/// report, joined by `,`.
fn fresh_list(krate: &ContractCrate, report: &Report) -> Result<String, Diag> {
    let mut pairs = Vec::new();
    for art in &krate.artifacts {
        let Some(built) = report.artifacts.iter().find(|a| a.name == art.name) else {
            return Err(Diag::new(
                "Z0209",
                format!("the build report has no artifact `{}`", art.name),
                explain::fix("Z0209"),
            ));
        };
        pairs.push(format!("{}={}", art.name, built.code_hash));
    }
    Ok(pairs.join(","))
}

pub fn run_tests(ws: &Workspace, exec: &Path, report: &mut Report) -> Result<(), Diag> {
    build::build(ws, exec, report)?;
    let cargo = cargo_bin();
    let exec = std::path::absolute(exec).unwrap_or_else(|_| exec.to_path_buf());
    let mut tests = TestReport::default();
    let mut broken = Vec::new();
    for krate in &ws.crates {
        let fresh = fresh_list(krate, report)?;
        let mut cmd = cargo_command(&cargo, &ws.root);
        cmd.args(["test", "--lib", "--locked", "-p", &krate.package])
            .arg("--target-dir")
            .arg(ws.root.join("target/zeno/host"))
            .env("ZENO_EXEC", &exec)
            .env("ZENO_FRESH", fresh)
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .stdout(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| {
            Diag::new(
                "Z0209",
                format!("cannot run cargo test: {e}"),
                explain::fix("Z0209"),
            )
        })?;
        let mut failed_here = false;
        if let Some(out) = child.stdout.take() {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = writeln!(std::io::stderr(), "{line}");
                match parse_test_line(&line) {
                    Some((_, true)) => tests.passed += 1,
                    Some((name, false)) => {
                        tests.failed.push(format!("{}::{name}", krate.package));
                        failed_here = true;
                    }
                    None => {}
                }
            }
        }
        let status = child.wait().map_err(|e| {
            Diag::new(
                "Z0209",
                format!("cannot wait for cargo test: {e}"),
                explain::fix("Z0209"),
            )
        })?;
        if failed_here || !status.success() {
            broken.push(krate.package.clone());
        }
    }
    report.tests = Some(tests);
    if broken.is_empty() {
        Ok(())
    } else {
        Err(Diag::new(
            "Z0213",
            format!("tests failed in {}", broken.join(", ")),
            explain::fix("Z0213"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lines_are_read() {
        assert_eq!(
            parse_test_line("test tests::a ... ok"),
            Some(("tests::a", true))
        );
        assert_eq!(
            parse_test_line("test tests::b ... FAILED"),
            Some(("tests::b", false))
        );
        assert_eq!(parse_test_line("test tests::c ... ignored"), None);
        assert_eq!(parse_test_line("running 3 tests"), None);
        assert_eq!(parse_test_line("test result: ok. 3 passed"), None);
    }

    fn report_of(names: &[&str]) -> Report {
        let mut r = Report::default();
        for n in names {
            r.artifacts.push(crate::diag::ArtifactReport {
                name: (*n).into(),
                wasm: String::new(),
                code_hash: format!("hash-{n}"),
                instrumented_code_hash: String::new(),
                size: 0,
                instrumented_size: 0,
                initial_pages: 0,
            });
        }
        r
    }

    #[test]
    fn fresh_list_names_only_the_crate_and_needs_each_artifact() {
        let krate = ContractCrate {
            package: "p".into(),
            dir: Default::default(),
            lib_name: "p".into(),
            artifacts: vec![build::Artifact {
                name: "a".into(),
                features: vec![],
                metadata: None,
            }],
        };
        assert_eq!(
            fresh_list(&krate, &report_of(&["a", "b"])).unwrap(),
            "a=hash-a"
        );
        assert_eq!(
            fresh_list(&krate, &report_of(&["b"])).unwrap_err().code,
            "Z0209"
        );
    }
}
