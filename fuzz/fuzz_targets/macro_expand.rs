//! The `#[contract]` macro's parser and expander, compiled as ordinary
//! modules. Two input modes feed them.
//!
//! `Mutated` edits the tokens of the repository's own contracts. It
//! checks that nothing panics and that every accepted module expands to
//! tokens that parse as Rust.
//!
//! `Built` renders a small module from generated entries that are
//! valid Rust, then compares the parser with an oracle in both
//! directions: the parser accepts exactly when the oracle does, and
//! refuses with exactly the oracle's error codes. The oracle covers
//! namespace 0, duplicate namespaces, duplicate storage names and
//! reserved names.
//!
//! The `seed-*` files in `fuzz/corpus/macro_expand` are `Built` inputs,
//! one per rule. Each is `00 00 00 80` (the `Built` variant), then a
//! `01` flag byte before each entry byte. They start every run on an
//! input that reaches its rule, so a parser that breaks the rule fails
//! at once and not after a random search.
//!
//! An accepted model has distinct selectors for distinct names,
//! distinct namespaces in 0x01..=0xff, error codes in 1..=i32::MAX,
//! and no method or item named `run` or `__zeno*`.
#![no_main]
use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use std::collections::BTreeSet;
use std::fmt::Write;

#[path = "../../crates/zeno-contract-macros/src/expand.rs"]
#[allow(dead_code)]
mod expand;
#[path = "../../crates/zeno-contract-macros/src/parse.rs"]
#[allow(dead_code)]
mod parse;

