//! The interface file builder and the decoder of the interface records
//! the `#[contract]` macro embeds. It runs on the host only.

use std::string::{String, ToString};
use std::vec::Vec;
use std::{format, vec};

use crate::storage::MAX_UNHASHED;
use sha3::{Digest, Sha3_256};

/// A named, typed field of a method, event, error or key.
pub struct Field {
    pub name: &'static str,
    pub ty: &'static str,
}

struct Method {
    name: &'static str,
    selector: [u8; 4],
    payable: bool,
    readonly: bool,
    inputs: Vec<(&'static str, &'static str)>,
    outputs: Vec<(&'static str, &'static str)>,
    description: Option<&'static str>,
}

struct EventDef {
    name: &'static str,
    topic: [u8; 32],
    fields: Vec<(&'static str, &'static str, bool)>,
    description: Option<&'static str>,
}

struct ErrorDef {
    code: i32,
    name: &'static str,
    fields: Vec<(&'static str, &'static str)>,
    description: &'static str,
}

struct StorageDef {
    name: &'static str,
    map: bool,
    namespace: u8,
    key: Vec<(&'static str, &'static str)>,
    hashed: bool,
    value: &'static str,
    description: Option<&'static str>,
}

/// The contract's interface, in declaration order.
#[derive(Default)]
pub struct Interface {
    methods: Vec<Method>,
    on_deposit: Option<&'static str>,
    events: Vec<EventDef>,
    errors: Vec<ErrorDef>,
    storage: Vec<StorageDef>,
    last_ordinal: Option<u32>,
    /// Records of kinds m, d, e, r, i and k added.
    records: u32,
    /// The value of the count record.
    record_count: Option<u32>,
}

/// The custom section that carries the interface records, version 1.
pub const INTERFACE_SECTION: &str = "zeno.interface.v1";

fn pairs(fields: &[Field]) -> Vec<(&'static str, &'static str)> {
    fields.iter().map(|f| (f.name, f.ty)).collect()
}

impl Interface {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn method(
        &mut self,
        name: &'static str,
        selector: [u8; 4],
        payable: bool,
        readonly: bool,
        inputs: &[Field],
        outputs: &[Field],
        description: Option<&'static str>,
    ) {
        self.methods.push(Method {
            name,
            selector,
            payable,
            readonly,
            inputs: pairs(inputs),
            outputs: pairs(outputs),
            description,
        });
    }

    pub fn on_deposit(&mut self, name: &'static str) {
        self.on_deposit = Some(name);
    }

    pub fn event(
        &mut self,
        name: &'static str,
        topic: [u8; 32],
        fields: &[(Field, bool)],
        description: Option<&'static str>,
    ) {
        self.events.push(EventDef {
            name,
            topic,
            fields: fields
                .iter()
                .map(|(f, indexed)| (f.name, f.ty, *indexed))
                .collect(),
            description,
        });
    }

    pub fn error(
        &mut self,
        code: i32,
        name: &'static str,
        fields: &[Field],
        description: &'static str,
    ) {
        self.errors.push(ErrorDef {
            code,
            name,
            fields: pairs(fields),
            description,
        });
    }

    pub fn item(
        &mut self,
        name: &'static str,
        namespace: u8,
        value: &'static str,
        description: Option<&'static str>,
    ) {
        self.storage.push(StorageDef {
            name,
            map: false,
            namespace,
            key: Vec::new(),
            hashed: false,
            value,
            description,
        });
    }

    pub fn map(
        &mut self,
        name: &'static str,
        namespace: u8,
        key: &[Field],
        hashed: bool,
        value: &'static str,
        description: Option<&'static str>,
    ) {
        self.storage.push(StorageDef {
            name,
            map: true,
            namespace,
            key: pairs(key),
            hashed,
            value,
            description,
        });
    }

    /// Checks that selectors, codes, namespaces and event names are
    /// distinct and that every type is one the interface format allows.
    /// It also checks that:
    /// - each selector is the first 4 bytes of the SHA3-256 of its
    ///   method name, and each topic the SHA3-256 of its event name;
    /// - error codes are at least 1;
    /// - an event indexes at most 3 fields, each a `hash`, `assetId`,
    ///   `bytes32` or `u256`;
    /// - no namespace is 0, no storage name repeats, and a map has a
    ///   key field;
    /// - storage keys and values are fixed-width, and `hashed` is true
    ///   exactly for a map key wider than `MAX_UNHASHED` bytes;
    /// - no field list repeats a field name.
    pub fn check(&self) -> Result<(), String> {
        for (i, m) in self.methods.iter().enumerate() {
            if self.methods[..i].iter().any(|o| o.selector == m.selector) {
                return Err(format!(
                    "Z0108: duplicate selector {} on method `{}`\nfix: rename one method",
                    hex(&m.selector),
                    m.name
                ));
            }
        }
        for (i, e) in self.errors.iter().enumerate() {
            if self.errors[..i].iter().any(|o| o.code == e.code) {
                return Err(format!(
                    "Z0110: duplicate error code {} on `{}`\nfix: give each variant its own code",
                    e.code, e.name
                ));
            }
        }
        for (i, s) in self.storage.iter().enumerate() {
            if self.storage[..i].iter().any(|o| o.namespace == s.namespace) {
                return Err(format!(
                    "Z0117: duplicate namespace 0x{:02x} on `{}`\nfix: give each entry its own namespace",
                    s.namespace, s.name
                ));
            }
        }
        for (i, e) in self.events.iter().enumerate() {
            if self.events[..i].iter().any(|o| o.name == e.name) {
                return Err(format!(
                    "Z0115: duplicate event name `{}`\nfix: use a unique event name",
                    e.name
                ));
            }
        }
        let mut types: Vec<(&str, &str)> = Vec::new();
        for m in &self.methods {
            types.extend(m.inputs.iter().chain(&m.outputs).map(|(_, t)| (m.name, *t)));
        }
        for e in &self.events {
            types.extend(e.fields.iter().map(|(_, t, _)| (e.name, *t)));
        }
        for e in &self.errors {
            types.extend(e.fields.iter().map(|(_, t)| (e.name, *t)));
        }
        for s in &self.storage {
            types.extend(s.key.iter().map(|(_, t)| (s.name, *t)));
            types.push((s.name, s.value));
        }
        for (owner, ty) in types {
            if !known_type(ty) {
                return Err(format!(
                    "Z0122: unknown type `{ty}` on `{owner}`\nfix: use a type from the supported list"
                ));
            }
        }
        self.check_names_and_widths()
    }

