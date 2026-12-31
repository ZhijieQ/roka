// https://doc.rust-lang.org/reference/attributes/limits.html: 128 where nothing is said, and what Roka takes of it shows here first
#![recursion_limit = "72"]

mod customers;
mod demo;
pub mod orders;
pub mod products;
pub mod stores;

use roka::{
    graphql::{Graphql, Known},
    grpc::Grpc,
    prelude::*,
};

const STORE_FRONT: Known = Known {
    id: "store_front",
    question: include_str!("store_front.graphql"),
};

pub fn app() -> App {
    system().grpc(Grpc::new(include_str!("../shop.proto")))
}

pub fn system() -> App {
    App::new("shop", env!("CARGO_PKG_VERSION"))
        .migrations(migrations!("migrations"))
        .module(stores::module())
        .module(products::module())
        .module(orders::module())
        .module(customers::module())
        .graphql(Graphql::new().known(&[STORE_FRONT]))
        .seed("demo", demo::demo)
}
