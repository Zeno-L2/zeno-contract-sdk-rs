//! Probe tests over `zeno-exec`, run by `cargo zeno test`.
extern crate std;

use std::vec::Vec;

use zeno_testing::*;

fn asset() -> AssetId {
    AssetId::from_zts([1; 10])
}

/// The user address `0x00` followed by 19 bytes of `0xC3`.
fn recipient() -> L1Address {
    let mut b = [0xC3; 20];
    b[0] = 0;
    L1Address::new(b)
}

/// The contract address `0x01` followed by 19 bytes of `0xC3`.
fn contract_address() -> L1Address {
    let mut b = [0xC3; 20];
    b[0] = 1;
    L1Address::new(b)
}

/// A domain with `probe` deployed by `account(0xA1)` and 16,384 bytes
/// of storage bought for it.
fn setup() -> (TestDomain, Account, Contract) {
    let mut d = TestDomain::new();
    let a = d.account(0xA1);
    let c = d.deploy("probe", &a);
    d.buy_storage(&c, &a, 16384).assert_success();
    (d, a, c)
}

/// `setup` and a deposit of 100 of the asset, which the handler claims.
fn funded() -> (TestDomain, Account, Contract) {
    let (mut d, a, c) = setup();
    d.deposit(&c, &a, asset(), U256::from(100u64))
        .assert_success();
    (d, a, c)
}

/// The refund of an unclaimed deposit to `to`.
fn refund(to: &Account, n: u64) -> Outbox {
    Outbox {
        source_contract: [0; 32],
        recipient: to.address(),
        asset: asset(),
        amount: U256::from(n),
    }
}

/// A withdrawal of 1 of the asset from the probe.
fn withdrawal(c: &Contract) -> Outbox {
    Outbox {
        source_contract: c.id().to_bytes(),
        recipient: recipient(),
        asset: asset(),
        amount: U256::from(1u64),
    }
}

#[test]
fn a_second_claim_replaces_the_first() {
    let (mut d, a, c) = setup();
    let r = d.call_with_deposit(
        &c,
        &a,
        "claim_twice",
        (U256::from(400u64), U256::from(300u64)),
        asset(),
        U256::from(1000u64),
    );
    r.assert_success();
    assert_eq!(r.claimed_deposit, U256::from(300u64));
    assert_eq!(r.outbox, [refund(&a, 700)]);

    let r = d.call_with_deposit(
        &c,
        &a,
        "claim_twice",
        (U256::from(400u64), U256::from(1001u64)),
        asset(),
        U256::from(1000u64),
    );
    r.assert_abort(codes::CLAIM_ABOVE_DEPOSIT);
    assert_eq!(r.outbox, [refund(&a, 1000)]);
}

#[test]
fn thirty_two_withdrawals_pass_and_a_thirty_third_aborts() {
    let (mut d, a, c) = funded();
    let r = d.call(&c, &a, "withdraw_many", (asset(), 32u8, recipient()));
    r.assert_success();
    assert_eq!(r.outbox.len(), 32);
    assert!(r.outbox.iter().all(|m| *m == withdrawal(&c)));

    let r = d.call(&c, &a, "withdraw_many", (asset(), 33u8, recipient()));
    r.assert_abort(codes::CAP_EXCEEDED);
    assert!(r.outbox.is_empty());
}

#[test]
fn thirty_two_withdrawals_and_a_refund_fit_one_result() {
    let (mut d, a, c) = funded();
    let r = d.call_with_deposit(
        &c,
        &a,
        "withdraw_many",
        (asset(), 32u8, recipient()),
        asset(),
        U256::from(5u64),
    );
    r.assert_success();
    assert_eq!(r.outbox.len(), 33);
    assert_eq!(r.outbox[32], refund(&a, 5));
}

#[test]
fn sixty_four_events_pass_and_a_sixty_fifth_aborts() {
    let (mut d, a, c) = setup();
    let r = d.call(&c, &a, "emit_many", (64u8,));
    r.assert_success();
    assert_eq!(r.events.len(), 64);
    d.call(&c, &a, "emit_many", (65u8,))
        .assert_abort(codes::CAP_EXCEEDED);
}

#[test]
fn a_contract_recipient_aborts_minus_9_and_a_panic_minus_8() {
    let (mut d, a, c) = funded();
    d.call(&c, &a, "withdraw_many", (asset(), 1u8, contract_address()))
        .assert_abort(codes::INVALID_RECIPIENT);
    d.call(&c, &a, "fail", ()).assert_abort(codes::PANIC);
}

#[test]
fn reads_after_remove_see_absent() {
    let (mut d, a, c) = setup();
    d.call(&c, &a, "put", (7u64,)).assert_success();
    let r = d.call(&c, &a, "get", ());
    r.assert_success();
    assert_eq!(r.decode_return::<(bool, u64)>(), (true, 7));

    let r = d.call(&c, &a, "remove_then_get", ());
    r.assert_success();
    assert!(!r.decode_return::<bool>());
    assert_eq!(
        d.call(&c, &a, "get", ()).decode_return::<(bool, u64)>(),
        (false, 0)
    );

    let r = d.call(&c, &a, "put_remove_then_get", (9u64,));
    r.assert_success();
    assert!(!r.decode_return::<bool>());
    assert_eq!(
        d.call(&c, &a, "get", ()).decode_return::<(bool, u64)>(),
        (false, 0)
    );

    d.call(&c, &a, "put", (5u64,)).assert_success();
    assert_eq!(
        d.call(&c, &a, "get", ()).decode_return::<(bool, u64)>(),
        (true, 5)
    );
}

#[test]
fn leaves_of_another_width_abort_minus_6() {
    let (mut d, a, c) = setup();
    for len in [0usize, 7, 9] {
        d.set_storage(&c, &[0x01], Some(&std::vec![0u8; len]));
        d.call(&c, &a, "get", ())
            .assert_abort(codes::STORED_VALUE_DECODE);
    }
    d.set_storage(&c, &[0x01], Some(&[0u8; 8]));
    let r = d.call(&c, &a, "get", ());
    r.assert_success();
    assert_eq!(r.decode_return::<(bool, u64)>(), (true, 0));
}

/// A hash of `artifacts/probe.hashes.json`, by member name.
fn hash_of(member: &str) -> Vec<u8> {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let text = std::fs::read_to_string(std::format!("{dir}/artifacts/probe.hashes.json")).unwrap();
    let key = std::format!("\"{member}\":\"");
    let at = text.find(&key).unwrap() + key.len();
    let digits = &text[at..at + 64];
    (0..32)
        .map(|i| u8::from_str_radix(&digits[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

#[test]
fn own_code_hash_is_the_instrumented_hash() {
    let (mut d, a, c) = setup();
    let r = d.call(&c, &a, "own_code_hash", ());
    r.assert_success();
    assert_eq!(r.return_data, hash_of("instrumented_code_hash"));
    assert_ne!(r.return_data, hash_of("code_hash"));
}
