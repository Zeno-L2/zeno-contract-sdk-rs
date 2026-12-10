//! Value-codec vectors for a differential run against another
//! implementation. Each line of `fixtures/codec-vectors.jsonl` holds
//! the interface type name, the Rust type, the input bytes, whether
//! the Rust decoder accepts them as a complete method argument
//! (decode, then no bytes left), and the Rust re-encoding. The test
//! regenerates the text and compares it with the committed file.
//!
//! `ZENO_WRITE_CODEC_VECTORS=1` rewrites the file in place of
//! comparing.

use std::fmt::Write as _;
use std::path::PathBuf;
use zeno_contract::{AssetId, Codec, Hash32, L1Address, Reader, U256, Writer};

const PER_TYPE: usize = 64;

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

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn one<'a, T: Codec<'a>>(out: &mut String, rust: &str, input: &'a [u8]) {
    let mut r = Reader::new(input);
    let (ok, re) = match T::decode(&mut r) {
        Some(v) if r.is_empty() => {
            let mut buf = vec![0u8; input.len() + 8];
            let mut w = Writer::new(&mut buf);
            v.encode(&mut w);
            let n = w.len();
            (true, format!("\"{}\"", hex(&buf[..n])))
        }
        _ => (false, "null".to_string()),
    };
    writeln!(
        out,
        "{{\"t\":\"{}\",\"rust\":\"{rust}\",\"in\":\"{}\",\"ok\":{ok},\"re\":{re}}}",
        T::ZENO_TYPE,
        hex(input)
    )
    .unwrap();
}

fn inputs(rng: &mut Rng, width: Option<usize>, kind: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    for _ in 0..PER_TYPE {
        let mut v: Vec<u8> = match width {
            Some(w) => {
                let len = match rng.below(10) {
                    0 => w.saturating_sub(1),
                    1 => w + 1,
                    _ => w,
                };
                (0..len).map(|_| rng.byte()).collect()
            }
            None => {
                let n = rng.below(24) as usize;
                let declared = match rng.below(8) {
                    0 => n + 1,
                    1 => n.saturating_sub(1),
                    _ => n,
                };
                let mut b = (declared as u32).to_be_bytes().to_vec();
                let mut body: Vec<u8> = (0..n)
                    .map(|_| {
                        if kind == "string" && rng.below(3) > 0 {
                            0x20 + (rng.byte() % 0x5f)
                        } else {
                            rng.byte()
                        }
                    })
                    .collect();
                if kind == "string" && rng.below(6) == 0 && n >= 3 {
                    body[..3].copy_from_slice(&[0xef, 0xbb, 0xbf]);
                }
                b.append(&mut body);
                b
            }
        };
        // Bias some fixed inputs to the edges the codecs special-case.
        if let Some(w) = width
            && v.len() == w
        {
            match rng.below(8) {
                0 => v.iter_mut().for_each(|x| *x = 0),
                1 => v.iter_mut().for_each(|x| *x = 0xff),
                2 if w == 32 => v[..22].iter_mut().for_each(|x| *x = 0),
                3 if w == 1 => v[0] = rng.byte() % 3,
                _ => {}
            }
        }
        out.push(v);
    }
    out
}

fn vectors() -> String {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let mut out = String::new();
    macro_rules! fixed {
        ($($t:ty, $name:literal, $w:expr);*) => {$(
            for v in inputs(&mut rng, Some($w), "") {
                one::<$t>(&mut out, $name, &v);
            }
        )*};
    }
    fixed!(u8, "u8", 1; u16, "u16", 2; u32, "u32", 4; u64, "u64", 8; u128, "u128", 16;
           i8, "i8", 1; i16, "i16", 2; i32, "i32", 4; i64, "i64", 8; i128, "i128", 16;
           bool, "bool", 1; U256, "U256", 32; Hash32, "Hash32", 32; AssetId, "AssetId", 32;
           [u8; 32], "[u8;32]", 32; [u8; 1], "[u8;1]", 1; [u8; 7], "[u8;7]", 7; [u8; 20], "[u8;20]", 20;
           [u8; 31], "[u8;31]", 31; L1Address, "L1Address", 20);
    for v in inputs(&mut rng, None, "bytes") {
        one::<&[u8]>(&mut out, "&[u8]", &v);
    }
    for v in inputs(&mut rng, None, "string") {
        one::<&str>(&mut out, "&str", &v);
    }
    // Asset ids at the canonical boundary: [0:22] must be zero, and
    // byte 22 is the first ZTS byte.
    let mut edge = [[0u8; 32]; 3];
    edge[0][21] = 1;
    edge[1][0] = 1;
    edge[2][22..].fill(0xff);
    for v in &edge {
        one::<AssetId>(&mut out, "AssetId", v);
    }
    out
}

#[test]
fn the_vectors_match_the_fixture() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codec-vectors.jsonl");
    let text = vectors();
    if std::env::var_os("ZENO_WRITE_CODEC_VECTORS").is_some_and(|v| v == "1") {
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
            if w != h {
                panic!(
                    "{} differs at line {n}\nfixture:   {}\ngenerated: {}\nrun with ZENO_WRITE_CODEC_VECTORS=1 to rewrite it",
                    path.display(),
                    h.unwrap_or("(end of file)"),
                    w.unwrap_or("(end of file)")
                );
            }
            n += 1;
        }
    }
}
