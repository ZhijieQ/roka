//! The addresses of a system as calls of gRPC, for programs others make a client for from a `.proto`. A call becomes the request of
//! its address and goes through the same door, so who may, what is checked, what comes twice and what is written down are its own.
//!
//! The `.proto` is made from the routes and kept in the project, for it is where the numbers of the fields stand: the command `proto`
//! writes it, and a program whose routes say something else does not begin.

mod asks;
mod call;
mod file;
mod shape;
mod status;
mod told;
mod turn;

use std::sync::Arc;

pub use asks::{Refused, answered, asked, read, request};

use anyhow::{Context as _, anyhow, ensure};
use axum::{Router, extract::Request, http::header, middleware::Next, routing::get};
use roka_core::Access;
use roka_web::{Module, Server};
use serde_json::Value;

/// Where the file is told, to whom the description of the interface is.
pub(crate) const AT: &str = "/api/grpc.proto";

/// What is called in gRPC, and the file it is described in: `Grpc::new(include_str!("../shop.proto"))`.
#[derive(Clone, Copy, Debug)]
pub struct Grpc {
    proto: &'static str,
    others: &'static [&'static str],
}

/// A `.proto` anew, with the numbers that are there already.
#[derive(Debug)]
pub struct Written {
    pub proto: String,
    /// What there was and is not any more, or is another thing: whoever has a client made of it comes to harm.
    pub broken: Vec<String>,
}

/// What of the file `before` is not there any more in `now`, or is another thing.
pub fn broken(before: &str, now: &str) -> anyhow::Result<Vec<String>> {
    let read = |text| file::read(text).map_err(|why| anyhow!(why));
    Ok(file::broken(&read(before)?, &read(now)?))
}

impl Grpc {
    /// `proto`: the file as the command `proto` wrote it; an empty one before it did.
    pub const fn new(proto: &'static str) -> Self {
        Self { proto, others: &[] }
    }

    /// The modules of Roka that can be called too (`accounts`, `permissions`); of itself only those of the system can.
    #[must_use]
    pub const fn with(self, modules: &'static [&'static str]) -> Self {
        Self {
            others: modules,
            ..self
        }
    }

    fn shape(
        &self,
        name: &str,
        server: &Server,
        described: &Value,
    ) -> anyhow::Result<shape::Shape> {
        let modules: Vec<_> = server.own().iter().chain(self.others).copied().collect();
        let shape = shape::of(name, described, &modules)
            .map_err(|why| anyhow!("the interface does not go into a .proto:\n{why}"))?;
        for other in self.others {
            let service = format!("{}Service", shape::pascal(other));
            ensure!(
                shape.services.iter().any(|one| one.name == service),
                "Grpc::with: there is no module called {other} with an address that takes and gives JSON"
            );
        }
        Ok(shape)
    }

    /// The file as it is now, with the numbers of `kept`: those of the file the program was built with where nothing is said.
    pub fn written(
        &self,
        server: &Server,
        name: &str,
        kept: Option<&str>,
    ) -> anyhow::Result<Written> {
        let kept = file::read(kept.unwrap_or(self.proto)).map_err(|why| anyhow!(why))?;
        let mut shape = self.shape(name, server, &server.describe(name, ""))?;
        file::number(&mut shape, &kept);
        Ok(Written {
            broken: file::broken(&kept, &file::as_kept(&shape)),
            proto: file::written(&shape),
        })
    }

    /// Answers calls before the addresses are looked for; refuses where the file says something else than the routes do.
    pub fn around(
        &self,
        server: &Arc<Server>,
        name: &str,
        router: Router,
    ) -> anyhow::Result<Router> {
        let kept = file::read(self.proto)
            .map_err(|why| anyhow!(why))
            .context("the .proto")?;
        let mut shape = self.shape(name, server, &server.describe(name, ""))?;
        file::number(&mut shape, &kept);
        let differs = file::differs(&kept, &file::as_kept(&shape));
        ensure!(
            differs.is_empty(),
            "the .proto is not as the routes are; `{name} proto <file>` writes it anew:\n{}",
            differs.join("\n")
        );
        let calls = Arc::new(call::Calls::new(
            shape,
            server.clone(),
            router.clone(),
            name,
        ));
        Ok(router.layer(axum::middleware::from_fn(
            move |request: Request, next: Next| {
                let calls = calls.clone();
                async move {
                    if call::is_call(request.headers()) {
                        calls.answer(request).await
                    } else {
                        next.run(request).await
                    }
                }
            },
        )))
    }

    /// The address the file is told at.
    pub fn module(&self, told: Access) -> Module {
        let proto = self.proto;
        let router = Router::new().route(
            AT,
            get(move || async move { ([(header::CONTENT_TYPE, "text/plain")], proto) }),
        );
        Module::new("grpc").axum(told, router)
    }
}
