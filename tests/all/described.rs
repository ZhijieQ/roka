//! What a route says of itself: the codes it refuses with, which record it changes, and that it is to go.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, json};

#[derive(Deserialize, Schema)]
struct Which {
    no: String,
}
async fn refuses(_: Reader, Query(which): Query<Which>) -> Result<()> {
    Err(refuse(which.no))
}
async fn looks(_: Reader, Path(_): Path<String>) -> Result<()> {
    Ok(())
}

fn old(goes: &'static str, instead: &'static str) -> App {
    let route = get("/api/old/{name}", PUBLIC, looks).deprecated(goes, instead);
    App::new("old", "0.1.0").module(Module::new("old").routes([route]))
}

#[tokio::test]
async fn a_code_that_the_route_does_not_say_is_a_mistake() {
    let route = get("/api/no", PUBLIC, refuses).refuses(&["sold_out"]);
    let app = App::new("codes", "0.1.0").module(Module::new("codes").routes([route]));
    let nobody = TestApp::start(app, &[]).await.anyone();
    let said = async |no: &str| {
        let answer = nobody.get(&format!("/api/no?no={no}")).await;
        (answer.status, answer.code().to_owned())
    };
    assert_eq!(said("sold_out").await, (422, "sold_out".to_owned()));
    assert_eq!(said("not_found").await, (422, "not_found".to_owned()));
    assert_eq!(said("nobody_said").await, (500, String::new()));
}

#[tokio::test]
async fn the_description_says_the_codes_and_the_record() {
    let app = crate::shop::shop().await;
    let all = app.program.server.describe("shop", "1");
    let codes = |path: &str, method: &str| {
        let no = &all["paths"][path][method]["responses"]["default"]["content"]["application/problem+json"];
        no["schema"]["allOf"][1]["properties"]["code"]["anyOf"][1]["enum"].clone()
    };
    // Those of the operation come by themselves.
    assert_eq!(
        codes("/api/orders/{id}/refund", "post"),
        json!(["done_by_the_same", "order_not_paid"])
    );
    let change = codes("/api/products/{id}", "put");
    let has = |code: &str| change.as_array().unwrap().contains(&json!(code));
    assert!(has("price_not_positive") && has("file_unknown"), "{change}");
    assert_eq!(codes("/api/stores/{id}", "get"), json!(null));

    let parameters = |path: &str, method: &str| {
        let all = all["paths"][path][method]["parameters"].as_array().cloned();
        all.unwrap_or_default()
    };
    let compared = |path: &str, method: &str| {
        let all = parameters(path, method);
        all.iter().any(|p| p["name"] == "If-Match")
    };
    assert!(compared("/api/products/{id}", "put"));
    assert!(!compared("/api/products/{id}", "get"));
    assert!(!compared("/api/stores", "post"));

    // What an answer may say `null` of is there in any case; what is left out never says it.
    let of = |name: &str| &all["components"]["schemas"][name];
    let there = |name: &str, field: &str| {
        let required = of(name)["required"].as_array().unwrap();
        required.contains(&json!(field))
    };
    assert!(there("AccountSeen", "email") && there("AccountSeen", "language"));
    assert!(!there("NewAccount", "email"));
    let link = &of("AccountAdded")["properties"]["link"];
    assert_eq!(
        (&link["type"], there("AccountAdded", "link")),
        (&json!("string"), false)
    );

    // Of which record an id is; of one that is none of the system's nothing is said, nor how the code calls it.
    let product = &all["components"]["schemas"]["products.Product"]["properties"];
    assert_eq!(product["store_id"]["x-of"], "store");
    assert!(!all.to_string().contains("::"), "a name of the code");
    let schemas = all["components"]["schemas"].as_object().unwrap();
    let twice = schemas.keys().find(|name| name.ends_with(char::is_numeric));
    assert_eq!(twice, None, "it stands there twice");
}

#[tokio::test]
async fn an_address_that_is_to_go_says_when_and_what_is_there_instead() {
    let app = TestApp::start(old("2027-06-01", "/api/new/{name}"), &[]).await;
    let nobody = app.anyone();
    let answer = nobody.get("/api/old/a%20b").await;
    assert_eq!(answer.status, 204);
    let headers = &answer.headers;
    assert_eq!(headers["sunset"], "Tue, 01 Jun 2027 00:00:00 GMT");
    assert_eq!(
        headers["link"],
        "</api/new/a%20b>; rel=\"successor-version\""
    );
    let said = app.program.server.describe("old", "1");
    assert_eq!(said["paths"]["/api/old/{name}"]["get"]["deprecated"], true);

    for (goes, instead) in [("June", "/api/new"), ("2027-06-01", "the new one")] {
        let start =
            tokio::spawn(async move { drop(TestApp::start(old(goes, instead), &[]).await) });
        assert!(start.await.is_err(), "{goes} {instead}");
    }
}

