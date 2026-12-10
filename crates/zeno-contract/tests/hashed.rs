//! A map is listed as hashed in the interface exactly when its key
//! fields sum to more than 30 bytes.
//!
//! `fixtures/key-boundary.interface.json` holds the module's interface
//! file with a zero `code_hash`, regenerated and compared by
//! `the_interface_matches_the_fixture`. `ZENO_WRITE_KEY_BOUNDARY=1`
//! rewrites it.

use std::path::PathBuf;

use zeno_contract::prelude::*;

#[contract]
mod probe {
    use super::*;

    #[storage(0x01, key(a, b, c))]
    const KEY_29: Map<(L1Address, u64, u8), u8> = Map::new();

    #[storage(0x02, key(a, b, c))]
    const KEY_30: Map<(L1Address, u64, u16), u8> = Map::new();

    #[storage(0x03, key(a, b, c, d))]
    const KEY_31: Map<(L1Address, u64, u16, u8), u8> = Map::new();

    #[storage(0x04, key(a, b))]
    const KEY_32: Map<(u128, u128), u8> = Map::new();

    #[method]
    pub fn touch(_ctx: &mut Ctx) {}
}

/// The `hashed` value of the storage entry named `name`.
fn hashed(json: &str, name: &str) -> bool {
    let at = json
        .find(&format!("\"name\": \"{name}\""))
        .unwrap_or_else(|| panic!("no storage entry {name}"));
    let rest = &json[at..];
    let at = rest.find("\"hashed\": ").unwrap() + "\"hashed\": ".len();
    rest[at..].starts_with("true")
}

#[test]
fn keys_over_30_bytes_are_listed_as_hashed() {
    let json = probe::__zeno_interface().to_json(&"0".repeat(64));
    assert!(!hashed(&json, "key_29"), "29 key bytes:\n{json}");
    assert!(!hashed(&json, "key_30"), "30 key bytes:\n{json}");
    assert!(hashed(&json, "key_31"), "31 key bytes:\n{json}");
    assert!(hashed(&json, "key_32"), "32 key bytes:\n{json}");
}

#[test]
fn the_interface_matches_the_fixture() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/key-boundary.interface.json");
    let text = probe::__zeno_interface().to_json(&"0".repeat(64));
    if std::env::var_os("ZENO_WRITE_KEY_BOUNDARY").is_some_and(|v| v == "1") {
        std::fs::write(&path, &text).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    if committed != text {
        let mut want = text.lines();
        let mut have = committed.lines();
        let mut n = 1;
        loop {
            let (w, h) = (want.next(), have.next());
            if w.is_none() && h.is_none() {
                panic!(
                    "{} differs from the generated text only in line endings or the final newline\nrun with ZENO_WRITE_KEY_BOUNDARY=1 to rewrite it",
                    path.display()
                );
            }
            if w != h {
                panic!(
                    "{} differs at line {n}\nfixture:   {}\ngenerated: {}\nrun with ZENO_WRITE_KEY_BOUNDARY=1 to rewrite it",
                    path.display(),
                    h.unwrap_or("(end of file)"),
                    w.unwrap_or("(end of file)")
                );
            }
            n += 1;
        }
    }
}
