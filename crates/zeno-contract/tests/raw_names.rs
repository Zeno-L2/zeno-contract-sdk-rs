//! A raw identifier is listed in the interface without its `r#`.

use zeno_contract::Event;
use zeno_contract::prelude::*;

#[contract]
mod probe {
    #![allow(non_camel_case_types, non_upper_case_globals)]
    use super::*;

    #[contract_error]
    pub enum Error {
        /// The type is not known.
        r#BadType { r#type: u8 } = 1,
    }

    #[event]
    pub struct r#final {
        #[indexed]
        pub r#ref: Hash32,
        pub r#type: u8,
    }

    #[storage(0x01, key(r#type))]
    const r#static: Map<u8, u64> = Map::new();

    #[method(returns(r#type))]
    pub fn r#match(_ctx: &mut Ctx, r#type: u8) -> u8 {
        r#type
    }

    #[on_deposit]
    pub fn r#move(_ctx: &mut Ctx) {}
}

#[test]
fn raw_identifiers_are_listed_without_their_prefix() {
    let interface = probe::__zeno_interface();
    assert_eq!(interface.check(), Ok(()));
    let json = interface.to_json(&"0".repeat(64));
    assert!(!json.contains("r#"), "{json}");
    // `type` names an input, an output, an event field, an error field
    // and a key field.
    for (name, count) in [
        ("type", 5),
        ("ref", 1),
        ("match", 1),
        ("move", 1),
        ("final", 1),
        ("BadType", 1),
        ("static", 1),
    ] {
        let listed = json.matches(&format!("\"name\": \"{name}\"")).count();
        assert_eq!(listed, count, "{name}:\n{json}");
    }
    let topic: String = probe::r#final::TOPIC
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert!(json.contains(&format!("\"topic\": \"{topic}\"")), "{json}");
}
