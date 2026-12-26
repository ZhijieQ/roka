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
        .inbound(orders::payments())
        .inbound(customers::mail_reports())
        .seed("demo", demo::demo)
        .words("en", ENGLISH)
        .words("zh", CHINESE)
}

/// What the shop says to its customers, in each language it speaks.
const ENGLISH: &[(&str, &str)] = &[
    ("shop.order_paid", "Your order {order} is paid."),
    (
        "shop.order_unpaid",
        "Order {order}, placed {at}, is not paid yet.",
    ),
    ("shop.receipt.subject", "Your receipt"),
    (
        "shop.receipt.text",
        "You paid {amount} {currency} for order {order}.",
    ),
];
const CHINESE: &[(&str, &str)] = &[
    ("shop.order_paid", "你的订单 {order} 已付款。"),
    ("shop.order_unpaid", "{at} 下的订单 {order} 还没有付款。"),
    ("shop.receipt.subject", "你的收据"),
    (
        "shop.receipt.text",
        "订单 {order} 付了 {amount} {currency}。",
    ),
];
