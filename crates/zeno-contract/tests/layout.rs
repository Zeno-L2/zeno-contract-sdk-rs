//! A static layout check over built contract modules. It reads the
//! space-separated absolute paths in `ZENO_LAYOUT_WASM` and checks that
//! each module has one memory of one initial page, a stack pointer
//! starting at 32768, and only data segments above the stack. Every
//! listed module reads storage, so it must import exactly
//! `env.storage_read` and `env.abort` as functions and export exactly
//! `memory` and `run`. When the variable is unset or empty the test
//! checks nothing, unless `ZENO_REQUIRE_WASM_TESTS` is 1, which makes
//! it fail.

use std::fs;

/// The function and memory kinds of an import or export.
const FUNCTION: u8 = 0;
const MEMORY: u8 = 2;

const STACK_TOP: u64 = 32768;
const PAGE: u64 = 65536;

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Cursor { bytes, pos: 0 }
    }

    fn byte(&mut self) -> Result<u8, String> {
        let b = *self.bytes.get(self.pos).ok_or("unexpected end of module")?;
        self.pos += 1;
        Ok(b)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.pos.checked_add(n).ok_or("length overflow")?;
        let s = self
            .bytes
            .get(self.pos..end)
            .ok_or("unexpected end of module")?;
        self.pos = end;
        Ok(s)
    }

    fn uleb(&mut self) -> Result<u64, String> {
        let mut value = 0u64;
        let mut shift = 0u32;
        loop {
            let b = self.byte()?;
            if shift >= 64 {
                return Err("LEB128 value too long".into());
            }
            value |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(value);
            }
            shift += 7;
        }
    }

    fn sleb(&mut self) -> Result<i64, String> {
        let mut value = 0i64;
        let mut shift = 0u32;
        loop {
            let b = self.byte()?;
            if shift < 64 {
                value |= i64::from(b & 0x7f) << shift;
            }
            shift += 7;
            if b & 0x80 == 0 {
                if shift < 64 && b & 0x40 != 0 {
                    value |= -1i64 << shift;
                }
                return Ok(value);
            }
            if shift > 70 {
                return Err("LEB128 value too long".into());
            }
        }
    }

    fn name(&mut self) -> Result<String, String> {
        let len = self.uleb()? as usize;
        String::from_utf8(self.take(len)?.to_vec()).map_err(|_| "a name is not UTF-8".to_string())
    }

    fn at_end(&self) -> bool {
        self.pos == self.bytes.len()
    }
}

struct Layout {
    initial_pages: u64,
    stack_pointer: i64,
    segments: Vec<(u64, u64)>,
    /// Module, name and kind of each import.
    imports: Vec<(String, String, u8)>,
    /// Name and kind of each export.
    exports: Vec<(String, u8)>,
}

/// Reads an `i32.const <n>; end` init expression and returns `n`.
fn const_expr(c: &mut Cursor) -> Result<i64, String> {
    if c.byte()? != 0x41 {
        return Err("init expression is not i32.const".into());
    }
    let v = c.sleb()?;
    if c.byte()? != 0x0b {
        return Err("init expression does not end after one instruction".into());
    }
    Ok(v)
}

