//! Workspace loading, the wasm build and the reproducibility check.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::diag::{ArtifactReport, Diag, Report};
use crate::explain;
use crate::strip;
use crate::zeno_exec::{self, Validated};
use zeno_contract::__private::{INTERFACE_SECTION, Interface};

pub struct Workspace {
    pub root: PathBuf,
    /// Sorted by package name.
    pub crates: Vec<ContractCrate>,
}

pub struct ContractCrate {
    pub package: String,
    pub dir: PathBuf,
    pub lib_name: String,
    pub artifacts: Vec<Artifact>,
}

pub struct Artifact {
    pub name: String,
    pub features: Vec<String>,
    pub metadata: Option<String>,
}

fn diag(code: &'static str, message: impl Into<String>) -> Diag {
    Diag::new(code, message, explain::fix(code))
}

/// The cargo binary: the `CARGO` variable, else `cargo`.
pub fn cargo_bin() -> PathBuf {
    std::env::var_os("CARGO")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("cargo"))
}

/// A cargo command whose output goes to stderr and whose environment
/// cannot override the checked profile or the compiler: `RUSTC=rustc`
/// outranks a `build.rustc` configuration key, so cargo runs the
/// compiler that `rustc -vV` reports from the workspace root.
pub fn cargo_command(cargo: &Path, dir: &Path) -> Command {
    let mut cmd = Command::new(cargo);
    cmd.current_dir(dir)
        .stdout(Stdio::from(std::io::stderr()))
        .stderr(Stdio::from(std::io::stderr()))
        .env("RUSTC", "rustc")
        .env_remove("CARGO_INCREMENTAL");
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("CARGO_PROFILE_") {
            cmd.env_remove(k);
        }
    }
    cmd
}

/// `release` and `commit-hash` of `rustc -vV` output, joined by one
/// space; `None` when either line is missing.
fn parse_rustc_version(text: &str) -> Option<String> {
    let field = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .map(str::trim)
    };
    Some(format!(
        "{} {}",
        field("release: ")?,
        field("commit-hash: ")?
    ))
}

/// `rustc -vV` with `dir` as its current directory, so the toolchain
/// file that applies to `dir` selects the compiler.
fn rustc_command(dir: &Path) -> Command {
    let mut cmd = Command::new("rustc");
    cmd.arg("-vV").current_dir(dir);
    cmd
}

/// `parse_rustc_version` of `rustc_command(dir)`'s output.
fn rustc_version(dir: &Path) -> Result<String, Diag> {
    let out = rustc_command(dir)
        .stderr(Stdio::from(std::io::stderr()))
        .output()
        .map_err(|e| diag("Z0209", format!("cannot run rustc -vV: {e}")))?;
    if !out.status.success() {
        return Err(diag(
            "Z0209",
            format!("rustc -vV exited with {}", out.status),
        ));
    }
    parse_rustc_version(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| diag("Z0209", "rustc -vV printed no release or commit-hash line"))
}

/// The target every artifact is compiled for.
const TARGET: &str = "wasm32v1-none";

/// Names the compiler that runs in `dir` when it has no standard library
/// for `TARGET`. `None` when it has one, or does not answer. For a build
/// that has failed: cargo then advises `rustup target add`, which changes
/// nothing for a Rust that rustup did not install. A warning beside the
/// error, since cargo's `build-std` works without the library and the
/// build may have failed for another reason.
fn missing_target(dir: &Path) -> Option<Diag> {
    let out = Command::new("rustc")
        .args(["--print", "sysroot", "--print", "target-libdir"])
        .args(["--target", TARGET])
        .current_dir(dir)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines();
    let place = match (out.status.code()?, lines.next(), lines.next()) {
        (0, Some(sysroot), Some(lib)) if !Path::new(lib).is_dir() => format!("in {sysroot}"),
        // How rustc ends for a target it does not know.
        (1, None, _) => "on PATH".to_string(),
        _ => return None,
    };
    Some(diag(
        "Z0215",
        format!("the rustc {place} has no {TARGET} target"),
    ))
}

/// The revision a `zeno-exec version` reports, with `+modified`
/// appended when it was built from a modified tree.
fn exec_revision(v: &zeno_exec::Version) -> String {
    if v.modified {
        format!("{}+modified", v.revision)
    } else {
        v.revision.clone()
    }
}

/// `cargo_home` when set and not empty, else `home` joined with
/// `.cargo`; `None` when neither is set.
fn cargo_home_from(cargo_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    cargo_home
        .filter(|c| !c.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|h| PathBuf::from(h).join(".cargo")))
}

/// `cargo_home_from` over the `CARGO_HOME` and `HOME` variables.
fn cargo_home() -> Option<PathBuf> {
    cargo_home_from(std::env::var_os("CARGO_HOME"), std::env::var_os("HOME"))
}