const SEEDS: [&str; 4] = [
    include_str!("../../examples/vault/src/lib.rs"),
    include_str!("../../examples/counter/src/lib.rs"),
    include_str!("../../tests/vault-shape/src/lib.rs"),
    include_str!("../../templates/contract/src/lib.rs"),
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

const NAMES: [&str; 6] = ["a", "A", "b", "run", "r#run", "__zeno_a"];

/// A generated entry takes its namespace from this short list, so two
/// entries often share one.
const NAMESPACES: [u8; 4] = [0x00, 0x01, 0x02, 0xff];

#[derive(Arbitrary, Debug)]
enum Input {
    /// Token edits (`mutate`'s triples) of `SEEDS[seed % 4]`.
    Mutated { seed: u8, edits: Vec<u8> },
    /// A module of at most 8 generated entries, one byte each. A byte
    /// holds the entry's kind, namespace and name, so random bytes
    /// often give two entries the same namespace or the same name.
    Built(Vec<u8>),
}

#[derive(Debug)]
enum Entry {
    Storage { ns: u8, name: u8, map: bool },
    Method { name: u8 },
    Plain { kind: u8, name: u8 },
}

impl Entry {
    /// Bits 6 and 7 pick the kind, bits 2 to 4 the name, bits 0 and 1
    /// the namespace (or the plain item's kind).
    fn from_byte(b: u8) -> Self {
        let name = (b >> 2) & 7;
        match b >> 6 {
            0 | 1 => Entry::Storage {
                ns: b & 3,
                name,
                map: b >> 6 == 1,
            },
            2 => Entry::Method { name },
            _ => Entry::Plain { kind: b & 3, name },
        }
    }
}

/// The mutated seed. Each line break is a token of its own, so a `//`
/// comment still ends at its line.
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

/// The invariants of an accepted model, and the expansion parsing as
/// Rust.
fn check_model(model: &parse::Model) {
    use syn::ext::IdentExt;
    if let Some((_, items)) = &model.module.content {
        for id in items.iter().filter_map(parse::item_ident) {
            let name = id.unraw().to_string();
            assert!(
                name != "run" && !name.starts_with("__zeno"),
                "reserved item name accepted: {name}"
            );
        }
    }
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
    let out = expand::expand(model);
    if let Err(e) = syn::parse2::<syn::File>(out.clone()) {
        panic!("expansion does not parse: {e}\n{out}");
    }
}

fn run_mutated(seed: u8, edits: &[u8]) {
    let seed = SEEDS[usize::from(seed) % SEEDS.len()].replace("{{name}}", "demo");
    let src = mutate(&seed, edits);
    let Ok(file) = syn::parse_str::<syn::File>(&src) else {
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
        if let Ok(model) = parse::parse(m) {
            check_model(&model);
        }
    }
}

fn run_built(bytes: &[u8]) {
    let entries: Vec<Entry> = bytes.iter().take(8).map(|b| Entry::from_byte(*b)).collect();
    let name = |n: u8| NAMES[usize::from(n) % NAMES.len()];
    let space = |n: u8| NAMESPACES[usize::from(n) % NAMESPACES.len()];
    let mut src = String::from("mod demo { use zeno_contract::prelude::*;\n");
    for entry in &entries {
        match entry {
            Entry::Storage {
                ns,
                name: n,
                map: false,
            } => {
                writeln!(
                    src,
                    "#[storage(0x{:02x})] const {}: Item<u64> = Item::new();",
                    space(*ns),
                    name(*n)
                )
            }
            Entry::Storage {
                ns,
                name: n,
                map: true,
            } => writeln!(
                src,
                "#[storage(0x{:02x}, key(k))] const {}: Map<u64, u64> = Map::new();",
                space(*ns),
                name(*n)
            ),
            Entry::Method { name: n } => {
                writeln!(src, "#[method] pub fn {}(ctx: &Ctx) {{}}", name(*n))
            }
            Entry::Plain { kind, name: n } => match kind % 3 {
                0 => writeln!(src, "fn {}() {{}}", name(*n)),
                1 => writeln!(src, "struct {};", name(*n)),
                _ => writeln!(src, "const {}: u8 = 0;", name(*n)),
            },
        }
        .expect("writing to a String");
    }
    src.push_str("}\n");
    let module: syn::ItemMod = syn::parse_str(&src).expect("the generated module is Rust");

    // The codes the parser must raise. Namespace 0 entries are dropped
    // before the duplicate checks, so they take no part in those.
    let mut expected: BTreeSet<&str> = BTreeSet::new();
    let mut seen: Vec<(u8, &str)> = Vec::new();
    for entry in &entries {
        let (Entry::Storage { name: n, .. }
        | Entry::Method { name: n }
        | Entry::Plain { name: n, .. }) = entry;
        let n = name(*n);
        if n == "run" || n == "r#run" || n.starts_with("__zeno") {
            expected.insert("Z0103");
        }
        if let Entry::Storage { ns, .. } = entry {
            let ns = space(*ns);
            if ns == 0 {
                expected.insert("Z0116");
                continue;
            }
            if seen
                .iter()
                .any(|(o_ns, o)| *o_ns == ns || (*o != n && o.to_lowercase() == n.to_lowercase()))
            {
                expected.insert("Z0117");
            }
            seen.push((ns, n));
        }
    }

    let result = parse::parse(module);
    let actual: BTreeSet<String> = match &result {
        Ok(_) => BTreeSet::new(),
        Err(e) => e
            .clone()
            .into_iter()
            .map(|e| {
                e.to_string()
                    .split(':')
                    .next()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect(),
    };
    let expected: BTreeSet<String> = expected.into_iter().map(str::to_string).collect();
    assert_eq!(actual, expected, "refusal codes differ\n{src}");

    if let Ok(model) = result {
        let storage = entries
            .iter()
            .filter(|e| matches!(e, Entry::Storage { .. }))
            .count();
        let methods = entries
            .iter()
            .filter(|e| matches!(e, Entry::Method { .. }))
            .count();
        assert_eq!(
            model.storage.len(),
            storage,
            "accepted entries dropped\n{src}"
        );
        assert_eq!(
            model.methods.len(),
            methods,
            "accepted entries dropped\n{src}"
        );
        check_model(&model);
    }
}

fuzz_target!(|input: Input| match input {
    Input::Mutated { seed, edits } => run_mutated(seed, &edits),
    Input::Built(bytes) => run_built(&bytes),
});