    fn check_names_and_widths(&self) -> Result<(), String> {
        for m in &self.methods {
            if m.selector[..] != Sha3_256::digest(m.name.as_bytes())[..4] {
                return Err(format!(
                    "method `{}` has selector {}, not the first 4 bytes of SHA3-256 of its name",
                    m.name,
                    hex(&m.selector)
                ));
            }
        }
        for e in &self.events {
            if e.topic[..] != Sha3_256::digest(e.name.as_bytes())[..] {
                return Err(format!(
                    "event `{}` has a topic that is not SHA3-256 of its name",
                    e.name
                ));
            }
        }
        for e in &self.errors {
            if e.code < 1 {
                return Err(format!(
                    "Z0109: error `{}` has code {}, below 1\nfix: give every variant `= n` with `n >= 1`",
                    e.name, e.code
                ));
            }
        }
        for e in &self.events {
            let indexed = e.fields.iter().filter(|(_, _, i)| *i).count();
            if indexed > 3 {
                return Err(format!(
                    "Z0113: event `{}` indexes {indexed} fields\nfix: index at most 3 fields",
                    e.name
                ));
            }
            for (field, ty, i) in &e.fields {
                if *i && !matches!(*ty, "hash" | "assetId" | "bytes32" | "u256") {
                    return Err(format!(
                        "Z0114: indexed field `{field}` of event `{}` has type `{ty}`\nfix: index only hash, assetId, bytes32 or u256 fields",
                        e.name
                    ));
                }
            }
        }
        for s in &self.storage {
            if s.namespace == 0 {
                return Err(format!(
                    "Z0116: storage `{}` has namespace 0x00\nfix: use a literal from `0x01` to `0xff`",
                    s.name
                ));
            }
        }
        for (i, s) in self.storage.iter().enumerate() {
            if self.storage[..i].iter().any(|o| o.name == s.name) {
                return Err(format!(
                    "Z0117: duplicate storage name `{}`\nfix: give each entry its own name",
                    s.name
                ));
            }
        }
        for s in &self.storage {
            if s.map && s.key.is_empty() {
                return Err(format!(
                    "Z0118: map `{}` has no key field\nfix: name one key field per tuple element",
                    s.name
                ));
            }
        }
        for s in &self.storage {
            for ty in s.key.iter().map(|(_, t)| *t).chain([s.value]) {
                if fixed_width(ty).is_none() {
                    return Err(format!(
                        "Z0122: storage `{}` uses `{ty}`, which is not fixed-width\nfix: storage values and keys take fixed-width types only",
                        s.name
                    ));
                }
            }
        }
        for s in &self.storage {
            let width: usize = s.key.iter().filter_map(|(_, t)| fixed_width(t)).sum();
            if s.hashed != (s.map && width > MAX_UNHASHED) {
                return Err(format!(
                    "storage `{}` has hashed {}, but its key is {width} bytes and keys above {MAX_UNHASHED} bytes are hashed",
                    s.name, s.hashed
                ));
            }
        }
        let mut lists: Vec<(String, Vec<&str>)> = Vec::new();
        for m in &self.methods {
            lists.push((
                format!("the inputs of method `{}`", m.name),
                m.inputs.iter().map(|(n, _)| *n).collect(),
            ));
            lists.push((
                format!("the outputs of method `{}`", m.name),
                m.outputs.iter().map(|(n, _)| *n).collect(),
            ));
        }
        for e in &self.events {
            lists.push((
                format!("event `{}`", e.name),
                e.fields.iter().map(|(n, _, _)| *n).collect(),
            ));
        }
        for e in &self.errors {
            lists.push((
                format!("error `{}`", e.name),
                e.fields.iter().map(|(n, _)| *n).collect(),
            ));
        }
        for s in &self.storage {
            lists.push((
                format!("the key of map `{}`", s.name),
                s.key.iter().map(|(n, _)| *n).collect(),
            ));
        }
        for (owner, names) in lists {
            for (i, n) in names.iter().enumerate() {
                if names[..i].contains(n) {
                    return Err(format!("{owner} has two fields named `{n}`"));
                }
            }
        }
        Ok(())
    }