/// Refuses `[profile.release]`, a subtable of it, or an `include` key
/// in any cargo configuration file read for a build run in `dir`: the
/// `.cargo/config.toml` and `.cargo/config` of `dir` and each ancestor,
/// then `config.toml` and `config` in `cargo_home`. A configuration
/// profile would change the build while the workspace manifest looks
/// right, and an included file is not read here.
fn check_config_profiles(dir: &Path, cargo_home: Option<&Path>) -> Result<(), Diag> {
    let mut files = Vec::new();
    for ancestor in dir.ancestors() {
        for name in ["config.toml", "config"] {
            files.push(ancestor.join(".cargo").join(name));
        }
    }
    if let Some(home) = cargo_home {
        for name in ["config.toml", "config"] {
            files.push(home.join(name));
        }
    }
    for path in files {
        if !path.is_file() {
            continue;
        }
        let text = std::fs::read_to_string(&path).map_err(|e| io_err("read", &path, e))?;
        let doc: toml::Table = toml::from_str(&text).map_err(|e| {
            diag(
                "Z0209",
                format!(
                    "cannot parse the cargo configuration file {}: {e}",
                    path.display()
                ),
            )
        })?;
        let has_release = doc
            .get("profile")
            .and_then(|p| p.as_table())
            .is_some_and(|p| p.contains_key("release"));
        if has_release {
            return Err(Diag::new(
                "Z0203",
                format!("{} sets [profile.release]", path.display()),
                format!(
                    "remove [profile.release] from {}; the release profile comes only from the workspace Cargo.toml",
                    path.display()
                ),
            ));
        }
        if doc.contains_key("include") {
            return Err(Diag::new(
                "Z0203",
                format!("{} includes other configuration files", path.display()),
                format!("remove the include key from {}", path.display()),
            ));
        }
    }
    Ok(())
}

pub fn load_workspace(cargo: &Path, cwd: &Path) -> Result<Workspace, Diag> {
    let out = Command::new(cargo)
        .args(["metadata", "--format-version", "1", "--no-deps"])
        .current_dir(cwd)
        .stderr(Stdio::from(std::io::stderr()))
        .output()
        .map_err(|e| diag("Z0209", format!("cannot run cargo metadata: {e}")))?;
    if !out.status.success() {
        return Err(diag(
            "Z0209",
            format!("cargo metadata exited with {}", out.status),
        ));
    }
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| diag("Z0209", format!("cargo metadata wrote invalid JSON: {e}")))?;
    let root = PathBuf::from(meta["workspace_root"].as_str().unwrap_or_default());
    if !root.join("Cargo.lock").is_file() {
        return Err(diag(
            "Z0204",
            format!("{} does not exist", root.join("Cargo.lock").display()),
        ));
    }
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).map_err(|e| {
        diag(
            "Z0209",
            format!("cannot read the workspace Cargo.toml: {e}"),
        )
    })?;
    check_profile(&manifest)?;
    check_config_profiles(&root, cargo_home().as_deref())?;

    let mut crates = Vec::new();
    for pkg in meta["packages"].as_array().into_iter().flatten() {
        let table = &pkg["metadata"]["zeno"];
        if table.is_null() {
            continue;
        }
        let package = pkg["name"].as_str().unwrap_or_default().to_string();
        let artifacts = parse_zeno_table(&package, table)?;
        let lib_name = pkg["targets"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|t| {
                t["crate_types"]
                    .as_array()
                    .is_some_and(|c| c.iter().any(|c| c == "cdylib"))
            })
            .and_then(|t| t["name"].as_str())
            .map(|n| n.replace('-', "_"))
            .ok_or_else(|| diag("Z0208", format!("package `{package}` has no cdylib target")))?;
        let dir = Path::new(pkg["manifest_path"].as_str().unwrap_or_default())
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        crates.push(ContractCrate {
            package,
            dir,
            lib_name,
            artifacts,
        });
    }
    if crates.is_empty() {
        return Err(diag(
            "Z0208",
            "no workspace member has a [package.metadata.zeno] table",
        ));
    }
    crates.sort_by(|a, b| a.package.cmp(&b.package));
    let mut seen = BTreeSet::new();
    for a in crates.iter().flat_map(|c| &c.artifacts) {
        if !seen.insert(a.name.as_str()) {
            return Err(diag(
                "Z0208",
                format!("artifact name `{}` is used twice in the workspace", a.name),
            ));
        }
    }
    Ok(Workspace { root, crates })
}

/// The release profile every contract build must use.
fn required_profile() -> Vec<(&'static str, toml::Value)> {
    vec![
        ("opt-level", toml::Value::String("z".into())),
        ("lto", toml::Value::Boolean(true)),
        ("codegen-units", toml::Value::Integer(1)),
        ("panic", toml::Value::String("abort".into())),
        ("strip", toml::Value::Boolean(true)),
        ("debug", toml::Value::Boolean(false)),
    ]
}