fn parse(bytes: &[u8]) -> Result<Layout, String> {
    if bytes.len() < 8 || &bytes[..4] != b"\0asm" {
        return Err("not a wasm module".into());
    }
    let mut c = Cursor::new(&bytes[8..]);
    let mut memories = None;
    let mut stack_pointer = None;
    let mut segments = Vec::new();
    let mut imports = Vec::new();
    let mut exports = Vec::new();
    while !c.at_end() {
        let id = c.byte()?;
        let size = c.uleb()? as usize;
        let mut s = Cursor::new(c.take(size)?);
        match id {
            2 => {
                let count = s.uleb()?;
                for _ in 0..count {
                    let module = s.name()?;
                    let name = s.name()?;
                    let kind = s.byte()?;
                    match kind {
                        FUNCTION => {
                            s.uleb()?;
                        }
                        MEMORY => {
                            let flags = s.uleb()?;
                            s.uleb()?;
                            if flags & 1 != 0 {
                                s.uleb()?;
                            }
                        }
                        other => {
                            return Err(format!("import {module}.{name} has kind {other}"));
                        }
                    }
                    imports.push((module, name, kind));
                }
            }
            7 => {
                let count = s.uleb()?;
                for _ in 0..count {
                    let name = s.name()?;
                    let kind = s.byte()?;
                    s.uleb()?;
                    exports.push((name, kind));
                }
            }
            5 => {
                let count = s.uleb()?;
                let mut first = None;
                for _ in 0..count {
                    let flags = s.uleb()?;
                    let min = s.uleb()?;
                    if flags & 1 != 0 {
                        s.uleb()?;
                    }
                    first.get_or_insert(min);
                }
                memories = Some((count, first));
            }
            6 => {
                let count = s.uleb()?;
                if count == 0 {
                    return Err("global section is empty".into());
                }
                let ty = s.byte()?;
                let mutable = s.byte()?;
                if ty != 0x7f || mutable != 1 {
                    return Err("global 0 is not a mutable i32".into());
                }
                let start = s.pos;
                let v = const_expr(&mut s)?;
                if s.bytes[start..s.pos] != [0x41, 0x80, 0x80, 0x02, 0x0b] {
                    return Err("global 0 init expression is not i32.const 32768; end".into());
                }
                stack_pointer = Some(v);
            }
            11 => {
                let count = s.uleb()?;
                for i in 0..count {
                    let flag = s.uleb()?;
                    if flag != 0 {
                        return Err(format!("data segment {i} has flag {flag}, not 0"));
                    }
                    let offset =
                        const_expr(&mut s).map_err(|e| format!("data segment {i} offset: {e}"))?;
                    let len = s.uleb()?;
                    s.take(len as usize)?;
                    segments.push((offset as u64, len));
                }
            }
            _ => {}
        }
    }
    let (count, first) = memories.ok_or("no memory section")?;
    if count != 1 {
        return Err(format!("memory section declares {count} memories, not 1"));
    }
    Ok(Layout {
        initial_pages: first.unwrap_or(0),
        stack_pointer: stack_pointer.ok_or("no global section")?,
        segments,
        imports,
        exports,
    })
}

/// Requires exactly the imports `env.abort` and `env.storage_read`,
/// both functions, and the exports `memory` (a memory) and `run` (a
/// function). The error names each entry that is extra or missing.
fn check_abi(imports: &[(String, String, u8)], exports: &[(String, u8)]) -> Result<(), String> {
    let mut have: Vec<String> = imports
        .iter()
        .map(|(m, n, k)| format!("import {m}.{n} (kind {k})"))
        .collect();
    let mut want = vec![
        format!("import env.abort (kind {FUNCTION})"),
        format!("import env.storage_read (kind {FUNCTION})"),
    ];
    have.extend(
        exports
            .iter()
            .map(|(n, k)| format!("export {n} (kind {k})")),
    );
    want.push(format!("export memory (kind {MEMORY})"));
    want.push(format!("export run (kind {FUNCTION})"));
    have.sort();
    want.sort();
    let extra: Vec<&String> = have.iter().filter(|h| !want.contains(h)).collect();
    let missing: Vec<&String> = want.iter().filter(|w| !have.contains(w)).collect();
    if have == want {
        return Ok(());
    }
    let mut problems = Vec::new();
    problems.extend(extra.iter().map(|e| format!("unexpected {e}")));
    problems.extend(missing.iter().map(|m| format!("missing {m}")));
    if problems.is_empty() {
        problems.push("an import or export appears twice".to_string());
    }
    Err(problems.join("; "))
}

