//! Builds a scaffold whose interface differs between the native and
//! the wasm compilation, and checks that the interface file follows
//! the wasm build. It needs a zeno-exec binary and the wasm toolchain:
//! the test checks nothing unless `ZENO_EXEC` is set, and fails instead
//! when `ZENO_REQUIRE_WASM_TESTS` is 1.

use std::process::Command;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");

const LIB: &str = r#"#![no_std]

use zeno_contract::prelude::*;

#[cfg(target_arch = "wasm32")]
type Amount = u32;
#[cfg(not(target_arch = "wasm32"))]
type Amount = u64;

#[contract]
pub mod demo {
    use super::*;

    #[method]
    pub fn put(_ctx: &mut Ctx, _amount: Amount) {}

    #[cfg(test)]
    #[method]
    pub fn phantom(_ctx: &mut Ctx) {}
}
"#;

#[test]
fn the_interface_file_describes_the_wasm_build() {
    if std::env::var_os("ZENO_EXEC").is_none_or(|v| v.is_empty()) {
        assert_ne!(
            std::env::var("ZENO_REQUIRE_WASM_TESTS").as_deref(),
            Ok("1"),
            "ZENO_EXEC is not set"
        );
        return;
    }
    let root = std::fs::canonicalize(ROOT).unwrap();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let work = std::env::temp_dir().join(format!(
        "cargo-zeno-interface-{}-{nanos}",
        std::process::id()
    ));
    // Exclusive creation with mode 0700 fails if the path exists.
    std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
        .create(&work)
        .unwrap();

    let out = Command::new(env!("CARGO_BIN_EXE_cargo-zeno"))
        .args(["new", "demo", "--sdk-path"])
        .arg(&root)
        .current_dir(&work)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "new failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let demo = work.join("demo");
    std::fs::write(demo.join("src/lib.rs"), LIB).unwrap();
    // The scaffold's tests module no longer matches the contract.
    let _ = std::fs::remove_file(demo.join("src/tests.rs"));

    let out = Command::new(env!("CARGO_BIN_EXE_cargo-zeno"))
        .arg("build")
        .current_dir(&demo)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let read = |name: &str| -> serde_json::Value {
        let text = std::fs::read_to_string(demo.join("artifacts").join(name)).unwrap();
        serde_json::from_str(&text).unwrap()
    };
    let interface = read("demo.interface.json");
    let methods = interface["methods"].as_array().unwrap();
    assert_eq!(methods.len(), 1, "{interface}");
    assert_eq!(methods[0]["name"], "put");
    assert_eq!(methods[0]["inputs"][0]["type"], "u32", "{interface}");
    assert_eq!(
        interface["code_hash"],
        read("demo.hashes.json")["code_hash"]
    );

    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn the_section_name_matches_the_macro() {
    let expand = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../zeno-contract-macros/src/expand.rs"
    ))
    .unwrap();
    let literal = format!(
        "link_section = \"{}\"",
        zeno_contract::__private::INTERFACE_SECTION
    );
    assert!(expand.contains(&literal), "{literal} is not in expand.rs");
}