    /// Renders the interface file for the module with `code_hash`.
    pub fn to_json(&self, code_hash: &str) -> String {
        let fields = |f: &[(&str, &str)]| {
            Json::Arr(
                f.iter()
                    .map(|(n, t)| Json::Obj(vec![("name", Json::str(n)), ("type", Json::str(t))]))
                    .collect(),
            )
        };
        let opt_description = |obj: &mut Vec<(&'static str, Json)>, d: Option<&str>| {
            if let Some(d) = d {
                obj.push(("description", Json::str(d)));
            }
        };

        let methods = self.methods.iter().map(|m| {
            let mut o = vec![
                ("name", Json::str(m.name)),
                ("selector", Json::Str(hex(&m.selector))),
                ("payable", Json::Bool(m.payable)),
                ("readonly", Json::Bool(m.readonly)),
                ("inputs", fields(&m.inputs)),
                ("outputs", fields(&m.outputs)),
            ];
            opt_description(&mut o, m.description);
            Json::Obj(o)
        });
        let on_deposit = match self.on_deposit {
            Some(name) => Json::Obj(vec![
                ("name", Json::str(name)),
                ("outputs", Json::Arr(Vec::new())),
            ]),
            None => Json::Null,
        };
        let events = self.events.iter().map(|e| {
            let event_fields = e
                .fields
                .iter()
                .map(|(n, t, indexed)| {
                    Json::Obj(vec![
                        ("name", Json::str(n)),
                        ("type", Json::str(t)),
                        ("indexed", Json::Bool(*indexed)),
                    ])
                })
                .collect();
            let mut o = vec![
                ("name", Json::str(e.name)),
                ("topic", Json::Str(hex(&e.topic))),
                ("fields", Json::Arr(event_fields)),
            ];
            opt_description(&mut o, e.description);
            Json::Obj(o)
        });
        let mut errors: Vec<Json> = self
            .errors
            .iter()
            .map(|e| error_json(e.code, e.name, fields(&e.fields), e.description))
            .collect();
        for (code, name, description) in SDK_ERRORS {
            if code == -3 && self.on_deposit.is_some() {
                continue;
            }
            errors.push(error_json(code, name, Json::Arr(Vec::new()), description));
        }
        let storage = self.storage.iter().map(|s| {
            let mut o = vec![
                ("name", Json::str(s.name)),
                ("kind", Json::str(if s.map { "map" } else { "item" })),
                ("namespace", Json::Str(format!("0x{:02x}", s.namespace))),
                ("key", fields(&s.key)),
                ("hashed", Json::Bool(s.hashed)),
                ("value", Json::str(s.value)),
            ];
            opt_description(&mut o, s.description);
            Json::Obj(o)
        });

        let doc = Json::Obj(vec![
            ("interface_version", Json::Int(1)),
            ("encoding", Json::str("zeno-selector-v1")),
            ("code_hash", Json::str(code_hash)),
            ("methods", Json::Arr(methods.collect())),
            ("on_deposit", on_deposit),
            ("events", Json::Arr(events.collect())),
            ("errors", Json::Arr(errors)),
            ("storage", Json::Arr(storage.collect())),
        ]);
        let mut out = String::new();
        doc.write(&mut out, 0);
        out.push('\n');
        out
    }
}

/// The SDK abort codes a module can raise, with their descriptions.
const SDK_ERRORS: [(i32, &str, &str); 8] = [
    (
        -1,
        "MalformedPayload",
        "a non-empty payload is shorter than a selector, or its arguments do not decode or do not fill the method's exact length",
    ),
    (
        -2,
        "UnknownSelector",
        "no method has the payload's selector",
    ),
    (
        -3,
        "NoDepositHandler",
        "an empty payload reached a contract with no deposit handler",
    ),
    (
        -4,
        "CapExceeded",
        "an item added to the effects would break a §25.1 cap, or does not fit the effects arena or the output buffer",
    ),
    (
        -5,
        "ClaimAboveDeposit",
        "claim_deposit(x) with x above the claimable amount",
    ),
    (-6, "StoredValueDecode", "a stored value fails to decode"),
    (-8, "Panic", "the module panicked"),
    (
        -9,
        "InvalidRecipient",
        "withdraw() to an L1 address that is not a user address",
    ),
];

fn error_json(code: i32, name: &str, fields: Json, description: &str) -> Json {
    Json::Obj(vec![
        ("code", Json::Int(i64::from(code))),
        ("name", Json::str(name)),
        ("fields", fields),
        ("description", Json::str(description)),
    ])
}

fn hex(b: &[u8]) -> String {
    let mut s = String::new();
    for x in b {
        s.push_str(&format!("{x:02x}"));
    }
    s
}

/// The encoded width of a fixed-width interface type, or `None` for
/// `bytes`, `string` and unknown names.
fn fixed_width(ty: &str) -> Option<usize> {
    match ty {
        "u8" | "i8" | "bool" => Some(1),
        "u16" | "i16" => Some(2),
        "u32" | "i32" => Some(4),
        "u64" | "i64" => Some(8),
        "u128" | "i128" => Some(16),
        "u256" | "hash" | "assetId" => Some(32),
        "l1Address" => Some(20),
        _ if known_type(ty) => ty.strip_prefix("bytes").and_then(|n| n.parse().ok()),
        _ => None,
    }
}

