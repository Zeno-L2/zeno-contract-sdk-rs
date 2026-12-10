//! The effects encoder against an independent decoder of the effects
//! blob layout and against a model of what each call should record.
//! Checks: every add returns Err exactly when a cap or the arena would
//! be broken; a failed add changes nothing; lookups agree with the
//! model; the encoded blob parses under the grammar with no trailing
//! bytes, carries one StateDiff entry per key (last write wins,
//! removal = EMPTY), events and withdrawals in call order with indices
//! from 0, the executing contract id and the blob's input index in
//! every item, and encode fails exactly when the blob or the return
//! data is too large.
#![no_main]
use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use zeno_contract::__fuzz::Effects;

const ARENA: usize = 8192;
const OUT: usize = 12288;

#[derive(Arbitrary, Debug)]
enum Op {
    Write {
        k: u8,
        v: [u8; 32],
    },
    Remove {
        k: u8,
    },
    WrongWidth {
        k: u8,
    },
    Lookup {
        k: u8,
    },
    Event {
        topics: u8,
        seed: u8,
        len: u16,
    },
    Withdraw {
        to: [u8; 20],
        asset: [u8; 32],
        amount: [u8; 32],
    },
}

#[derive(Arbitrary, Debug)]
struct Input {
    ops: Vec<Op>,
    input_index: u64,
    contract: [u8; 32],
    claimed: [u8; 32],
    ret_len: u16,
}

fn key(k: u8) -> (Vec<u8>, usize) {
    let id = (k % 12) as usize;
    let len = 1 + (id * 5) % 32;
    let width = 1 + (id * 11) % 32;
    (vec![id as u8; len], width)
}

struct Parser<'a> {
    b: &'a [u8],
    p: usize,
}
impl<'a> Parser<'a> {
    fn take(&mut self, n: usize) -> &'a [u8] {
        assert!(self.p + n <= self.b.len(), "blob truncated at {}", self.p);
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        s
    }
    fn u8(&mut self) -> u8 {
        self.take(1)[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_be_bytes(self.take(2).try_into().unwrap())
    }
    fn u32(&mut self) -> u32 {
        u32::from_be_bytes(self.take(4).try_into().unwrap())
    }
    fn u64(&mut self) -> u64 {
        u64::from_be_bytes(self.take(8).try_into().unwrap())
    }
    fn bytes(&mut self) -> &'a [u8] {
        let n = self.u32() as usize;
        self.take(n)
    }
}