#[tokio::test]
async fn a_page_gets_the_interface_with_its_types() {
    // Put together only to be described, it asks for no setting and no database.
    let program = roka::Program::described(shop::app()).await.unwrap();
    let client = program.client().unwrap();
    let refund = client.split("'POST /api/orders/{id}/refund': {").nth(1);
    let refund = refund.unwrap().split("\n  };").next().unwrap();
    for has in [
        "id: Id<\"order\">;",
        "gives: orders.OpenedOrder;",
        "refuses: \"done_by_the_same\" | \"order_not_paid\";",
    ] {
        assert!(refund.contains(has), "{has} is not in {refund}");
    }
    for has in [
        "saw?: number | undefined;",
        "body: ",
        "gives: File;",
        "live: true;",
        "export type AnyCode = ",
        "export namespace orders {\n  ",
        "export const api = {",
    ] {
        assert!(client.contains(has), "{has}");
    }
}

#[tokio::test]
async fn a_module_has_a_client_of_its_own_beside_the_one_of_roka() {
    let program = roka::Program::described(shop::app()).await.unwrap();
    let of = |module: &str| program.client_of(module, "@app/*/api", "@app/kit/api");
    let orders = of("orders").unwrap().unwrap();
    for has in [
        "import type * as roka from '@app/kit/api';",
        "import type * as products from '@app/products/api';",
        "id: roka.Id<\"order\">;",
        "gives: OpenedOrder;",
        "export type OpenedOrder = {",
        "interface $orders {",
        "declare module '@app/kit/api' {\n",
        "  interface Api extends $orders {}\n",
        "export const settings: readonly Omit<roka.SettingSeen, 'set'>[] = [",
    ] {
        assert!(orders.contains(has), "{has} is not in {orders}");
    }
    for not in ["GET /api/products'", "GET /api/me'", "export type AnyCode"] {
        assert!(!orders.contains(not), "{not}");
    }
    let rokas = program.client_of_roka().unwrap();
    for has in [
        "'GET /api/me': {",
        "export type AnyCode = ",
        "export type Money = ",
        "export const api = {",
    ] {
        assert!(rokas.contains(has), "{has}");
    }
    for not in ["OpenedOrder", "'GET /api/orders", "'GET /api/products"] {
        assert!(!rokas.contains(not), "{not}");
    }
    let no = of("nothing").unwrap_err().to_string();
    assert!(no.contains("there is no module called nothing: "), "{no}");
}

#[tokio::test]
async fn two_modules_may_each_have_a_type_of_one_name() {
    mod first {
        #[derive(serde::Serialize, roka::prelude::Schema)]
        pub(super) struct Line {
            pub at: String,
        }
    }
    mod second {
        #[derive(serde::Serialize, roka::prelude::Schema)]
        pub(super) struct Line {
            pub by: String,
        }
    }
    async fn one(_: Reader) -> Result<Json<first::Line>> {
        Err(Refusal::not_found().into())
    }
    async fn other(_: Reader) -> Result<Json<second::Line>> {
        Err(Refusal::not_found().into())
    }
    let app = App::new("lines", "0.1.0")
        .module(Module::new("first").routes([get("/api/first", PUBLIC, one)]))
        .module(Module::new("second").routes([get("/api/second", PUBLIC, other)]));
    let program = roka::Program::described(app).await.unwrap();
    let all = program.client().unwrap();
    assert!(all.contains("gives: first.Line;") && all.contains("gives: second.Line;"));
    let second = program.client_of("second", "@app/*/api", "@app/kit/api");
    let second = second.unwrap().unwrap();
    assert!(second.contains("gives: Line;") && second.contains("  by: string;"));
}

