#![allow(unused)]

use zeno_contract::prelude::*;

#[contract]
mod m {
    use super::*;

    #[storage(0x01)]
    const BALANCES: Item<u64> = Item::new();

    #[storage(0x02)]
    const Balances: Item<u64> = Item::new();
}

fn main() {}