fuzz_target!(|inp: Input| {
    let mut e = Box::new(Effects::new());
    // Model: keys in first-write order with their last value; events;
    // withdrawals.
    let mut writes: Writes = Vec::new();
    let mut events: Vec<(Vec<[u8; 32]>, Vec<u8>)> = Vec::new();
    let mut outs: Vec<([u8; 20], [u8; 32], [u8; 32])> = Vec::new();
    let mut used = 0usize;

    for op in inp.ops.iter().take(400) {
        match op {
            Op::Write { k, v } => do_write(&mut e, &mut writes, &mut used, *k, Some(v)),
            Op::Remove { k } => do_write(&mut e, &mut writes, &mut used, *k, None),
            Op::WrongWidth { k } => {
                let (kb, w) = key(*k);
                if writes.iter().any(|x| x.0 == kb) {
                    let w2 = if w == 32 { 31 } else { w + 1 };
                    assert!(
                        e.write(&kb, Some(&vec![7u8; w2]), w2).is_err(),
                        "width change accepted"
                    );
                }
            }
            Op::Lookup { k } => {
                let (kb, _) = key(*k);
                let model = writes.iter().find(|x| x.0 == kb).map(|x| x.2.clone());
                let got = e.lookup(&kb).map(|o| o.map(|s| s.to_vec()));
                assert_eq!(got, model, "lookup mismatch");
            }
            Op::Event { topics, seed, len } => {
                let nt = (*topics % 6) as usize;
                let dl = (*len as usize) % 1100;
                let t: Vec<[u8; 32]> = (0..nt).map(|i| [seed.wrapping_add(i as u8); 32]).collect();
                let data: Vec<u8> = (0..dl).map(|i| (i as u8) ^ seed).collect();
                let size = 2 + 32 * nt + 2 + dl;
                let want_ok = events.len() < 64 && nt <= 4 && dl <= 1024 && used + size <= ARENA;
                let got = e.event(&t, |w| w.raw(&data));
                assert_eq!(
                    got.is_ok(),
                    want_ok,
                    "event ok mismatch nt={nt} dl={dl} used={used}"
                );
                if want_ok {
                    events.push((t, data));
                    used += size;
                }
            }
            Op::Withdraw { to, asset, amount } => {
                let want_ok = outs.len() < 32 && used + 85 <= ARENA;
                assert_eq!(
                    e.withdrawal(*to, *asset, *amount).is_ok(),
                    want_ok,
                    "withdrawal ok mismatch"
                );
                if want_ok {
                    outs.push((*to, *asset, *amount));
                    used += 85;
                }
            }
        }
    }

    let ret: Vec<u8> = (0..(inp.ret_len as usize % 4200))
        .map(|i| i as u8)
        .collect();
    let mut expect = 2 + 8 + 4 + 4 + 4 + 4 + ret.len() + 32;
    for (kb, _, v) in &writes {
        expect += 4 + kb.len() + 4 + v.as_ref().map_or(0, |v| v.len());
    }
    for (t, d) in &events {
        expect += 32 + 8 + 4 + 4 + 32 * t.len() + 4 + d.len();
    }
    expect += outs.len() * (32 + 8 + 4 + 1 + 20 + 32 + 32 + 4);
    let want_ok = ret.len() <= 4096 && expect <= OUT;

    let mut out = vec![0u8; OUT];
    let got = e.encode(
        &mut out,
        inp.input_index,
        &inp.contract,
        |w| w.raw(&ret),
        &inp.claimed,
    );
    assert_eq!(
        got.is_ok(),
        want_ok,
        "encode ok mismatch: expect {expect} bytes, ret {}",
        ret.len()
    );
    let Ok(n) = got else { return };
    assert_eq!(n, expect, "encoded length");

    // Independent decode of the ContractEffects layout.
    let mut p = Parser { b: &out[..n], p: 0 };
    assert_eq!(p.u16(), 1, "executionresult_version");
    assert_eq!(p.u64(), inp.input_index, "globalInputIndex");
    let sd = p.u32() as usize;
    assert_eq!(sd, writes.len(), "StateDiff count");
    for (kb, _, v) in &writes {
        let l = p.u32() as usize;
        assert!(l <= 32, "local key over MaxStateKeySize");
        assert_eq!(p.take(l), &kb[..], "StateDiff key order or bytes");
        let vl = p.u32();
        match v {
            None => assert_eq!(vl, 0xFFFF_FFFF, "removal must be EMPTY"),
            Some(v) => {
                assert_eq!(vl as usize, v.len());
                assert_eq!(p.take(vl as usize), &v[..]);
            }
        }
    }
    let ne = p.u32() as usize;
    assert!(ne <= 64);
    assert_eq!(ne, events.len());
    for (i, (t, d)) in events.iter().enumerate() {
        assert_eq!(p.take(32), &inp.contract, "event contract_id");
        assert_eq!(p.u64(), inp.input_index, "event input_index");
        assert_eq!(p.u32() as usize, i, "event_index");
        let nt = p.u32() as usize;
        assert!(nt <= 4);
        assert_eq!(nt, t.len());
        for topic in t {
            assert_eq!(p.take(32), topic);
        }
        let data = p.bytes();
        assert!(data.len() <= 1024);
        assert_eq!(data, &d[..]);
    }
    let no = p.u32() as usize;
    assert!(no <= 32);
    assert_eq!(no, outs.len());
    for (i, (to, asset, amount)) in outs.iter().enumerate() {
        assert_eq!(p.take(32), &inp.contract, "source_contract");
        assert_eq!(p.u64(), inp.input_index, "outbox input_index");
        assert_eq!(p.u32() as usize, i, "outbox_index");
        assert_eq!(p.u8(), 1, "kind");
        assert_eq!(p.take(20), to);
        assert_eq!(p.take(32), asset);
        assert_eq!(p.take(32), amount);
        assert_eq!(p.bytes().len(), 0, "withdrawal payload must be empty");
    }
    assert_eq!(p.bytes(), &ret[..], "ReturnData");
    assert_eq!(p.take(32), &inp.claimed, "claimed_deposit");
    assert_eq!(p.p, n, "trailing bytes");
});

type Writes = Vec<(Vec<u8>, usize, Option<Vec<u8>>)>;

fn do_write(e: &mut Effects, writes: &mut Writes, used: &mut usize, k: u8, v: Option<&[u8; 32]>) {
    let (kb, w) = key(k);
    let val = v.map(|v| v[..w].to_vec());
    let exists = writes.iter().position(|x| x.0 == kb);
    let size = 1 + 1 + kb.len() + 2 + w;
    let want_ok = exists.is_some() || *used + size <= ARENA;
    let got = e.write(&kb, val.as_deref(), w);
    assert_eq!(got.is_ok(), want_ok, "write ok mismatch");
    if want_ok {
        match exists {
            Some(i) => writes[i].2 = val,
            None => {
                writes.push((kb, w, val));
                *used += size;
            }
        }
    }
}