pub fn check_profile(root_manifest: &str) -> Result<(), Diag> {
    let doc: toml::Table = toml::from_str(root_manifest).map_err(|e| {
        diag(
            "Z0209",
            format!("cannot parse the workspace Cargo.toml: {e}"),
        )
    })?;
    let release = doc
        .get("profile")
        .and_then(|p| p.get("release"))
        .and_then(|r| r.as_table())
        .cloned()
        .unwrap_or_default();
    let required = required_profile();
    for (key, want) in &required {
        match release.get(*key) {
            None => {
                return Err(Diag::new(
                    "Z0203",
                    format!("[profile.release] does not set `{key}`"),
                    format!("set `{key} = {want}` in [profile.release]"),
                ));
            }
            Some(got) if got != want => {
                return Err(Diag::new(
                    "Z0203",
                    format!("[profile.release] sets `{key}` to {got}, not {want}"),
                    format!("set `{key} = {want}` in [profile.release]"),
                ));
            }
            Some(_) => {}
        }
    }
    for key in release.keys() {
        if !required.iter().any(|(k, _)| k == key) {
            return Err(Diag::new(
                "Z0203",
                format!("[profile.release] sets `{key}`, which is not allowed"),
                format!("remove `{key}` from [profile.release]"),
            ));
        }
    }
    Ok(())
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

fn check_artifact_name(name: &str) -> Result<(), String> {
    if !valid_name(name) {
        return Err(format!(
            "artifact name `{name}` does not match [a-z0-9][a-z0-9_-]*"
        ));
    }
    if name == "host" || name == "zeno-exec" {
        return Err(format!("artifact name `{name}` is reserved"));
    }
    Ok(())
}

pub fn parse_zeno_table(package: &str, table: &serde_json::Value) -> Result<Vec<Artifact>, Diag> {
    let bad = |why: String| diag("Z0208", format!("package `{package}`: {why}"));
    let Some(table) = table.as_object() else {
        return Err(bad("[package.metadata.zeno] is not a table".into()));
    };
    if let Some(key) = table.keys().find(|k| *k != "artifacts") {
        return Err(bad(format!(
            "unknown key `{key}` in [package.metadata.zeno]"
        )));
    }
    let Some(list) = table.get("artifacts") else {
        check_artifact_name(package).map_err(bad)?;
        return Ok(vec![Artifact {
            name: package.to_string(),
            features: Vec::new(),
            metadata: None,
        }]);
    };
    let Some(list) = list.as_array() else {
        return Err(bad("`artifacts` is not an array".into()));
    };
    let mut out = Vec::new();
    for entry in list {
        let Some(entry) = entry.as_object() else {
            return Err(bad("an `artifacts` entry is not a table".into()));
        };
        if let Some(key) = entry
            .keys()
            .find(|k| !["name", "features", "metadata"].contains(&k.as_str()))
        {
            return Err(bad(format!("unknown key `{key}` in an artifact")));
        }
        let Some(name) = entry.get("name").and_then(|n| n.as_str()) else {
            return Err(bad("an artifact needs a string `name`".into()));
        };
        check_artifact_name(name).map_err(bad)?;
        if out.iter().any(|a: &Artifact| a.name == name) {
            return Err(bad(format!("artifact name `{name}` is used twice")));
        }
        let mut features = Vec::new();
        if let Some(f) = entry.get("features") {
            let Some(f) = f.as_array() else {
                return Err(bad(format!("`features` of `{name}` is not an array")));
            };
            for item in f {
                let Some(s) = item.as_str() else {
                    return Err(bad(format!("`features` of `{name}` holds a non-string")));
                };
                features.push(s.to_string());
            }
        }
        let metadata = match entry.get("metadata") {
            None => None,
            Some(m) => match m.as_str() {
                Some(s) if s == "immutable" || s.starts_with("owner:") => Some(s.to_string()),
                _ => {
                    return Err(bad(format!(
                        "`metadata` of `{name}` must be \"immutable\" or \"owner:<address>\""
                    )));
                }
            },
        };
        out.push(Artifact {
            name: name.to_string(),
            features,
            metadata,
        });
    }
    Ok(out)
}

fn io_err(what: &str, path: &Path, e: std::io::Error) -> Diag {
    diag("Z0209", format!("cannot {what} {}: {e}", path.display()))
}

fn run_step(mut cmd: Command, what: &str) -> Result<(), Diag> {
    let status = cmd
        .status()
        .map_err(|e| diag("Z0209", format!("cannot run {what}: {e}")))?;
    if status.success() {
        Ok(())
    } else {
        Err(diag("Z0209", format!("{what} exited with {status}")))
    }
}

fn feature_args(cmd: &mut Command, features: &[String]) {
    if !features.is_empty() {
        cmd.arg("--features").arg(features.join(","));
    }
}

fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// Builds, strips and validates every artifact, writes the staged files
/// under `target/zeno` and copies them into each crate's `artifacts`.
pub fn build(ws: &Workspace, exec: &Path, report: &mut Report) -> Result<(), Diag> {
    let cargo = cargo_bin();
    let cargo_home = cargo_home().unwrap_or_default();
    let flags = [
        "-C".to_string(),
        "link-arg=--stack-first".into(),
        "-C".into(),
        "link-arg=-zstack-size=32768".into(),
        "-C".into(),
        "link-arg=--compress-relocations".into(),
        format!("--remap-path-prefix={}=/cargo", cargo_home.display()),
    ]
    .join("\x1f");
    let stage = ws.root.join("target/zeno");
    std::fs::create_dir_all(&stage).map_err(|e| io_err("create", &stage, e))?;
    let rustc = rustc_version(&ws.root)?;
    let exec_revision = exec_revision(&zeno_exec::version(exec)?);

    let mut staged: Vec<(PathBuf, &String)> = Vec::new();
    for krate in &ws.crates {
        for art in &krate.artifacts {
            let name = &art.name;
            // 1. The wasm build.
            let mut cmd = cargo_command(&cargo, &ws.root);
            cmd.args([
                "build",
                "--release",
                "--locked",
                "--target",
                TARGET,
                "-p",
                &krate.package,
            ]);
            feature_args(&mut cmd, &art.features);
            cmd.arg("--target-dir")
                .arg(stage.join(name))
                .env("CARGO_ENCODED_RUSTFLAGS", &flags);
            run_step(cmd, &format!("cargo build for artifact `{name}`"))
                .inspect_err(|_| report.warnings.extend(missing_target(&ws.root)))?;

            // 2. Strip and hash.
            let built = stage
                .join(name)
                .join(TARGET)
                .join("release")
                .join(format!("{}.wasm", krate.lib_name));
            let raw = std::fs::read(&built).map_err(|e| io_err("read", &built, e))?;
            let stripped = strip::strip(&raw)
                .map_err(|e| diag("Z0209", format!("cannot strip {}: {e}", built.display())))?;
            let code_hash = strip::code_hash(&stripped);
            let wasm = stage.join(format!("{name}.wasm"));
            std::fs::write(&wasm, &stripped).map_err(|e| io_err("write", &wasm, e))?;

            // 3. Validate.
            let v = zeno_exec::validate(exec, &wasm, art.metadata.as_deref())?;
            if v.code_hash != code_hash {
                return Err(diag(
                    "Z0209",
                    format!(
                        "the stripped module hashes to {code_hash} but zeno-exec reports {}",
                        v.code_hash
                    ),
                ));
            }

            // 4. The interface file, from the records in the unstripped
            // module.
            let iface = stage.join(format!("{name}.interface.json"));
            let interface = interface_of(name, &raw)?;
            std::fs::write(&iface, interface.to_json(&code_hash))
                .map_err(|e| io_err("write", &iface, e))?;

            // 5. The hashes file. The committed copies follow the last
            // artifact.
            let hashes = stage.join(format!("{name}.hashes.json"));
            std::fs::write(&hashes, hashes_json(&v, &rustc, &exec_revision))
                .map_err(|e| io_err("write", &hashes, e))?;
            let dest = krate.dir.join("artifacts");
            staged.push((dest.clone(), name));
            report.artifacts.push(ArtifactReport {
                name: name.clone(),
                wasm: rel(&ws.root, &dest.join(format!("{name}.wasm"))),
                code_hash: v.code_hash,
                instrumented_code_hash: v.instrumented_code_hash,
                size: v.size,
                instrumented_size: v.instrumented_size,
                initial_pages: v.initial_pages,
            });
        }
    }
    for (dest, name) in staged {
        std::fs::create_dir_all(&dest).map_err(|e| io_err("create", &dest, e))?;
        for ext in ["wasm", "interface.json", "hashes.json"] {
            let from = stage.join(format!("{name}.{ext}"));
            let to = dest.join(format!("{name}.{ext}"));
            std::fs::copy(&from, &to).map_err(|e| io_err("copy to", &to, e))?;
        }
    }
    Ok(())
}

/// Step 4: the interface of artifact `name`, from the records in the
/// unstripped module `raw`, checked.
fn interface_of(name: &str, raw: &[u8]) -> Result<Interface, Diag> {
    let section = strip::custom_section(raw, INTERFACE_SECTION).map_err(|e| {
        diag(
            "Z0209",
            format!("cannot read the interface records of `{name}`: {e}"),
        )
    })?;
    let no_records = || {
        Diag::new(
            "Z0209",
            format!("the module of `{name}` carries no interface records"),
            "put one #[contract] module in the crate",
        )
    };
    if section.is_empty() {
        return Err(no_records());
    }
    let interface = Interface::from_section(section.leak()).map_err(|e| {
        diag(
            "Z0209",
            format!("the interface records of `{name}` do not decode: {e}"),
        )
    })?;
    if interface.entries() == 0 {
        return Err(no_records());
    }
    interface.check().map_err(|m| check_diag(&m))?;
    Ok(interface)
}

/// The diag for a `check()` message "Zxxxx: message\nfix: text": that
/// code when it is a Z01xx code with a catalogue section, else Z0209.
fn check_diag(message: &str) -> Diag {
    let (head, fix) = message.split_once("\nfix: ").unwrap_or((message, ""));
    if let Some(code) = head.get(..5)
        && let Some(text) = head.strip_prefix(&format!("{code}: "))
        && let Some(section) = explain::section(code)
        && code.starts_with("Z01")
    {
        return Diag::new(&section[3..8], text, fix);
    }
    diag("Z0209", message)
}

#[derive(serde::Serialize)]
struct Hashes<'a> {
    code_hash: &'a str,
    instrumented_code_hash: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata_hash: Option<&'a str>,
    rustc: &'a str,
    zeno_exec_revision: &'a str,
}