fn known_type(ty: &str) -> bool {
    match ty {
        "u8" | "u16" | "u32" | "u64" | "u128" | "u256" | "i8" | "i16" | "i32" | "i64" | "i128"
        | "bool" | "hash" | "assetId" | "l1Address" | "bytes" | "string" => true,
        _ => ty
            .strip_prefix("bytes")
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=32).contains(&n) && n.to_string() == ty["bytes".len()..]),
    }
}

enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(&'static str, Json)>),
}

impl Json {
    fn str(s: &str) -> Json {
        Json::Str(s.to_string())
    }

    fn write(&self, out: &mut String, depth: usize) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Json::Int(i) => out.push_str(&i.to_string()),
            Json::Str(s) => write_string(out, s),
            Json::Arr(items) if items.is_empty() => out.push_str("[]"),
            Json::Arr(items) => {
                out.push_str("[\n");
                for (i, item) in items.iter().enumerate() {
                    indent(out, depth + 1);
                    item.write(out, depth + 1);
                    out.push_str(if i + 1 < items.len() { ",\n" } else { "\n" });
                }
                indent(out, depth);
                out.push(']');
            }
            Json::Obj(members) => {
                out.push_str("{\n");
                for (i, (key, value)) in members.iter().enumerate() {
                    indent(out, depth + 1);
                    write_string(out, key);
                    out.push_str(": ");
                    value.write(out, depth + 1);
                    out.push_str(if i + 1 < members.len() { ",\n" } else { "\n" });
                }
                indent(out, depth);
                out.push('}');
            }
        }
    }
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

fn write_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Reads the parts of one record.
struct Parts {
    record: &'static [u8],
    pos: usize,
    ordinal: u32,
}

impl Parts {
    fn at(&self) -> String {
        format!("record {} at byte {}", self.ordinal, self.pos)
    }

    fn part(&mut self) -> Result<&'static [u8], String> {
        let record = self.record;
        let Some(head) = record.get(self.pos..self.pos + 4) else {
            return Err(format!("{}: a part is missing", self.at()));
        };
        let n = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let start = self.pos + 4;
        let Some(body) = start.checked_add(n).and_then(|e| record.get(start..e)) else {
            return Err(format!("{}: a part runs past the record", self.at()));
        };
        self.pos = start + n;
        Ok(body)
    }

    fn fixed<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let part = self.part()?;
        part.try_into()
            .map_err(|_| format!("{}: a part is not {N} bytes", self.at()))
    }

    fn flag(&mut self) -> Result<bool, String> {
        match self.fixed::<1>()?[0] {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(format!("{}: a flag is not 0 or 1", self.at())),
        }
    }

    fn count(&mut self) -> Result<usize, String> {
        Ok(u32::from_be_bytes(self.fixed::<4>()?) as usize)
    }

    fn str(&mut self) -> Result<&'static str, String> {
        let part = self.part()?;
        core::str::from_utf8(part).map_err(|_| format!("{}: a text part is not UTF-8", self.at()))
    }

    fn doc(&mut self) -> Result<Option<&'static str>, String> {
        if self.flag()? {
            self.str().map(Some)
        } else {
            Ok(None)
        }
    }

    fn fields(&mut self) -> Result<Vec<Field>, String> {
        let n = self.count()?;
        let mut out = Vec::new();
        for _ in 0..n {
            out.push(Field {
                name: self.str()?,
                ty: self.str()?,
            });
        }
        Ok(out)
    }

    fn finish(&self) -> Result<(), String> {
        if self.pos == self.record.len() {
            Ok(())
        } else {
            Err(format!("{}: an extra part follows", self.at()))
        }
    }
}

/// The ordinal of the record at the start of `bytes`, and its length.
fn record_head(bytes: &[u8], offset: usize) -> Result<(u32, usize), String> {
    let Some(head) = bytes.get(..4) else {
        return Err(format!("truncated record at byte {offset}"));
    };
    let rest = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
    let Some(total) = rest.checked_add(4).filter(|t| *t <= bytes.len()) else {
        return Err(format!("truncated record at byte {offset}"));
    };
    let ordinal = bytes
        .get(8..12)
        .filter(|_| bytes[4..8] == [0, 0, 0, 4])
        .ok_or_else(|| format!("record at byte {offset} has no ordinal"))?;
    Ok((
        u32::from_be_bytes([ordinal[0], ordinal[1], ordinal[2], ordinal[3]]),
        total,
    ))
}

