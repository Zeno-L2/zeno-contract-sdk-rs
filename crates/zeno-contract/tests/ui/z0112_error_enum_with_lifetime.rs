#![allow(unused)]

use zeno_contract::prelude::*;

#[contract]
mod m {
    use super::*;

    #[contract_error]
    pub enum Error<'a> {
        /// The name is taken.
        Taken { name: &'a str } = 1,
    }
}

fn main() {}