/// The hashes file: `Hashes` as compact JSON and a newline. Metadata
/// is written only when both metadata members are present.
fn hashes_json(v: &Validated, rustc: &str, zeno_exec_revision: &str) -> String {
    let (metadata, metadata_hash) = match (&v.metadata, &v.metadata_hash) {
        (Some(m), Some(h)) => (Some(m.as_str()), Some(h.as_str())),
        _ => (None, None),
    };
    let hashes = Hashes {
        code_hash: &v.code_hash,
        instrumented_code_hash: &v.instrumented_code_hash,
        metadata,
        metadata_hash,
        rustc,
        zeno_exec_revision,
    };
    let mut s = serde_json::to_string(&hashes).expect("the hashes serialise");
    s.push('\n');
    s
}

/// Rebuilds the workspace in a scratch copy and compares every artifact
/// file with the one under the original root. Nothing is written under
/// the original root.
pub fn check(ws: &Workspace, cargo: &Path, exec: &Path, report: &mut Report) -> Result<(), Diag> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let copy = std::env::temp_dir().join(format!("zeno-check-{}-{nanos}", std::process::id()));
    create_private_dir(&copy)?;
    let result = check_in(ws, cargo, exec, report, &copy);
    let _ = std::fs::remove_dir_all(&copy);
    result
}