impl Interface {
    /// Decodes one whole record, length prefix included, and adds its
    /// entry. Refuses a malformed record and an ordinal not above the
    /// last one added.
    pub fn add_record(&mut self, record: &'static [u8]) -> Result<(), String> {
        let (ordinal, total) = record_head(record, 0)?;
        if total != record.len() {
            return Err(format!(
                "record {ordinal}: the length prefix says {total} bytes, the record has {}",
                record.len()
            ));
        }
        if self.last_ordinal.is_some_and(|last| ordinal <= last) {
            return Err(format!(
                "record {ordinal}: the ordinal is not above the last"
            ));
        }
        let mut p = Parts {
            record,
            pos: 12,
            ordinal,
        };
        let [kind] = p.fixed::<1>()?;
        match kind {
            b'm' => {
                let name = p.str()?;
                let selector = p.fixed::<4>()?;
                let payable = p.flag()?;
                let readonly = p.flag()?;
                let inputs = p.fields()?;
                let outputs = p.fields()?;
                let doc = p.doc()?;
                p.finish()?;
                self.method(name, selector, payable, readonly, &inputs, &outputs, doc);
            }
            b'd' => {
                let name = p.str()?;
                p.finish()?;
                self.on_deposit(name);
            }
            b'e' => {
                let name = p.str()?;
                let topic = p.fixed::<32>()?;
                let n = p.count()?;
                let mut fields = Vec::new();
                for _ in 0..n {
                    let f = Field {
                        name: p.str()?,
                        ty: p.str()?,
                    };
                    fields.push((f, p.flag()?));
                }
                let doc = p.doc()?;
                p.finish()?;
                self.event(name, topic, &fields, doc);
            }
            b'r' => {
                let code = i32::from_be_bytes(p.fixed::<4>()?);
                let name = p.str()?;
                let fields = p.fields()?;
                let doc = p.str()?;
                p.finish()?;
                self.error(code, name, &fields, doc);
            }
            b'i' => {
                let name = p.str()?;
                let [namespace] = p.fixed::<1>()?;
                let value = p.str()?;
                let doc = p.doc()?;
                p.finish()?;
                self.item(name, namespace, value, doc);
            }
            b'k' => {
                let name = p.str()?;
                let [namespace] = p.fixed::<1>()?;
                let key = p.fields()?;
                let hashed = p.flag()?;
                let value = p.str()?;
                let doc = p.doc()?;
                p.finish()?;
                self.map(name, namespace, &key, hashed, value, doc);
            }
            b'n' => {
                let count = u32::from_be_bytes(p.fixed::<4>()?);
                p.finish()?;
                if self.record_count.is_some() {
                    return Err(format!("record {ordinal}: a second record count"));
                }
                self.record_count = Some(count);
                self.last_ordinal = Some(ordinal);
                return Ok(());
            }
            other => {
                return Err(format!("record {ordinal}: unknown kind {other:#04x}"));
            }
        }
        self.records += 1;
        self.last_ordinal = Some(ordinal);
        Ok(())
    }

    /// The number of records added, the count record excluded.
    pub fn entries(&self) -> u32 {
        self.records
    }

    /// Refuses an interface with no count record, or whose count
    /// differs from the number of other records added.
    pub fn verify_count(&self) -> Result<(), String> {
        match self.record_count {
            None => Err("the interface records carry no record count".to_string()),
            Some(n) if n != self.records => Err(format!(
                "the module carries {} interface records, but its record count says {n}",
                self.records
            )),
            Some(_) => Ok(()),
        }
    }

    /// Splits a section into records, orders them by ordinal and adds
    /// each one.
    pub fn from_section(section: &'static [u8]) -> Result<Interface, String> {
        let mut records = Vec::new();
        let mut at = 0;
        while at < section.len() {
            let (ordinal, total) = record_head(&section[at..], at)?;
            records.push((ordinal, &section[at..at + total]));
            at += total;
        }
        records.sort_by_key(|(ordinal, _)| *ordinal);
        let mut interface = Interface::new();
        for (_, record) in records {
            interface.add_record(record)?;
        }
        interface.verify_count().map(|()| interface)
    }
}

