//! Two storage constants with one identifier under exclusive `cfg`s
//! compile, and the interface lists the one that survives.

use zeno_contract::prelude::*;

#[contract]
mod probe {
    use super::*;

    #[cfg(not(any()))]
    #[storage(0x01)]
    const BALANCES: Item<u64> = Item::new();

    #[cfg(any())]
    #[storage(0x02)]
    const BALANCES: Item<u32> = Item::new();
}

#[test]
fn one_name_under_exclusive_cfgs_compiles() {
    let json = probe::__zeno_interface().to_json(&"0".repeat(64));
    assert_eq!(json.matches("\"kind\": \"item\"").count(), 1, "{json}");
    assert!(json.contains("\"name\": \"balances\""), "{json}");
    assert!(json.contains("\"namespace\": \"0x01\""), "{json}");
    assert!(!json.contains("\"namespace\": \"0x02\""), "{json}");
}
