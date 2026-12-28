//! Stores put up products, customers sign up and order them. Each store is run by a manager, who takes on clerks.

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

/// What a store shows of itself: its first products, for whoever comes by.
const STORE_FRONT: Known = Known {
    id: "store_front",
    question: include_str!("store_front.graphql"),
};

/// The whole system, for `main` and for the tests.
pub fn app() -> App {
    system().grpc(Grpc::new(include_str!("../shop.proto")))
}

/// The same without gRPC: for a test that puts routes of its own beside, of which the `.proto` says nothing.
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
