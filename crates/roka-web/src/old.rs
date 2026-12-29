//! An address that is to go ([`crate::Route::deprecated`]): each answer says when, and what is there instead.

use std::sync::LazyLock;

use axum::{
    http::{HeaderValue, header},
    response::Response,
};
use jiff::civil::Date;
use opentelemetry::{KeyValue, global, metrics::Counter};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use roka_core::Caller;

/// Who still asks for what is to go.
static ASKED: LazyLock<Counter<u64>> = LazyLock::new(|| {
    global::meter("app")
        .u64_counter("app.http.deprecated")
        .with_unit("{request}")
        .with_description("Requests for addresses that are to go, by who asks: people, or a key.")
        .build()
});

#[derive(Clone, Copy, Debug)]
pub(crate) struct Old {
    pub goes: &'static str,
    pub instead: &'static str,
}

impl Old {
    /// The day as headers write it (RFC 9110, 5.6.7).
    fn day(self) -> Result<HeaderValue, String> {
        let day: Result<Date, _> = self.goes.parse();
        let day = day.map_err(|_| format!("it goes on {:?}, which is no day", self.goes))?;
        let said = day.strftime("%a, %d %b %Y 00:00:00 GMT").to_string();
        HeaderValue::from_str(&said).map_err(|wrong| wrong.to_string())
    }

    pub fn wrong(self) -> Option<String> {
        let address = self.instead.starts_with('/').then_some(());
        let address = address.ok_or("deprecated(…) says which address is there instead".to_owned());
        address.and_then(|()| self.day()).err()
    }

    pub fn asked(route: &str, caller: &Caller) {
        let by = caller
            .key
            .map_or_else(|| "people".to_owned(), |key| key.to_string());
        let route = KeyValue::new("route", route.to_owned());
        ASKED.add(1, &[route, KeyValue::new("by", by)]);
    }

    /// `Sunset` (RFC 8594), and the other address with what stood in this one.
    pub fn tell(self, response: &mut Response, path: &[(String, String)]) {
        let headers = response.headers_mut();
        if let Ok(day) = self.day() {
            headers.insert("sunset", day);
        }
        let instead = path
            .iter()
            .fold(self.instead.to_owned(), |all, (name, value)| {
                let value = utf8_percent_encode(value, NON_ALPHANUMERIC).to_string();
                all.replace(&format!("{{{name}}}"), &value)
            });
        // One that takes something else has to be read about.
        let link =
            (!instead.contains('{')).then(|| format!("<{instead}>; rel=\"successor-version\""));
        if let Some(link) = link.and_then(|link| HeaderValue::from_str(&link).ok()) {
            headers.append(header::LINK, link);
        }
    }
}