/// Creates `path` exclusively; on unix only its owner can use it.
fn create_private_dir(path: &Path) -> Result<(), Diag> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path).map_err(|e| io_err("create", path, e))
}

fn check_in(
    ws: &Workspace,
    cargo: &Path,
    exec: &Path,
    report: &mut Report,
    copy: &Path,
) -> Result<(), Diag> {
    copy_workspace(&ws.root, copy)?;
    let copied = load_workspace(cargo, copy)?;
    build(&copied, exec, report)?;
    for krate in &copied.crates {
        for art in &krate.artifacts {
            for ext in ["wasm", "interface.json", "hashes.json"] {
                let file = format!("artifacts/{}.{ext}", art.name);
                let new = krate.dir.join(&file);
                let original = ws
                    .root
                    .join(krate.dir.strip_prefix(&copied.root).unwrap_or(&krate.dir))
                    .join(&file);
                let want = std::fs::read(&new).map_err(|e| io_err("read", &new, e))?;
                match std::fs::read(&original) {
                    Ok(got) if got == want => {}
                    Ok(_) => report.errors.push(diag(
                        "Z0207",
                        format!("{} differs from a fresh build", original.display()),
                    )),
                    Err(_) => report
                        .errors
                        .push(diag("Z0207", format!("{} is missing", original.display()))),
                }
            }
        }
    }
    Ok(())
}

/// Copies the workspace at `root` to `copy`, then checks every link of
/// the copy against the copy's own canonical root, since a relative
/// link that climbs past `/` resolves differently once it is moved
/// deeper.
fn copy_workspace(root: &Path, copy: &Path) -> Result<(), Diag> {
    let canonical = std::fs::canonicalize(root).map_err(|e| io_err("resolve", root, e))?;
    copy_tree(root, copy, &root.join("target"), &canonical)?;
    let copy_root = std::fs::canonicalize(copy).map_err(|e| io_err("resolve", copy, e))?;
    check_copied_links(copy, &copy_root).map_err(|mut d| {
        d.message = d
            .message
            .replacen(&copy.display().to_string(), &root.display().to_string(), 1);
        d
    })
}

fn check_copied_links(dir: &Path, copy_root: &Path) -> Result<(), Diag> {
    for entry in std::fs::read_dir(dir).map_err(|e| io_err("read", dir, e))? {
        let entry = entry.map_err(|e| io_err("read", dir, e))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| io_err("stat", &path, e))?;
        if kind.is_symlink() {
            check_link(&path, copy_root)?;
        } else if kind.is_dir() {
            check_copied_links(&path, copy_root)?;
        }
    }
    Ok(())
}

/// Copies `from` to `to` without `skip` and `.git`. `root` is the
/// canonical workspace root the copy starts from: a symbolic link that
/// is absolute, does not resolve or resolves outside it is refused, so
/// the build in the copy cannot write through a link into the files it
/// compares.
fn copy_tree(from: &Path, to: &Path, skip: &Path, root: &Path) -> Result<(), Diag> {
    std::fs::create_dir_all(to).map_err(|e| io_err("create", to, e))?;
    for entry in std::fs::read_dir(from).map_err(|e| io_err("read", from, e))? {
        let entry = entry.map_err(|e| io_err("read", from, e))?;
        let path = entry.path();
        if path == skip || entry.file_name() == ".git" {
            continue;
        }
        let dest = to.join(entry.file_name());
        let kind = entry.file_type().map_err(|e| io_err("stat", &path, e))?;
        if kind.is_symlink() {
            check_link(&path, root)?;
        }
        if kind.is_dir() {
            copy_tree(&path, &dest, skip, root)?;
        } else if kind.is_symlink() {
            copy_symlink(&path, &dest)?;
        } else {
            std::fs::copy(&path, &dest).map_err(|e| io_err("copy", &path, e))?;
        }
    }
    Ok(())
}

/// Refuses the symbolic link at `path` unless it is relative and
/// resolves to a path under `root`.
fn check_link(path: &Path, root: &Path) -> Result<(), Diag> {
    let link = std::fs::read_link(path).map_err(|e| io_err("read", path, e))?;
    let refuse = |what: String| diag("Z0214", format!("{} {what}", path.display()));
    if link.is_absolute() {
        return Err(refuse("is an absolute link".into()));
    }
    let Ok(target) = std::fs::canonicalize(path) else {
        return Err(refuse("does not resolve".into()));
    };
    if !target.starts_with(root) {
        return Err(refuse(format!(
            "resolves to {}, outside the workspace",
            target.display()
        )));
    }
    Ok(())
}

#[cfg(unix)]
fn copy_symlink(from: &Path, to: &Path) -> Result<(), Diag> {
    let target = std::fs::read_link(from).map_err(|e| io_err("read", from, e))?;
    std::os::unix::fs::symlink(target, to).map_err(|e| io_err("create", to, e))
}

