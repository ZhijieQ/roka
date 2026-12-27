//! Stores put up products, customers sign up and order them. Each store is run by a manager, who takes on clerks.

mod customers;
mod demo;
pub mod orders;
pub mod products;
pub mod stores;

use roka::prelude::*;
// What makes the features of the libraries the same for every build; nothing of it is called.
use roka_hack as _;

/// The whole system, for `main` and for the tests.
pub fn app() -> App {
    App::new("shop", env!("CARGO_PKG_VERSION"))
        .migrations(migrations!("migrations"))
        .module(stores::module())
        .module(products::module())
        .module(orders::module())
        .module(customers::module())
        .seed("demo", demo::demo)
}
