//! The attribute macros of `zeno-contract`. `#[contract]` reads a
//! module and generates the exported `run` function, the interface
//! description and the checks around them.

mod expand;
mod parse;

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::ToTokens;

/// Turns an inline module of `#[method]`, `#[on_deposit]`,
/// `#[contract_error]`, `#[event]` and `#[storage]` items into a Zeno
/// contract.
#[proc_macro_attribute]
pub fn contract(attr: TokenStream, item: TokenStream) -> TokenStream {
    let item = TokenStream2::from(item);
    let attr = TokenStream2::from(attr);
    let result = match syn::parse2::<syn::Item>(item.clone()) {
        Ok(syn::Item::Mod(module)) if attr.is_empty() && module.content.is_some() => {
            parse::parse(module).map(|model| expand::expand(&model))
        }
        _ => Err(parse::error(
            "Z0102",
            &item,
            "`#[contract]` applies only to an inline `mod name { ... }` and takes no arguments",
            "write `#[contract] mod name { use super::*; ... }`",
        )),
    };
    match result {
        Ok(tokens) => tokens.into(),
        Err(e) => {
            // The input item is dropped so its helper attributes do not
            // add more errors.
            e.to_compile_error().into()
        }
    }
}

/// The helper attributes only mean something inside a `#[contract]`
/// module, which removes them before they run.
fn outside(item: TokenStream) -> TokenStream {
    let item = TokenStream2::from(item);
    let error = parse::error(
        "Z0101",
        &item,
        "this attribute works only inside a `#[contract]` module",
        "move the item into the module",
    );
    let mut out = error.to_compile_error();
    item.to_tokens(&mut out);
    out.into()
}

/// Marks a free function as a dispatched method. Arguments:
/// `#[method]`, `#[method(payable)]`, `#[method(returns(a, b))]` and
/// `#[method(payable, returns(a))]`. `returns` names the outputs.
#[proc_macro_attribute]
pub fn method(_attr: TokenStream, item: TokenStream) -> TokenStream {
    outside(item)
}

/// Marks the function that handles an empty payload.
#[proc_macro_attribute]
pub fn on_deposit(_attr: TokenStream, item: TokenStream) -> TokenStream {
    outside(item)
}

/// Marks the enum of the contract's own abort codes.
#[proc_macro_attribute]
pub fn contract_error(_attr: TokenStream, item: TokenStream) -> TokenStream {
    outside(item)
}

/// Marks a struct as an event.
#[proc_macro_attribute]
pub fn event(_attr: TokenStream, item: TokenStream) -> TokenStream {
    outside(item)
}

/// Gives an `Item` or `Map` constant its storage namespace. Arguments:
/// `#[storage(0xNN)]` for an `Item` and `#[storage(0xNN, key(a, b))]`
/// for a `Map`, with one key name per key field.
#[proc_macro_attribute]
pub fn storage(_attr: TokenStream, item: TokenStream) -> TokenStream {
    outside(item)
}

/// The parser and expander on token-level mutations of the repository's
/// own contracts, driven by a fixed-seed generator.
#[cfg(test)]
mod properties {
    use crate::{expand, parse};

    const SEEDS: [&str; 4] = [
        include_str!("../../../examples/vault/src/lib.rs"),
        include_str!("../../../examples/counter/src/lib.rs"),
        include_str!("../../../tests/vault-shape/src/lib.rs"),
        include_str!("../../../templates/contract/src/lib.rs"),
    ];