#[tokio::test]
async fn two_types_of_one_name_are_told_apart_by_whoever_wrote_them() {
    mod coming {
        #[derive(serde::Serialize, roka::prelude::Schema)]
        pub(super) struct Seen {
            pub at: String,
        }
    }
    mod going {
        #[derive(serde::Serialize, roka::prelude::Schema)]
        pub(super) struct Seen {
            pub by: String,
        }
        #[derive(serde::Serialize, roka::prelude::Schema)]
        #[schema(name = "SeenGoing")]
        pub(super) struct Named {
            pub by: String,
        }
    }
    /// What it says of itself.
    #[derive(serde::Serialize, roka::prelude::Schema)]
    struct Both {
        /// The one that came first.
        first: coming::Seen,
        /// The one that came last.
        #[serde(skip_serializing_if = "Option::is_none")]
        last: Option<coming::Seen>,
    }
    async fn both(_: Reader) -> Result<Json<Both>> {
        Err(Refusal::not_found().into())
    }
    async fn comes(_: Reader) -> Result<Json<coming::Seen>> {
        Err(Refusal::not_found().into())
    }
    async fn goes(_: Reader) -> Result<Json<going::Seen>> {
        Err(Refusal::not_found().into())
    }
    async fn named(_: Reader) -> Result<Json<going::Named>> {
        Err(Refusal::not_found().into())
    }
    let client = async |route| {
        let routes = [get("/api/comes", PUBLIC, comes), route];
        let app = App::new("seen", "0.1.0").module(Module::new("seen").routes(routes));
        roka::Program::described(app).await?.client()
    };
    let no = client(get("/api/goes", PUBLIC, goes)).await.unwrap_err();
    // The program does not start with them.
    let said = "GET /api/goes: there is another type called Seen, which is not the same";
    assert!(no.to_string().contains(said), "{no}");
    let all = client(get("/api/goes", PUBLIC, named)).await.unwrap();
    assert!(all.contains("export type Seen = ") && all.contains("export type SeenGoing = "));
    // What a field is for stands at the field, and makes no other type of it.
    let all = client(get("/api/both", PUBLIC, both)).await.unwrap();
    assert!(
        all.contains("/** The one that came first. */ first: Seen;"),
        "{all}"
    );
    assert!(all.contains("/** The one that came last. */ last?: Seen | undefined;"));
}

#[tokio::test]
async fn the_description_is_read_where_it_runs_by_whom_the_system_says() {
    let developing = TestApp::start(shop::app(), &[]).await;
    let all = developing.anyone().get("/api/openapi.json").await.ok();
    assert!(all["paths"]["/api/orders/{id}"]["get"].is_object());
    let page = developing.anyone().get("/api/openapi").await;
    assert_eq!(page.status, 200);
    let production = [
        ("APP_ENVIRONMENT", "production"),
        ("APP_CLOCK", ""),
        ("APP_PUBLIC_URL", "https://shop.example.com"),
    ];
    let app = TestApp::start(shop::app(), &production).await;
    app.anyone()
        .get("/api/openapi.json")
        .await
        .refused(404, "not_found");
    let app = TestApp::start(shop::app().interface(SIGNED_IN), &production).await;
    app.anyone()
        .get("/api/openapi.json")
        .await
        .refused(401, "not_signed_in");
}

/// Whoever calls the interface finds each code it says in the guide: those Roka's own routes refuse with.
#[tokio::test]
async fn every_code_the_description_says_is_in_the_guide() {
    let own = roka::Program::described(App::new("own", "0.1.0")).await;
    let all = own.unwrap().server.describe("own", "1");
    // Those any address may say, and those each says of its own.
    let mut lists = vec![&all["components"]["schemas"]["AnyCode"]];
    let mut left = vec![&all["paths"]];
    while let Some(one) = left.pop() {
        // A glance has a code too, which is no refusal: only that of a problem goes on from the codes any address may say.
        if one.pointer("/properties/code/anyOf/0/$ref").is_some() {
            lists.extend(one.pointer("/properties/code/anyOf/1"));
        }
        left.extend(one.as_object().into_iter().flat_map(|all| all.values()));
        left.extend(one.as_array().into_iter().flatten());
    }
    let codes = lists.iter().map(|one| one["enum"].as_array().unwrap());
    let mut codes: std::collections::BTreeSet<_> =
        codes.flatten().map(|code| code.as_str().unwrap()).collect();
    for one in ["not_signed_in", "login_failed"] {
        assert!(codes.contains(one), "{codes:?}");
    }
    let guide = std::fs::read_to_string("../guide/calling.md").unwrap();
    codes.retain(|code| !guide.contains(&format!("`{code}`")));
    assert!(codes.is_empty(), "not in guide/calling.md: {codes:?}");
}
