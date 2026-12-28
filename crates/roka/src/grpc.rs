//! gRPC: what the system answers in it ([`crate::App::grpc`]), and other systems asked in it.

use std::time::Duration;

pub use prost;
pub use roka_grpc::{Grpc, Refused, Written, answered, asked, read, request};

use prost::Message;
use roka_calls::Twice;
use roka_core::Result;

use crate::partners::{self, Asks, Partner};

/// Calls a method of a partner (`/crm.CustomersService/GetCustomer`) with a message made from its `.proto`, through all that watches
/// a partner: its key, its breaker, how long it may take, what answers in its place. It is told how long is waited for it. What it
/// refuses is given back to go on with; `??` passes it on.
pub async fn ask<A: Message + Default>(
    from: &impl Asks,
    partner: &Partner,
    twice: Twice<'_>,
    method: &str,
    message: &impl Message,
) -> Result<std::result::Result<A, Refused>> {
    let mut call = request(method, message)?;
    let left = from.left().unwrap_or(Duration::MAX).min(partner.within);
    let within = format!("{}m", left.as_millis().clamp(1, 99_999_999));
    call.headers_mut().insert("grpc-timeout", within.parse()?);
    partners::ask(from, partner, twice, call, |answer| {
        read(partner.name, &answer)
    })
    .await
}