    const DICT: [&str; 40] = [
        "#[method]",
        "#[method(payable)]",
        "#[method(returns(a, b))]",
        "#[on_deposit]",
        "#[event]",
        "#[indexed]",
        "#[storage(0x01)]",
        "#[storage(0xff, key(a, b))]",
        "#[storage(0x00)]",
        "#[contract_error]",
        "#[cfg(test)]",
        "#[cfg(not(test))]",
        "r#type",
        "r#run",
        "run",
        "__zeno_ctx",
        "&mut Ctx",
        "&Ctx",
        "ctx: &Ctx,",
        "Result<u64, Error>",
        "Result<(), Error>",
        "u128",
        "&str",
        "&[u8]",
        "U256",
        "AssetId",
        "(u8, u8, u8, u8, u8)",
        "Map<(Caller, AssetId), U256>",
        "Item<u64>",
        "= 0",
        "= -1",
        "= 2147483647",
        "= 2147483648",
        "self,",
        "async",
        "unsafe",
        "extern \"C\"",
        "<T>",
        "'a",
        ",",
    ];

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn byte(&mut self) -> u8 {
            (self.next() >> 32) as u8
        }
    }

    /// The mutated seed. Each line break is a token of its own, so a
    /// `//` comment still ends at its line.
    fn mutate(seed: &str, data: &[u8]) -> String {
        let mut toks: Vec<String> = Vec::new();
        for line in seed.lines() {
            toks.extend(line.split_whitespace().map(str::to_string));
            toks.push("\n".to_string());
        }
        let mut i = 0;
        while i + 2 < data.len() && !toks.is_empty() {
            let at = (usize::from(data[i + 1]) << 8 | usize::from(data[i + 2])) % toks.len();
            match data[i] % 4 {
                0 => {
                    toks.remove(at);
                }
                1 => {
                    let t = toks[at].clone();
                    toks.insert(at, t);
                }
                2 => toks.insert(at, DICT[usize::from(data[i + 1]) % DICT.len()].to_string()),
                _ => {
                    let j = usize::from(data[i + 2]) % toks.len();
                    toks.swap(at, j);
                }
            }
            i += 3;
        }
        toks.join(" ")
    }

    fn check(src: &str) {
        let Ok(file) = syn::parse_str::<syn::File>(src) else {
            return;
        };
        for item in file.items {
            let syn::Item::Mod(mut m) = item else {
                continue;
            };
            let before = m.attrs.len();
            m.attrs.retain(|a| !a.path().is_ident("contract"));
            if m.attrs.len() == before || m.content.is_none() {
                continue;
            }
            let Ok(model) = parse::parse(m) else {
                continue;
            };
            for (i, a) in model.methods.iter().enumerate() {
                assert!(
                    a.name != "run" && !a.name.starts_with("__zeno"),
                    "reserved method name accepted: {}",
                    a.name
                );
                for b in &model.methods[..i] {
                    assert!(
                        a.selector != b.selector || a.name == b.name,
                        "selector collision accepted"
                    );
                }
            }
            for (i, a) in model.storage.iter().enumerate() {
                assert!(a.namespace != 0);
                for b in &model.storage[..i] {
                    assert!(b.namespace != a.namespace, "duplicate namespace accepted");
                    assert!(
                        b.ident == a.ident || b.name != a.name,
                        "duplicate storage name accepted"
                    );
                }
            }
            if let Some(err) = &model.error {
                assert!(
                    err.variants.iter().all(|v| v.code >= 1),
                    "error code < 1 accepted"
                );
            }
            let out = expand::expand(&model);
            if let Err(e) = syn::parse2::<syn::File>(out.clone()) {
                panic!("expansion does not parse: {e}\n{out}");
            }
        }
    }

    /// The error text of `parse` for the module `src`, or `None` when
    /// it parses.
    fn refusal(src: &str) -> Option<String> {
        let mut m: syn::ItemMod = syn::parse_str(src).expect("the test module is Rust");
        m.attrs.retain(|a| !a.path().is_ident("contract"));
        parse::parse(m).err().map(|e| e.to_string())
    }

    #[test]
    fn names_reserved_for_generated_code_are_refused() {
        let module =
            |name: &str| format!("mod m {{ #[method] pub fn {name}(ctx: &mut Ctx) {{}} }}");
        assert_eq!(refusal(&module("ping")), None);
        for name in ["run", "__zeno_ctx"] {
            let e = refusal(&module(name)).expect(name);
            assert!(e.starts_with("Z0103: "), "{e}");
            assert!(e.contains("reserved for generated code"), "{e}");
        }
    }

    #[test]
    fn mutated_contracts_expand_to_valid_rust() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        for case in 0..1000usize {
            let ops = 1 + (rng.next() % 3) as usize;
            let data: Vec<u8> = (0..3 * ops).map(|_| rng.byte()).collect();
            let seed = SEEDS[case % SEEDS.len()].replace("{{name}}", "demo");
            check(&mutate(&seed, &data));
        }
    }
}
