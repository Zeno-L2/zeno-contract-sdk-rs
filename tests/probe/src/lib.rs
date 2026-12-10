//! A contract whose methods each exercise one SDK rule, so its tests
//! check the rule against zeno-exec.
#![no_std]

use zeno_contract::prelude::*;

#[contract]
mod probe {
    use super::*;

    /// One value for the read tests.
    #[storage(0x01)]
    const SLOT: Item<u64> = Item::new();

    /// One event per `emit_many` step.
    #[event]
    pub struct Ping {
        pub n: u8,
    }

    /// Claims the whole attached deposit.
    #[on_deposit]
    pub fn deposit(ctx: &mut Ctx) {
        if let Some(attached) = ctx.deposit() {
            ctx.claim_deposit(attached.amount);
        }
    }

    /// Saves `v` in the slot.
    #[method]
    pub fn put(ctx: &mut Ctx, v: u64) {
        SLOT.save(ctx, &v);
    }

    /// Whether the slot holds a value, and the value or 0.
    #[method(returns(present, value))]
    pub fn get(ctx: &Ctx) -> (bool, u64) {
        match SLOT.may_load(ctx) {
            Some(v) => (true, v),
            None => (false, 0),
        }
    }

    /// Removes the slot, then reads it in the same call.
    #[method(returns(present))]
    pub fn remove_then_get(ctx: &mut Ctx) -> bool {
        SLOT.remove(ctx);
        SLOT.may_load(ctx).is_some()
    }

    /// Saves `v`, removes the slot, then reads it in the same call.
    #[method(returns(present))]
    pub fn put_remove_then_get(ctx: &mut Ctx, v: u64) -> bool {
        SLOT.save(ctx, &v);
        SLOT.remove(ctx);
        SLOT.may_load(ctx).is_some()
    }

    /// Claims `first`, then `second`, of the attached deposit.
    #[method(payable)]
    pub fn claim_twice(ctx: &mut Ctx, first: U256, second: U256) {
        ctx.claim_deposit(first);
        ctx.claim_deposit(second);
    }

    /// Registers `count` withdrawals of 1 of `asset` to `to`.
    #[method]
    pub fn withdraw_many(ctx: &mut Ctx, asset: AssetId, count: u8, to: L1Address) {
        for _ in 0..count {
            ctx.withdraw(to, asset, U256::from(1u64));
        }
    }

    /// Emits `count` `Ping` events.
    #[method]
    pub fn emit_many(ctx: &mut Ctx, count: u8) {
        for n in 0..count {
            ctx.emit(Ping { n });
        }
    }

    /// Panics.
    #[method]
    pub fn fail(_ctx: &Ctx) {
        panic!("probe");
    }

    /// `ctx.code_hash()`.
    #[method(returns(code_hash))]
    pub fn own_code_hash(ctx: &Ctx) -> CodeHash {
        ctx.code_hash()
    }
}

#[cfg(test)]
mod tests;
