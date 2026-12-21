//! Reads the input frame the runtime wrote into linear memory.

use crate::Buf;
use crate::abort::{abort, codes};
use crate::ctx::Ctx;
use crate::types::{AssetId, Caller, CodeHash, ContractId, Deposit, Hash32, Momentum, U256};
use core::{ptr, slice};

/// The frame header length; the payload length prefix sits at 250 and
/// the payload at 254.
const HEADER: usize = 254;
const CONTEXT_VERSION: u16 = 1;
const MAX_PAYLOAD: usize = 8192;

static PAYLOAD: Buf<MAX_PAYLOAD> = Buf::new();

/// Copies `N` bytes out of linear memory at `addr`.
fn read_at<const N: usize>(addr: usize) -> [u8; N] {
    let mut out = [0u8; N];
    // SAFETY: `enter` checked that the frame holds `addr..addr + N`.
    // The frame can start at address 0, so no reference to it is formed
    // and the bytes are copied from the integer address.
    unsafe { ptr::copy_nonoverlapping(addr as *const u8, out.as_mut_ptr(), N) };
    out
}

/// Reads the frame at `base`, `len` bytes long. It copies every header
/// field and the payload out of the frame, so the caller reads no frame
/// byte afterwards. Aborts -1 on a short frame, an unsupported context
/// version, a payload length that differs from `len - 254` or exceeds
/// 8192, or a noncanonical deposit asset.
pub(crate) fn enter(base: usize, len: usize) -> (Ctx, &'static [u8]) {
    if len < HEADER {
        abort(codes::MALFORMED_PAYLOAD);
    }
    if u16::from_be_bytes(read_at::<2>(base)) != CONTEXT_VERSION {
        abort(codes::MALFORMED_PAYLOAD);
    }
    let payload_len = u32::from_be_bytes(read_at::<4>(base + 250)) as usize;
    if payload_len != len - HEADER || payload_len > MAX_PAYLOAD {
        abort(codes::MALFORMED_PAYLOAD);
    }
    let ctx = Ctx::new(
        Hash32::new(read_at(base + 2)),
        Caller::new(read_at(base + 34)),
        ContractId::new(read_at(base + 66)),
        CodeHash::new(read_at(base + 98)),
        Momentum {
            height: u64::from_be_bytes(read_at(base + 130)),
            time: u64::from_be_bytes(read_at(base + 138)),
            hash: Hash32::new(read_at(base + 146)),
        },
        u64::from_be_bytes(read_at(base + 178)),
        Deposit {
            asset: match AssetId::from_canonical(read_at(base + 186)) {
                Some(asset) => asset,
                None => abort(codes::MALFORMED_PAYLOAD),
            },
            amount: U256::from_be_bytes(read_at(base + 218)),
        },
    );
    // SAFETY: the check above bounds `payload_len` by the buffer, and
    // the frame holds `base + 254 .. base + 254 + payload_len`.
    unsafe {
        ptr::copy_nonoverlapping((base + HEADER) as *const u8, PAYLOAD.as_ptr(), payload_len);
        (ctx, slice::from_raw_parts(PAYLOAD.as_ptr(), payload_len))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{HEADER, enter};
    use crate::types::Hash32;

    #[test]
    fn parses_context_version_one() {
        let mut frame = [0_u8; HEADER];
        frame[..2].copy_from_slice(&1_u16.to_be_bytes());
        let chain = [0x12_u8; 32];
        frame[2..34].copy_from_slice(&chain);
        let (ctx, payload) = enter(frame.as_ptr() as usize, frame.len());
        assert_eq!(ctx.chain_id(), Hash32::new(chain));
        assert!(payload.is_empty());
    }

    #[test]
    #[should_panic(expected = "abort -1 is a wasm host import")]
    fn rejects_context_version_zero() {
        let frame = [0_u8; HEADER];
        enter(frame.as_ptr() as usize, frame.len());
    }

    #[test]
    #[should_panic(expected = "abort -1 is a wasm host import")]
    fn rejects_context_version_two() {
        let mut frame = [0_u8; HEADER];
        frame[..2].copy_from_slice(&2_u16.to_be_bytes());
        enter(frame.as_ptr() as usize, frame.len());
    }
}