fn check(path: &str) -> Result<(), String> {
    let bytes = fs::read(path).map_err(|e| format!("cannot read: {e}"))?;
    let layout = parse(&bytes)?;
    println!("{path}");
    println!("  initial pages: {}", layout.initial_pages);
    println!("  __stack_pointer: {}", layout.stack_pointer);
    for (offset, len) in &layout.segments {
        println!("  segment: offset {offset}, length {len}");
    }
    if layout.initial_pages != 1 {
        return Err(format!(
            "initial page count is {}, not 1",
            layout.initial_pages
        ));
    }
    check_abi(&layout.imports, &layout.exports)?;
    for (offset, len) in layout.segments {
        if offset < STACK_TOP {
            return Err(format!("data segment at {offset} starts below {STACK_TOP}"));
        }
        if offset + len > PAGE {
            return Err(format!("data segment {offset}+{len} ends above {PAGE}"));
        }
    }
    Ok(())
}

#[test]
fn modules_fit_one_page() {
    let paths = match std::env::var("ZENO_LAYOUT_WASM") {
        Ok(p) if !p.trim().is_empty() => p,
        _ if std::env::var("ZENO_REQUIRE_WASM_TESTS").as_deref() == Ok("1") => panic!(
            "ZENO_LAYOUT_WASM is unset or empty and ZENO_REQUIRE_WASM_TESTS is 1\nfix: build and strip the modules, then set ZENO_LAYOUT_WASM to their absolute paths"
        ),
        _ => {
            println!("ZENO_LAYOUT_WASM unset, no module checked");
            return;
        }
    };
    let mut failures = Vec::new();
    for path in paths.split_whitespace() {
        if let Err(e) = check(path) {
            failures.push(format!("{path}: {e}"));
        }
    }
    assert!(
        failures.is_empty(),
        "layout check failed:\n{}",
        failures.join("\n")
    );
}

#[test]
fn abi_check_names_extra_and_missing_entries() {
    let import = |name: &str| ("env".to_string(), name.to_string(), FUNCTION);
    let imports = vec![import("storage_read"), import("abort")];
    let exports = vec![
        ("run".to_string(), FUNCTION),
        ("memory".to_string(), MEMORY),
    ];
    assert_eq!(check_abi(&imports, &exports), Ok(()));

    let mut three = imports.clone();
    three.push(import("storage_len"));
    let e = check_abi(&three, &exports).unwrap_err();
    assert!(e.contains("env.storage_len"), "{e}");

    let no_run = vec![("memory".to_string(), MEMORY)];
    let e = check_abi(&imports, &no_run).unwrap_err();
    assert!(e.contains("run"), "{e}");
}

/// A module with one memory of one page, the stack pointer global and
/// the exports `memory` and `run`, importing each of `imports` from
/// `env`.
fn module_importing(imports: &[&str]) -> Vec<u8> {
    fn section(id: u8, body: Vec<u8>) -> Vec<u8> {
        let mut out = vec![id, body.len() as u8];
        out.extend(body);
        out
    }
    fn name(s: &str) -> Vec<u8> {
        let mut out = vec![s.len() as u8];
        out.extend(s.as_bytes());
        out
    }
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    let mut import = vec![imports.len() as u8];
    for i in imports {
        import.extend(name("env"));
        import.extend(name(i));
        import.extend([FUNCTION, 0]);
    }
    module.extend(section(2, import));
    module.extend(section(5, vec![1, 0, 1]));
    module.extend(section(6, vec![1, 0x7f, 1, 0x41, 0x80, 0x80, 0x02, 0x0b]));
    let mut export = vec![2];
    export.extend(name("memory"));
    export.extend([MEMORY, 0]);
    export.extend(name("run"));
    export.extend([FUNCTION, 0]);
    module.extend(section(7, export));
    module
}

#[test]
fn the_layout_check_runs_the_abi_check() {
    let dir = std::env::temp_dir().join(format!("zeno-layout-abi-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let write = |file: &str, imports: &[&str]| {
        let path = dir.join(file);
        fs::write(&path, module_importing(imports)).unwrap();
        path.to_str().unwrap().to_string()
    };
    let whole = write("whole.wasm", &["abort", "storage_read"]);
    let short = write("short.wasm", &["abort"]);
    let result = (check(&whole), check(&short));
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(result.0, Ok(()));
    let e = result.1.unwrap_err();
    assert!(e.contains("env.storage_read"), "{e}");
}
