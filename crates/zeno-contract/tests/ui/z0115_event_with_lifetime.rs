#![allow(unused)]

use zeno_contract::prelude::*;

#[contract]
mod m {
    use super::*;

    #[event]
    pub struct Ev<'a> {
        pub text: &'a str,
    }
}

fn main() {}