/// The body of the test `#[contract]` generates. It checks the
/// interface `build` returns.
pub fn interface_file_test(build: fn() -> Interface) {
    if let Err(message) = build().check() {
        panic!("{message}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WANT: &str = r#"{
  "interface_version": 1,
  "encoding": "zeno-selector-v1",
  "code_hash": "0000000000000000000000000000000000000000000000000000000000000000",
  "methods": [
    {
      "name": "send",
      "selector": "01020304",
      "payable": true,
      "readonly": false,
      "inputs": [
        {
          "name": "to",
          "type": "hash"
        }
      ],
      "outputs": [
        {
          "name": "ok",
          "type": "bool"
        }
      ],
      "description": "sends \"it\""
    }
  ],
  "on_deposit": null,
  "events": [
    {
      "name": "Sent",
      "topic": "abababababababababababababababababababababababababababababababab",
      "fields": [
        {
          "name": "to",
          "type": "hash",
          "indexed": true
        },
        {
          "name": "n",
          "type": "u64",
          "indexed": false
        }
      ]
    }
  ],
  "errors": [
    {
      "code": 1,
      "name": "Bad",
      "fields": [
        {
          "name": "x",
          "type": "u8"
        }
      ],
      "description": "it is bad"
    },
    {
      "code": -1,
      "name": "MalformedPayload",
      "fields": [],
      "description": "a non-empty payload is shorter than a selector, or its arguments do not decode or do not fill the method's exact length"
    },
    {
      "code": -2,
      "name": "UnknownSelector",
      "fields": [],
      "description": "no method has the payload's selector"
    },
    {
      "code": -3,
      "name": "NoDepositHandler",
      "fields": [],
      "description": "an empty payload reached a contract with no deposit handler"
    },
    {
      "code": -4,
      "name": "CapExceeded",
      "fields": [],
      "description": "an item added to the effects would break a §25.1 cap, or does not fit the effects arena or the output buffer"
    },
    {
      "code": -5,
      "name": "ClaimAboveDeposit",
      "fields": [],
      "description": "claim_deposit(x) with x above the claimable amount"
    },
    {
      "code": -6,
      "name": "StoredValueDecode",
      "fields": [],
      "description": "a stored value fails to decode"
    },
    {
      "code": -8,
      "name": "Panic",
      "fields": [],
      "description": "the module panicked"
    },
    {
      "code": -9,
      "name": "InvalidRecipient",
      "fields": [],
      "description": "withdraw() to an L1 address that is not a user address"
    }
  ],
  "storage": [
    {
      "name": "seen",
      "kind": "map",
      "namespace": "0x02",
      "key": [
        {
          "name": "who",
          "type": "hash"
        }
      ],
      "hashed": false,
      "value": "bool"
    }
  ]
}
"#;

    fn sample() -> Interface {
        let mut i = Interface::new();
        i.method(
            "send",
            [1, 2, 3, 4],
            true,
            false,
            &[Field {
                name: "to",
                ty: "hash",
            }],
            &[Field {
                name: "ok",
                ty: "bool",
            }],
            Some("sends \"it\""),
        );
        i.event(
            "Sent",
            [0xab; 32],
            &[
                (
                    Field {
                        name: "to",
                        ty: "hash",
                    },
                    true,
                ),
                (
                    Field {
                        name: "n",
                        ty: "u64",
                    },
                    false,
                ),
            ],
            None,
        );
        i.error(
            1,
            "Bad",
            &[Field {
                name: "x",
                ty: "u8",
            }],
            "it is bad",
        );
        i.map(
            "seen",
            0x02,
            &[Field {
                name: "who",
                ty: "hash",
            }],
            false,
            "bool",
            None,
        );
        i
    }

    #[test]
    fn strings_are_escaped() {
        let cases = [
            ("a\\b", r#""a\\b""#),
            ("\"", r#""\"""#),
            ("\n", r#""\n""#),
            ("\r", r#""\u000d""#),
            ("\t", r#""\t""#),
            ("\u{1}", r#""\u0001""#),
            ("é", "\"é\""),
            ("\u{2028}", "\"\u{2028}\""),
        ];
        for (input, want) in cases {
            let mut out = String::new();
            write_string(&mut out, input);
            assert_eq!(out, want, "{input:?}");
        }
    }

    #[test]
    fn fixed_widths_equal_the_codec_widths() {
        use crate::codec::{Codec, Fixed};
        use crate::types::{AssetId, Caller, Hash32, L1Address, U256};

        fn same<T: Fixed>() {
            let ty = <T as Codec<'static>>::ZENO_TYPE;
            assert_eq!(fixed_width(ty), Some(T::WIDTH), "{ty}");
        }
        same::<u8>();
        same::<i8>();
        same::<bool>();
        same::<u16>();
        same::<i16>();
        same::<u32>();
        same::<i32>();
        same::<u64>();
        same::<i64>();
        same::<u128>();
        same::<i128>();
        same::<U256>();
        same::<Hash32>();
        same::<Caller>();
        same::<AssetId>();
        same::<L1Address>();
        same::<[u8; 1]>();
        same::<[u8; 20]>();
        same::<[u8; 30]>();
        same::<[u8; 31]>();
        same::<[u8; 32]>();
    }

    #[test]
    fn json_text_is_exact() {
        let json = sample().to_json(&"0".repeat(64));
        assert_eq!(json, WANT);
    }

    fn field(name: &'static str, ty: &'static str) -> Field {
        Field { name, ty }
    }

    /// `sample()` with the real selector and topic, and `hashed` set
    /// for its 32-byte key.
    fn valid() -> Interface {
        let mut i = sample();
        i.methods[0].selector = Sha3_256::digest(b"send")[..4].try_into().unwrap();
        i.events[0].topic = Sha3_256::digest(b"Sent").into();
        i.storage[0].hashed = true;
        i
    }

    #[test]
    fn check_accepts_a_valid_interface() {
        assert_eq!(valid().check(), Ok(()));
    }

    #[test]
    fn check_refuses_each_added_rule() {
        type Edit = fn(&mut Interface);
        let cases: Vec<(&str, Edit, &str)> = vec![
            (
                "selector",
                |i| i.methods[0].selector = [1, 2, 3, 4],
                "method `send` has selector 01020304",
            ),
            (
                "topic",
                |i| i.events[0].topic = [0xab; 32],
                "event `Sent` has a topic",
            ),
            ("code", |i| i.errors[0].code = 0, "Z0109"),
            (
                "indexed count",
                |i| {
                    i.events[0].fields = ["a", "b", "c", "d"]
                        .into_iter()
                        .map(|n| (n, "hash", true))
                        .collect();
                },
                "Z0113",
            ),
            ("indexed type", |i| i.events[0].fields[1].2 = true, "Z0114"),
            ("namespace", |i| i.storage[0].namespace = 0, "Z0116"),
            (
                "storage name",
                |i| i.item("seen", 0x03, "u8", None),
                "Z0117: duplicate storage name",
            ),
            ("key field", |i| i.storage[0].key.clear(), "Z0118"),
            ("fixed width", |i| i.storage[0].value = "string", "Z0122"),
            (
                "hashed",
                |i| i.storage[0].hashed = false,
                "storage `seen` has hashed false",
            ),
            (
                "field name",
                |i| i.methods[0].inputs.push(("to", "hash")),
                "the inputs of method `send` has two fields named `to`",
            ),
        ];
        for (name, edit, want) in cases {
            let mut i = valid();
            edit(&mut i);
            let message = i.check().unwrap_err();
            assert!(message.starts_with(want), "{name}: {message}");
        }
    }

    #[test]
    fn check_refuses_repeated_codes_event_names_and_namespaces() {
        let mut i = valid();
        i.error(1, "Again", &[], "again");
        assert!(i.check().unwrap_err().starts_with("Z0110"));
        let mut i = valid();
        i.event("Sent", [0; 32], &[], None);
        assert!(i.check().unwrap_err().starts_with("Z0115"));
        let mut i = valid();
        i.item("other", 0x02, "u8", None);
        assert!(
            i.check()
                .unwrap_err()
                .starts_with("Z0117: duplicate namespace")
        );
    }

    #[test]
    fn asset_id_is_a_fixed_width_indexable_type() {
        let mut i = valid();
        i.events[0].fields[1] = ("asset", "assetId", true);
        i.map(
            "held",
            0x03,
            &[field("who", "hash"), field("asset", "assetId")],
            true,
            "assetId",
            None,
        );
        i.events[0].fields.push(("raw", "bytes32", true));
        assert_eq!(i.check(), Ok(()));
        for wrong in ["assetid", "AssetId", "assetId32"] {
            let mut i = valid();
            i.events[0].fields[1].1 = wrong;
            assert!(i.check().unwrap_err().starts_with("Z0122"), "{wrong}");
        }
    }

    #[test]
    fn hashed_follows_the_shared_limit() {
        let with_key = |key: &[Field], hashed: bool| {
            let mut i = valid();
            i.map("wide", 0x03, key, hashed, "u8", None);
            i.check()
        };
        assert_eq!(with_key(&[field("k", "bytes30")], false), Ok(()));
        assert!(with_key(&[field("k", "bytes30")], true).is_err());
        assert_eq!(with_key(&[field("k", "bytes31")], true), Ok(()));
        assert!(with_key(&[field("k", "bytes31")], false).is_err());
        assert_eq!(
            with_key(&[field("a", "u128"), field("b", "u128")], true),
            Ok(())
        );
    }

    #[test]
    fn check_rejects_a_duplicate_selector() {
        let mut i = sample();
        i.method("other", [1, 2, 3, 4], false, false, &[], &[], None);
        let message = i.check().unwrap_err();
        assert!(message.starts_with("Z0108: duplicate selector 01020304"));
        assert!(message.contains("\nfix: "));
    }

    #[test]
    fn check_rejects_an_unknown_type() {
        let mut i = sample();
        i.item("x", 0x03, "bytes33", None);
        assert!(i.check().unwrap_err().contains("bytes33"));
        let mut i = sample();
        i.item("x", 0x03, "bytes05", None);
        assert!(i.check().is_err());
    }

    fn rec(parts: &[&[u8]]) -> &'static [u8] {
        let mut out = Vec::new();
        out.extend_from_slice(&((crate::__private::record_len(parts) - 4) as u32).to_be_bytes());
        for p in parts {
            out.extend_from_slice(&(p.len() as u32).to_be_bytes());
            out.extend_from_slice(p);
        }
        out.leak()
    }

    fn ord(n: u32) -> [u8; 4] {
        n.to_be_bytes()
    }

    fn sample_records() -> Vec<&'static [u8]> {
        let one = [0, 0, 0, 1];
        vec![
            rec(&[
                &ord(0),
                b"m",
                b"send",
                &[1, 2, 3, 4],
                &[1],
                &[0],
                &one,
                b"to",
                b"hash",
                &one,
                b"ok",
                b"bool",
                &[1],
                "sends \"it\"".as_bytes(),
            ]),
            rec(&[
                &ord(1),
                b"e",
                b"Sent",
                &[0xab; 32],
                &[0, 0, 0, 2],
                b"to",
                b"hash",
                &[1],
                b"n",
                b"u64",
                &[0],
                &[0],
            ]),
            rec(&[
                &ord(2),
                b"r",
                &1i32.to_be_bytes(),
                b"Bad",
                &one,
                b"x",
                b"u8",
                b"it is bad",
            ]),
            rec(&[
                &ord(3),
                b"k",
                b"seen",
                &[2],
                &one,
                b"who",
                b"hash",
                &[0],
                b"bool",
                &[0],
            ]),
        ]
    }

    fn count_record(ordinal: u32, count: u32) -> &'static [u8] {
        rec(&[&ord(ordinal), b"n", &count.to_be_bytes()])
    }

    fn counted_records() -> Vec<&'static [u8]> {
        let mut records = sample_records();
        records.push(count_record(4, 4));
        records
    }

    #[test]
    fn records_round_trip_to_the_same_json() {
        let mut i = Interface::new();
        for r in counted_records() {
            i.add_record(r).unwrap();
        }
        assert_eq!(i.to_json(&"0".repeat(64)), WANT);
        let section: Vec<u8> = counted_records().concat();
        let i = Interface::from_section(section.leak()).unwrap();
        assert_eq!(i.to_json(&"0".repeat(64)), WANT);
    }

    #[test]
    fn records_are_ordered_by_ordinal() {
        let a = rec(&[
            &ord(1),
            b"m",
            b"b",
            &[0, 0, 0, 2],
            &[0],
            &[0],
            &[0; 4],
            &[0; 4],
            &[0],
        ]);
        let b = rec(&[
            &ord(0),
            b"m",
            b"a",
            &[0, 0, 0, 1],
            &[0],
            &[0],
            &[0; 4],
            &[0; 4],
            &[0],
        ]);
        let section: Vec<u8> = [a, b, count_record(2, 2)].concat();
        let json = Interface::from_section(section.leak())
            .unwrap()
            .to_json("h");
        assert!(json.find("\"a\"").unwrap() < json.find("\"b\"").unwrap());
    }

    fn section_of(records: &[&'static [u8]]) -> &'static [u8] {
        records.concat().leak()
    }

    #[test]
    fn the_record_count_must_match() {
        let all = counted_records();
        let i = Interface::from_section(section_of(&all)).unwrap();
        assert_eq!(i.entries(), 4);

        let mut dropped = all.clone();
        dropped.remove(2);
        let e = Interface::from_section(section_of(&dropped)).err().unwrap();
        assert!(e.contains("carries 3 interface records"), "{e}");
        assert!(e.contains("says 4"), "{e}");

        let e = Interface::from_section(section_of(&sample_records()))
            .err()
            .unwrap();
        assert!(e.contains("no record count"), "{e}");

        let mut five = sample_records();
        five.push(count_record(4, 5));
        let e = Interface::from_section(section_of(&five)).err().unwrap();
        assert!(e.contains("says 5"), "{e}");

        let mut twice = all.clone();
        twice.push(count_record(5, 4));
        let e = Interface::from_section(section_of(&twice)).err().unwrap();
        assert!(e.contains("second record count"), "{e}");

        let empty = Interface::from_section(section_of(&[count_record(0, 0)])).unwrap();
        assert_eq!(empty.entries(), 0);
    }

    #[test]
    fn a_repeated_or_lower_ordinal_is_refused() {
        let m = |o: u32| rec(&[&ord(o), b"d", b"h"]);
        let mut i = Interface::new();
        i.add_record(m(5)).unwrap();
        assert!(i.add_record(m(5)).is_err());
        assert!(i.add_record(m(4)).is_err());
        assert!(i.add_record(m(6)).is_ok());
    }

    #[test]
    fn malformed_records_are_refused() {
        let good = rec(&[&ord(0), b"d", b"h"]);
        let leak = |v: Vec<u8>| -> &'static [u8] { v.leak() };
        let cases: Vec<(&str, &'static [u8])> = vec![
            ("truncated section", leak(good[..good.len() - 1].to_vec())),
            ("empty record", &[0, 0, 0, 0]),
            ("bad length", {
                let mut v = good.to_vec();
                v[3] += 1;
                leak(v)
            }),
            ("length prefix short of the record", {
                let mut v = good.to_vec();
                v[3] -= 1;
                leak(v)
            }),
            ("unknown kind", rec(&[&ord(0), b"z", b"h"])),
            (
                "bad flag",
                rec(&[
                    &ord(0),
                    b"m",
                    b"a",
                    &[0; 4],
                    &[2],
                    &[0],
                    &[0; 4],
                    &[0; 4],
                    &[0],
                ]),
            ),
            (
                "short selector",
                rec(&[
                    &ord(0),
                    b"m",
                    b"a",
                    &[0; 3],
                    &[0],
                    &[0],
                    &[0; 4],
                    &[0; 4],
                    &[0],
                ]),
            ),
            ("missing part", rec(&[&ord(0), b"d"])),
            ("extra part", rec(&[&ord(0), b"d", b"h", b"x"])),
            ("not utf-8", rec(&[&ord(0), b"d", &[0xff, 0xfe]])),
        ];
        for (name, bytes) in cases {
            let mut i = Interface::new();
            assert!(i.add_record(bytes).is_err(), "{name}");
        }
        let truncated = good[..good.len() - 1].to_vec().leak();
        assert!(Interface::from_section(truncated).is_err());
        let overrun = rec(&[&ord(0), b"d", b"h"]);
        let mut v = overrun.to_vec();
        v[8 + 4 + 4 + 1 + 3] = 9; // the name part claims more bytes than remain
        assert!(Interface::new().add_record(v.leak()).is_err());
    }

    #[test]
    #[should_panic(expected = "the record length is wrong")]
    fn a_record_of_the_wrong_length_is_refused() {
        let parts: &[&[u8]] = &[b"ab"];
        let _ = crate::__private::record::<20>(parts);
    }

    #[test]
    fn type_at_and_record_len() {
        assert_eq!(crate::__private::type_at(&["a"], 1), "");
        assert_eq!(crate::__private::type_at(&["a"], 0), "a");
        let parts: &[&[u8]] = &[b"ab", b"", b"cde"];
        const N: usize = 4 + 4 + 2 + 4 + 4 + 3;
        assert_eq!(crate::__private::record_len(parts), N);
        let r = crate::__private::record::<N>(parts);
        assert_eq!(r.len(), N);
        assert_eq!(u32::from_be_bytes([r[0], r[1], r[2], r[3]]) as usize, N - 4);
    }
}