#[cfg(not(unix))]
fn copy_symlink(from: &Path, to: &Path) -> Result<(), Diag> {
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| io_err("copy", from, e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn root_manifest() -> &'static str {
        include_str!("../../../Cargo.toml")
    }

    #[test]
    fn the_root_profile_passes() {
        assert!(check_profile(root_manifest()).is_ok());
    }

    #[test]
    fn profile_errors_name_the_key() {
        let changed = root_manifest().replace("opt-level = \"z\"", "opt-level = 3");
        let e = check_profile(&changed).unwrap_err();
        assert_eq!(e.code, "Z0203");
        assert!(e.message.contains("opt-level"));

        let missing = root_manifest().replace("lto = true\n", "");
        let e = check_profile(&missing).unwrap_err();
        assert!(e.message.contains("lto"));
        assert!(e.fix.contains("lto = true"));

        let extra = format!("{}incremental = true\n", root_manifest());
        let e = check_profile(&extra).unwrap_err();
        assert!(e.message.contains("incremental"));
        assert!(e.fix.contains("remove"));
    }

    #[test]
    fn an_absent_artifacts_key_names_one_artifact_after_the_package() {
        let a = parse_zeno_table("vault-shape", &json!({})).unwrap();
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].name, "vault-shape");
        assert!(a[0].features.is_empty() && a[0].metadata.is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_private_dir_is_owner_only_and_never_reused() {
        use std::os::unix::fs::PermissionsExt;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("cargo-zeno-private-{}-{nanos}", std::process::id()));
        create_private_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert!(create_private_dir(&dir).is_err());
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn a_defaulted_artifact_name_is_checked() {
        for package in ["host", "zeno-exec", "Upper"] {
            let e = parse_zeno_table(package, &json!({})).err().unwrap();
            assert_eq!(e.code, "Z0208", "{package}");
        }
    }

    #[test]
    fn features_and_metadata_are_read() {
        let t = json!({"artifacts": [
            {"name": "a"},
            {"name": "b-2", "features": ["v2"], "metadata": "owner:abc"},
        ]});
        let a = parse_zeno_table("p", &t).unwrap();
        assert_eq!(a[1].name, "b-2");
        assert_eq!(a[1].features, ["v2"]);
        assert_eq!(a[1].metadata.as_deref(), Some("owner:abc"));
    }

    #[test]
    fn malformed_tables_give_z0208() {
        for t in [
            json!({"other": 1}),
            json!({"artifacts": [{"name": "a", "other": 1}]}),
            json!({"artifacts": [{"name": "Bad"}]}),
            json!({"artifacts": [{"name": "host"}]}),
            json!({"artifacts": [{"name": "zeno-exec"}]}),
            json!({"artifacts": [{"name": "a", "metadata": 3}]}),
            json!({"artifacts": [{"name": "a", "metadata": "mutable"}]}),
            json!({"artifacts": [{"name": "a"}, {"name": "a"}]}),
        ] {
            assert_eq!(
                parse_zeno_table("p", &t).err().map(|d| d.code),
                Some("Z0208"),
                "{t}"
            );
        }
    }

    /// A fresh private directory under the system temporary directory.
    fn scratch(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("cargo-zeno-{tag}-{}-{nanos}", std::process::id()));
        create_private_dir(&dir).unwrap();
        dir
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn config_profiles_are_refused_in_every_layer() {
        let t = scratch("cfg-layers");
        let home = t.join("home");
        let dir = t.join("a/b");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        let release = "[profile.release]\nopt-level = 3\n";
        let cases = [
            (dir.join(".cargo/config.toml"), release),
            (t.join("a/.cargo/config.toml"), release),
            (dir.join(".cargo/config"), release),
            (home.join("config.toml"), release),
            (home.join("config"), release),
            (
                dir.join(".cargo/config.toml"),
                "[profile.release.package.foo]\nopt-level = 3\n",
            ),
            (dir.join(".cargo/config.toml"), "include = \"other.toml\"\n"),
        ];
        for (path, text) in cases {
            write(&path, text);
            let e = check_config_profiles(&dir, Some(&home)).unwrap_err();
            assert_eq!(e.code, "Z0203", "{}", path.display());
            assert!(e.message.contains(&path.display().to_string()), "{e:?}");
            std::fs::remove_file(&path).unwrap();
        }
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn other_config_tables_pass() {
        let t = scratch("cfg-other");
        let dir = t.join("a");
        write(
            &dir.join(".cargo/config.toml"),
            "[profile.dev]\nopt-level = 1\n[alias]\nzeno = \"run\"\n",
        );
        assert!(check_config_profiles(&dir, None).is_ok());
        assert!(check_config_profiles(&dir, Some(&t.join("home"))).is_ok());
        write(&dir.join(".cargo/config.toml"), "[profile\n");
        let e = check_config_profiles(&dir, None).unwrap_err();
        assert_eq!(e.code, "Z0209");
        assert!(e.message.contains("config.toml"));
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn cargo_home_prefers_cargo_home() {
        let os = |s: &str| Some(OsString::from(s));
        assert_eq!(cargo_home_from(os("/c"), os("/h")), Some("/c".into()));
        assert_eq!(cargo_home_from(os(""), os("/h")), Some("/h/.cargo".into()));
        assert_eq!(cargo_home_from(None, os("/h")), Some("/h/.cargo".into()));
        assert_eq!(cargo_home_from(None, None), None);
    }

    #[cfg(unix)]
    #[test]
    fn copy_tree_refuses_links_that_leave_the_root() {
        use std::os::unix::fs::symlink;
        let t = scratch("links");
        let root = t.join("root");
        let outside = t.join("outside");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        write(&root.join("inside.txt"), "x");
        symlink("inside.txt", root.join("ok")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let skip = root.join("target");
        let links = [
            ("abs", outside.clone()),
            ("abs-inside", root.join("inside.txt")),
            ("up", PathBuf::from("../../outside")),
            ("gone", PathBuf::from("missing")),
        ];
        for (name, target) in links {
            let link = root.join("sub").join(name);
            symlink(&target, &link).unwrap();
            let e = copy_tree(&root, &t.join("copy"), &skip, &root).unwrap_err();
            assert_eq!(e.code, "Z0214", "{name}");
            assert!(e.message.starts_with(&link.display().to_string()), "{e:?}");
            std::fs::remove_file(&link).unwrap();
            std::fs::remove_dir_all(t.join("copy")).ok();
        }
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn copy_tree_keeps_links_inside_the_root() {
        use std::os::unix::fs::symlink;
        let t = scratch("links-in");
        let root = t.join("root");
        std::fs::create_dir_all(&root).unwrap();
        write(&root.join("inside.txt"), "x");
        symlink("inside.txt", root.join("ok")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        copy_tree(&root, &t.join("copy"), &root.join("target"), &root).unwrap();
        assert_eq!(
            std::fs::read_link(t.join("copy/ok")).unwrap(),
            PathBuf::from("inside.txt")
        );
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_that_climbs_past_the_root_and_returns_is_refused() {
        use std::os::unix::fs::symlink;
        let t = scratch("links-clamp");
        let root = t.join("root");
        std::fs::create_dir_all(root.join("real")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let down = root.to_string_lossy().trim_start_matches('/').to_string();
        let text = format!("{}{down}/real", "../".repeat(40));
        symlink(&text, root.join("art")).unwrap();
        let copy = t.join("deep/er/copy");
        let e = copy_workspace(&root, &copy).unwrap_err();
        assert_eq!(e.code, "Z0214");
        assert!(
            e.message
                .starts_with(&root.join("art").display().to_string()),
            "{e:?}"
        );
        std::fs::remove_dir_all(&t).unwrap();
    }

    /// A module of the 8-byte header and one custom section.
    fn module_with_section(body: &[u8]) -> Vec<u8> {
        let mut payload = vec![INTERFACE_SECTION.len() as u8];
        payload.extend_from_slice(INTERFACE_SECTION.as_bytes());
        payload.extend_from_slice(body);
        let mut module = vec![0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, 0];
        assert!(payload.len() < 0x80);
        module.push(payload.len() as u8);
        module.extend(payload);
        module
    }

    /// One record of `parts`, length prefix included.
    fn record_of(parts: &[&[u8]]) -> Vec<u8> {
        let mut body = Vec::new();
        for p in parts {
            body.extend_from_slice(&(p.len() as u32).to_be_bytes());
            body.extend_from_slice(p);
        }
        let mut out = (body.len() as u32).to_be_bytes().to_vec();
        out.extend(body);
        out
    }

    #[test]
    fn rustc_version_reads_release_and_commit() {
        let text = "rustc 1.99.1 (abc 2026-01-01)\nbinary: rustc\ncommit-hash: deadbeef\ncommit-date: 2026-01-01\nrelease: 1.99.1\n";
        assert_eq!(
            parse_rustc_version(text).as_deref(),
            Some("1.99.1 deadbeef")
        );
        let no_commit = text.replace("commit-hash: deadbeef\n", "");
        assert_eq!(parse_rustc_version(&no_commit), None);
        let no_release = text.replace("release: 1.99.1\n", "");
        assert_eq!(parse_rustc_version(&no_release), None);
    }

    #[test]
    fn rustc_runs_in_the_workspace_root() {
        let dir = Path::new("/some/workspace");
        let cmd = rustc_command(dir);
        assert_eq!(cmd.get_current_dir(), Some(dir));
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["-vV"]);
    }

    #[test]
    fn a_modified_executor_is_named_in_its_revision() {
        let mut v = zeno_exec::Version {
            version: "devel".into(),
            revision: "abc123".into(),
            modified: false,
        };
        assert_eq!(exec_revision(&v), "abc123");
        v.modified = true;
        assert_eq!(exec_revision(&v), "abc123+modified");
    }

    fn validated(metadata: bool) -> Validated {
        Validated {
            code_hash: "c".repeat(64),
            instrumented_code_hash: "i".repeat(64),
            size: 1,
            instrumented_size: 2,
            initial_pages: 1,
            metadata: metadata.then(|| "owner:abc".to_string()),
            metadata_hash: metadata.then(|| "m".repeat(64)),
        }
    }

    #[test]
    fn hashes_json_is_exact() {
        let c = "c".repeat(64);
        let i = "i".repeat(64);
        let m = "m".repeat(64);
        assert_eq!(
            hashes_json(&validated(true), "1.99.1 deadbeef", "abc123"),
            format!(
                "{{\"code_hash\":\"{c}\",\"instrumented_code_hash\":\"{i}\",\"metadata\":\"owner:abc\",\"metadata_hash\":\"{m}\",\"rustc\":\"1.99.1 deadbeef\",\"zeno_exec_revision\":\"abc123\"}}\n"
            )
        );
        assert_eq!(
            hashes_json(&validated(false), "1.99.1 deadbeef", "abc123"),
            format!(
                "{{\"code_hash\":\"{c}\",\"instrumented_code_hash\":\"{i}\",\"rustc\":\"1.99.1 deadbeef\",\"zeno_exec_revision\":\"abc123\"}}\n"
            )
        );
    }

    #[test]
    fn cargo_steps_name_the_compiler() {
        let cmd = cargo_command(Path::new("cargo"), Path::new("."));
        let rustc = cmd.get_envs().find(|(k, _)| *k == "RUSTC");
        assert_eq!(
            rustc,
            Some((
                std::ffi::OsStr::new("RUSTC"),
                Some(std::ffi::OsStr::new("rustc"))
            ))
        );
    }

    #[test]
    fn interface_of_needs_entries() {
        let bare = [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
        let e = interface_of("a", &bare).err().unwrap();
        assert_eq!(e.code, "Z0209");
        assert!(e.message.contains("carries no interface records"), "{e:?}");

        let zero = record_of(&[&0u32.to_be_bytes(), b"n", &0u32.to_be_bytes()]);
        let e = interface_of("a", &module_with_section(&zero))
            .err()
            .unwrap();
        assert_eq!(e.code, "Z0209");
        assert!(e.message.contains("carries no interface records"), "{e:?}");

        let mut one = record_of(&[&0u32.to_be_bytes(), b"d", b"deposit"]);
        one.extend(record_of(&[&1u32.to_be_bytes(), b"n", &1u32.to_be_bytes()]));
        let i = interface_of("a", &module_with_section(&one)).unwrap();
        assert_eq!(i.entries(), 1);
    }

    #[test]
    fn interface_of_applies_the_interface_checks() {
        let records = |namespace: u8| {
            let mut r = record_of(&[
                &0u32.to_be_bytes(),
                b"i",
                b"seen",
                &[namespace],
                b"u64",
                &[0],
            ]);
            r.extend(record_of(&[&1u32.to_be_bytes(), b"n", &1u32.to_be_bytes()]));
            r
        };
        assert!(interface_of("a", &module_with_section(&records(1))).is_ok());
        let e = interface_of("a", &module_with_section(&records(0)))
            .err()
            .unwrap();
        assert_eq!(e.code, "Z0116");
        assert!(e.message.contains("namespace 0x00"), "{e:?}");
    }

    #[test]
    fn check_messages_keep_their_code() {
        let d =
            check_diag("Z0108: duplicate selector 01020304 on method `a`\nfix: rename one method");
        assert_eq!(d.code, "Z0108");
        assert_eq!(d.message, "duplicate selector 01020304 on method `a`");
        assert_eq!(d.fix, "rename one method");
        for code in [
            "Z0109", "Z0110", "Z0113", "Z0114", "Z0115", "Z0116", "Z0117", "Z0118", "Z0122",
        ] {
            assert_eq!(check_diag(&format!("{code}: x\nfix: y")).code, code);
        }
        assert_eq!(check_diag("something else").code, "Z0209");
        let uncatalogued = format!("Z{}: x\nfix: y", 9999);
        assert_eq!(check_diag(&uncatalogued).code, "Z0209");
    }

    #[cfg(unix)]
    #[test]
    fn copy_workspace_refuses_every_link_shape_that_leaves_the_root() {
        use std::os::unix::fs::symlink;
        // (links as (path, text), whether the copy must be refused)
        let cases: &[(&[(&str, &str)], bool)] = &[
            (&[("a", "b"), ("b", "../outside")], true),
            (&[("a", "b"), ("b", "real")], false),
            (&[("x", "../outside/back")], true),
            (&[("y", "real/../../outside")], true),
            (&[("d", "../outside")], true),
            (&[("sub/deep/d", "../../../outside")], true),
            (&[("up", "..")], true),
            (&[("l1", "l2"), ("l2", "l1")], true),
            (&[("d2", "real"), ("z", "d2/../../outside")], true),
            (&[("dd", "real"), ("self", ".")], false),
        ];
        for (i, (links, refused)) in cases.iter().enumerate() {
            let t = scratch(&format!("links-shape-{i}"));
            let root = t.join("root");
            std::fs::create_dir_all(root.join("real")).unwrap();
            std::fs::create_dir_all(root.join("sub/deep")).unwrap();
            std::fs::create_dir_all(t.join("outside")).unwrap();
            symlink("../root/real", t.join("outside/back")).unwrap();
            let root = std::fs::canonicalize(&root).unwrap();
            for (path, text) in *links {
                symlink(text, root.join(path)).unwrap();
            }
            let copy = t.join("deep/er/copy");
            let got = copy_workspace(&root, &copy);
            if *refused {
                let e = got.unwrap_err();
                assert_eq!(e.code, "Z0214", "case {i}: {e:?}");
            } else {
                got.unwrap_or_else(|e| panic!("case {i}: {e:?}"));
            }
            assert_eq!(std::fs::read_dir(t.join("outside")).unwrap().count(), 1);
            std::fs::remove_dir_all(&t).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_nested_link_that_climbs_past_the_root_and_returns_is_refused() {
        use std::os::unix::fs::symlink;
        let t = scratch("links-clamp-deep");
        let root = t.join("root");
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::fs::create_dir_all(root.join("sub/deep")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let down = root.to_string_lossy().trim_start_matches('/').to_string();
        let text = format!("{}{down}/real", "../".repeat(40));
        let link = root.join("sub/deep/art");
        symlink(&text, &link).unwrap();
        let copy = t.join("deep/er/copy");
        let e = copy_workspace(&root, &copy).unwrap_err();
        assert_eq!(e.code, "Z0214");
        assert!(e.message.starts_with(&link.display().to_string()), "{e:?}");
        std::fs::remove_dir_all(&t).unwrap();
    }
}
