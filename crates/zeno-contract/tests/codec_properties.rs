//! Every value type's decoder never panics, and its encoding is
//! canonical: re-encoding a decoded value gives back exactly the bytes
//! the decoder consumed.

use zeno_contract::{
    AssetId, Caller, CodeHash, Codec, ContractId, Hash32, L1Address, Outputs, Reader, U256, Writer,
};

/// The bytes a reader has not consumed.
fn rest(r: &mut Reader<'_>) -> usize {
    let mut n = 0;
    while r.take(1).is_some() {
        n += 1;
    }
    n
}

fn check<T: for<'a> Codec<'a>>(data: &[u8]) {
    let mut r = Reader::new(data);
    if let Some(v) = T::decode(&mut r) {
        let consumed = data.len() - rest(&mut r);
        let mut buf = vec![0u8; data.len() + 8];
        let mut w = Writer::new(&mut buf);
        v.encode(&mut w);
        assert!(!w.overflowed());
        let n = w.len();
        assert_eq!(
            &buf[..n],
            &data[..consumed],
            "{}: not canonical",
            T::ZENO_TYPE
        );
    }
}

fn check_ref<'a, T: Codec<'a>>(data: &'a [u8]) {
    let mut r = Reader::new(data);
    if let Some(v) = T::decode(&mut r) {
        let consumed = data.len() - rest(&mut r);
        let mut buf = vec![0u8; data.len() + 8];
        let mut w = Writer::new(&mut buf);
        v.encode(&mut w);
        let n = w.len();
        assert_eq!(
            &buf[..n],
            &data[..consumed],
            "{}: not canonical",
            T::ZENO_TYPE
        );
    }
}

fn check_out<T: Outputs>(data: &[u8]) {
    let mut r = Reader::new(data);
    if let Some(v) = T::decode(&mut r) {
        let consumed = data.len() - rest(&mut r);
        let mut buf = vec![0u8; data.len() + 8];
        let mut w = Writer::new(&mut buf);
        Outputs::encode(&v, &mut w);
        let n = w.len();
        assert_eq!(&buf[..n], &data[..consumed], "outputs: not canonical");
    }
}

/// One case of the target arm `sel % 20`.
fn run(sel: u8, data: &[u8]) {
    match sel % 20 {
        0 => check::<u8>(data),
        1 => check::<u16>(data),
        2 => check::<u32>(data),
        3 => check::<u64>(data),
        4 => check::<u128>(data),
        5 => check::<i8>(data),
        6 => check::<i16>(data),
        7 => check::<i32>(data),
        8 => check::<i64>(data),
        9 => check::<i128>(data),
        10 => check::<bool>(data),
        11 => check::<U256>(data),
        12 => check::<Hash32>(data),
        13 => {
            check::<Caller>(data);
            check::<ContractId>(data);
            check::<CodeHash>(data)
        }
        14 => check::<AssetId>(data),
        15 => check::<L1Address>(data),
        16 => {
            check::<[u8; 1]>(data);
            check::<[u8; 7]>(data);
            check::<[u8; 31]>(data);
            check::<[u8; 32]>(data)
        }
        17 => check_ref::<&[u8]>(data),
        18 => check_ref::<&str>(data),
        _ => {
            check_out::<(u8, bool)>(data);
            check_out::<(U256, AssetId, L1Address, i128)>(data)
        }
    }
}

/// A fixed-seed xorshift stream.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn every_decoder_is_canonical() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for sel in 0..20u8 {
        for _ in 0..500 {
            let len = (rng.next() % 41) as usize;
            let data: Vec<u8> = (0..len).map(|_| (rng.next() >> 32) as u8).collect();
            run(sel, &data);
        }
    }
}
