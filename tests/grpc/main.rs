//! The shop called by what others wrote: their tools read its `.proto`, and what they make of it is sent by their client. A call does
//! what the address does, for the same people, and is refused as it is. The other way round too: a partner that speaks gRPC is asked
//! as any other.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a test stops where something is not as it should be"
)]

use std::{sync::LazyLock, time::Duration};

use prost::Message;
use prost_reflect::{DescriptorPool, DynamicMessage, MethodDescriptor, SerializeOptions};
use roka::{
    EnvSetting, Program,
    grpc::{self as roka_grpc, Grpc},
    outside::Answers,
    partners::{Asked, No, Partner, Twice},
    prelude::*,
};
use roka_hack as _;
use roka_testing::{TestApp, Value, json};
use tokio::{net::TcpListener, sync::watch};
use tonic::{Code, Request as Call, Status, metadata::MetadataMap, transport::Channel};
use tonic_types::StatusExt as _;

mod bytes;
#[path = "../all/open_shop.rs"]
mod open_shop;
mod swift;
#[path = "../all/until.rs"]
mod until;

use open_shop::{open_store, order, shop};

const PROTO: &str = include_str!("../../examples/shop/shop.proto");
const SOON: Duration = Duration::from_secs(10);

/// What the file says, as others read it.
static SAID: LazyLock<DescriptorPool> = LazyLock::new(|| {
    let files = protox::compile(["shop.proto"], ["../examples/shop"]).unwrap();
    DescriptorPool::from_file_descriptor_set(files).unwrap()
});

fn method(called: &str) -> MethodDescriptor {
    let (service, name) = called.split_once('/').unwrap();
    let service = SAID.get_service_by_name(&format!("shop.{service}"));
    service
        .unwrap()
        .methods()
        .find(|one| one.name() == name)
        .unwrap()
}

fn written(called: &str, message: Value) -> Vec<u8> {
    let message = DynamicMessage::deserialize(method(called).input(), message);
    message.unwrap().encode_to_vec()
}

fn read(called: &str, answer: &[u8]) -> Value {
    let read = DynamicMessage::decode(method(called).output(), answer).unwrap();
    let as_it_is = SerializeOptions::new()
        .skip_default_fields(false)
        .stringify_64_bit_integers(false)
        .use_proto_field_name(true);
    read.serialize_with_options(serde_json::value::Serializer, &as_it_is)
        .unwrap()
}

struct Served {
    at: String,
    by: Channel,
    _stop: watch::Sender<bool>,
}

async fn served(app: &TestApp) -> Served {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = format!("http://{}", listener.local_addr().unwrap());
    let (stop, stops) = watch::channel(false);
    let comes = roka::web::Comes {
        direct: false,
        http2: app.program.by_http2(),
    };
    let router = app.program.router().unwrap();
    tokio::spawn(roka::web::serve(listener, router, stops, SOON, comes));
    let to = Channel::from_shared(at.clone()).unwrap();
    Served {
        by: to.connect_lazy(),
        at,
        _stop: stop,
    }
}

impl Served {
    async fn client(&self) -> tonic::client::Grpc<Channel> {
        let mut client = tonic::client::Grpc::new(self.by.clone());
        client.ready().await.unwrap();
        client
    }
    async fn sends(
        &self,
        at: &str,
        call: Call<Vec<u8>>,
    ) -> Result<tonic::Response<Vec<u8>>, Status> {
        let mut client = self.client().await;
        client
            .unary(call, at.parse().unwrap(), bytes::AsTheyAre)
            .await
    }
    /// Calls a method, `OrdersService/PostOrders`: the message and the answer as others show them in JSON.
    async fn call(
        &self,
        called: &str,
        message: Value,
        headers: &[(&'static str, &str)],
    ) -> Result<(Value, MetadataMap), Status> {
        let call = with(written(called, message), headers);
        let (headers, answer, _) = self
            .sends(&format!("/shop.{called}"), call)
            .await?
            .into_parts();
        Ok((read(called, &answer), headers))
    }
    /// The same, where all that counts is what it answers.
    async fn asks(&self, key: &str, called: &str, message: Value) -> Result<Value, Status> {
        let key = format!("Bearer {key}");
        let headers = [("authorization", key.as_str())];
        self.call(called, message, &headers)
            .await
            .map(|(answer, _)| answer)
    }
}

/// A program with a key of its own: the key, and its account.
async fn key(app: &TestApp, name: &str) -> (String, String) {
    let admin = app.admin().await;
    let new = json!({"kind": "program", "username": name});
    let made = admin.post("/api/accounts", new).await.ok();
    let account = made["account"]["id"].as_str().unwrap().to_owned();
    let new = json!({"name": name, "until": app.now() + jiff::SignedDuration::from_hours(24)});
    let at = format!("/api/accounts/{account}/keys");
    let key = admin.post(&at, new).await.ok();
    (key["secret"].as_str().unwrap().to_owned(), account)
}

fn with(message: Vec<u8>, headers: &[(&'static str, &str)]) -> Call<Vec<u8>> {
    let mut call = Call::new(message);
    for (name, value) in headers {
        call.metadata_mut().insert(*name, value.parse().unwrap());
    }
    call
}

/// The status of a refusal, and the code of the address with it.
#[track_caller]
fn refused<T: std::fmt::Debug>(answer: Result<T, Status>) -> (Code, String, Status) {
    let status = answer.unwrap_err();
    let info = status.get_details_error_info();
    let reason = info.map(|info| info.reason).unwrap_or_default();
    (status.code(), reason, status)
}

/// The first field that is wrong, and why.
fn wrong(status: &Status) -> (String, String) {
    let all = status.get_details_bad_request().unwrap().field_violations;
    let first = all.into_iter().next().unwrap();
    (first.field, first.reason)
}

fn one(id: &str) -> Value {
    json!({"id": id})
}

#[tokio::test]
async fn a_call_does_what_the_address_does() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 20).await;
    let (ann, account) = key(&app, "ann").await;
    let on = served(&app).await;
    let bearer = format!("Bearer {ann}");
    let ways = |more: (&'static str, &'static str)| [("authorization", bearer.as_str()), more];

    let place = async || {
        let body = json!({"body": order(&store, &product, 2)});
        let ways = ways(("idempotency-key", "one"));
        on.call("OrdersService/PostOrders", body, &ways)
            .await
            .unwrap()
    };
    let (placed, headers) = place().await;
    assert!(headers.get("idempotent-replayed").is_none());
    let (again, headers) = place().await;
    assert!(headers.get("idempotent-replayed").is_some());
    assert_eq!(again, placed);
    let id = placed["order"]["id"].as_str().unwrap();
    assert_eq!(placed["order"]["customer_id"], account);

    let got = on.asks(&ann, "OrdersService/GetOrdersId", one(id)).await;
    let mut got = got.unwrap();
    let who = app.anyone().with_key(&ann);
    let told = who.get(&format!("/api/orders/{id}")).await.ok();
    // What there is none of is an empty list here, and is not said there.
    for one in got["order"]["can"].as_array_mut().unwrap() {
        for none in ["others", "without"] {
            assert_eq!(one.as_object_mut().unwrap().remove(none), Some(json!([])));
        }
    }
    let of = |all: &Value| {
        let mut all = all.clone();
        let fields = all.as_object_mut().unwrap();
        fields.retain(|_, value| !value.is_null());
        all
    };
    assert_eq!(of(&got["order"]), of(&told["order"]));
    assert_eq!(got["lines"], told["lines"]);
    assert_eq!(
        got["order"]["total"],
        json!({"amount": 2500, "currency": "EUR"})
    );

    let some = json!({"limit": 1, "status": "placed,paid"});
    let listed = on
        .asks(&ann, "OrdersService/ListOrder", some)
        .await
        .unwrap();
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);
    assert_eq!(listed["data"][0]["id"], id);

    const CANCEL: &str = "OrdersService/OrderCancel";
    let tried = on.call(CANCEL, one(id), &ways(("try", "true"))).await;
    let (code, reason, _) = refused(tried);
    assert_eq!(
        (code, reason.as_str()),
        (Code::InvalidArgument, "cannot_be_tried")
    );
    let done = on
        .call(CANCEL, one(id), &ways(("idempotency-key", "two")))
        .await;
    assert_eq!(done.unwrap().0["status"], "cancelled");
    // By HTTP/1.1 and in JSON it goes on at the same port.
    let http = reqwest::get(format!("{}/api/stores", on.at)).await.unwrap();
    assert_eq!(
        http.json::<Value>().await.unwrap()["data"][0]["name"],
        "Corner"
    );
}

#[tokio::test]
async fn what_is_not_said_is_not_taken_for_nothing_and_a_version_seen_is_held_to() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 20).await;
    let (boss, account) = key(&app, "boss").await;
    app.grant(&account, "store_manager", Some(("store", &store)))
        .await;
    let on = served(&app).await;
    let bearer = format!("Bearer {boss}");
    let change = async |stock: Value| {
        let mut body = json!({"name": "Black tea", "price": {"amount": 900, "currency": "EUR"}, "published": false});
        if !stock.is_null() {
            body["stock"] = stock;
        }
        let whole = json!({"id": product, "body": body});
        let ways = [("authorization", bearer.as_str()), ("if-match", "\"1\"")];
        on.call("ProductsService/PutProductsId", whole, &ways).await
    };
    let (code, reason, status) = refused(change(Value::Null).await);
    assert_eq!(
        (code, reason.as_str()),
        (Code::InvalidArgument, "input_invalid")
    );
    assert_eq!(wrong(&status).0, "stock");
    let (changed, _) = change(json!(0)).await.unwrap();
    let now = [
        &changed["stock"],
        &changed["published"],
        &changed["version"],
    ];
    assert_eq!(now, [&json!(0), &json!(false), &json!(2)]);
    let (code, reason, _) = refused(change(json!(1)).await);
    assert_eq!(
        (code, reason.as_str()),
        (Code::Aborted, "changed_meanwhile")
    );
    let ways = [("authorization", bearer.as_str())];
    let gone = on
        .call("ProductsService/DeleteProductsId", one(&product), &ways)
        .await;
    let (nothing, headers) = gone.unwrap();
    assert_eq!(nothing, json!({}));
    assert_eq!(headers.get("answer").unwrap(), "none");
}

#[tokio::test]
async fn what_the_address_refuses_the_call_refuses_with_all_that_is_told() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 200).await;
    let (ann, _) = key(&app, "ann").await;
    let (bob, _) = key(&app, "bob").await;
    let on = served(&app).await;
    let bearer = format!("Bearer {ann}");
    let keyed = async |called: &str, message: Value, key: &str| {
        let ways = [("authorization", bearer.as_str()), ("idempotency-key", key)];
        on.call(called, message, &ways).await
    };
    let place = async |quantities: &[i32], key: &str| {
        let mut body = order(&store, &product, 1);
        let line = body["lines"][0].clone();
        let lines = quantities.iter().map(|n| {
            let mut line = line.clone();
            line["quantity"] = json!(n);
            line
        });
        body["lines"] = lines.collect();
        keyed("OrdersService/PostOrders", json!({"body": body}), key).await
    };
    let (hers, _) = place(&[1], "1").await.unwrap();
    let hers = hers["order"]["id"].as_str().unwrap();

    const GET: &str = "OrdersService/GetOrdersId";
    let (code, reason, _) = refused(on.call(GET, one(hers), &[]).await);
    assert_eq!(
        (code, reason.as_str()),
        (Code::Unauthenticated, "not_signed_in")
    );
    let (code, ..) = refused(on.asks(&bob, GET, one(hers)).await);
    assert_eq!(code, Code::NotFound);
    let paid = keyed("OrdersService/OrderPayment", one(hers), "2").await;
    let (code, _, status) = refused(paid);
    assert_eq!(code, Code::PermissionDenied);
    let info = status.get_details_error_info().unwrap();
    assert_eq!(info.domain, "shop");
    assert_eq!(info.metadata["problem.permission"], "orders.take_payment");
    assert_eq!(info.metadata["problem.status"], "403");

    let (code, _, status) = refused(place(&[0], "3").await);
    assert_eq!(code, Code::InvalidArgument);
    let (field, why) = wrong(&status);
    assert_eq!(
        (field.as_str(), why.as_str()),
        ("lines.0.quantity", "too_small")
    );
    let (code, reason, status) = refused(place(&[30, 30], "4").await);
    assert_eq!(
        (code, reason.as_str()),
        (Code::FailedPrecondition, "too_many_items")
    );
    let info = status.get_details_error_info().unwrap();
    assert_eq!(info.metadata["most"], "50");
}

/// As a client of another day has it: with a field more.
#[derive(Clone, PartialEq, Message)]
struct Newer {
    #[prost(string, optional, tag = "1")]
    id: Option<String>,
    #[prost(string, optional, tag = "77")]
    why: Option<String>,
}

#[tokio::test]
async fn what_nobody_knows_is_refused_and_not_left_out() {
    let app = shop().await;
    let on = served(&app).await;
    let more = Newer {
        id: Some(uuid::Uuid::nil().to_string()),
        why: Some("audit".to_owned()),
    };
    let call = async |at: &str| on.sends(at, Call::new(more.encode_to_vec())).await;
    let (code, _, status) = refused(call("/shop.StoresService/GetStoresId").await);
    assert_eq!(code, Code::InvalidArgument);
    let (field, why) = wrong(&status);
    assert_eq!((field.as_str(), why.as_str()), ("#77", "unknown"));
    for none in ["/shop.StoresService/Sell", "/other.Service/Get", "/"] {
        let (code, ..) = refused(call(none).await);
        assert_eq!(code, Code::Unimplemented, "{none}");
    }
}

#[tokio::test]
async fn nobody_works_for_a_caller_who_waits_no_longer() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 20).await;
    let (ann, _) = key(&app, "ann").await;
    let who = app.anyone().with_key(&ann);
    let placed = who.post("/api/orders", order(&store, &product, 1)).await;
    let id = placed.ok()["order"]["id"].as_str().unwrap().to_owned();
    let db = app.owner_connection().await;
    let lock = format!("BEGIN; SELECT FROM shop.orders WHERE id = '{id}' FOR UPDATE");
    db.batch_execute(&lock).await.unwrap();

    let mut call = roka_grpc::request("/shop.OrdersService/OrderCancel", &Id::of(&id)).unwrap();
    let headers = [
        ("authorization", format!("Bearer {ann}")),
        ("idempotency-key", "one".to_owned()),
        ("grpc-timeout", "300m".to_owned()),
    ];
    for (name, value) in headers {
        call.headers_mut().insert(name, value.parse().unwrap());
    }
    let begun = std::time::Instant::now();
    let answer = tower::ServiceExt::oneshot(app.router(), call.map(axum::body::Body::from));
    let (answer, ()) = tokio::join!(answer, until::stand_waiting(&app, 1));
    let answer = answer.unwrap();
    assert!(begun.elapsed() < Duration::from_secs(3));
    assert_eq!(answer.headers()["grpc-status"], "4");
    // The lock is held still, and yet nobody stands before it: the database gave up as well.
    let waits = "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'";
    until::holds("that nothing waits in the database", async || {
        db.query_one(waits, &[]).await.unwrap().get::<_, i64>(0) == 0
    })
    .await;
    db.batch_execute("ROLLBACK").await.unwrap();
    let still = who.get(&format!("/api/orders/{id}")).await.ok();
    assert_eq!(still["order"]["status"], "placed");
}

#[tokio::test]
async fn what_changes_is_told_again_until_it_is_not_his_to_see() {
    const LIVE: &str = "OrdersService/PostOrdersFormLive";
    let app = shop().await;
    let (manager, store, product) = open_store(&app, "manager@example.com", 20).await;
    let (ann, account) = key(&app, "ann").await;
    let on = served(&app).await;
    let asked = written(LIVE, json!({"given_store_id": store}));
    let call = with(asked, &[("authorization", &format!("Bearer {ann}"))]);
    let at = format!("/shop.{LIVE}").parse().unwrap();
    let mut client = on.client().await;
    let live = client.server_streaming(call, at, bytes::AsTheyAre).await;
    let mut live = live.unwrap().into_inner();
    let mut sold = async || {
        let next = tokio::time::timeout(SOON, live.message()).await.unwrap();
        next.map(|form| {
            let form = read(LIVE, &form.unwrap());
            let named = |all: &Value, name: &str| {
                let all = all["fields"].as_array().unwrap();
                all.iter().find(|one| one["name"] == name).unwrap().clone()
            };
            let product = named(&named(&form, "lines"), "product_id");
            let options = product["options"].as_array().unwrap();
            let labels = options.iter().map(|one| one["label"].as_str().unwrap());
            labels.map(str::to_owned).collect::<Vec<_>>()
        })
    };
    assert_eq!(sold().await.unwrap(), ["Green tea"]);
    let at = format!("/api/products/{product}");
    let gone = json!({"name": "Green tea", "price": {"amount": 1250, "currency": "EUR"}, "stock": 20, "published": false});
    manager.put(&at, gone).await.ok();
    assert_eq!(sold().await.unwrap(), Vec::<String>::new());
    let shut = format!("/api/accounts/{account}/disable");
    app.admin().await.post(&shut, json!({})).await.ok();
    let (code, ..) = refused(sold().await);
    assert_eq!(code, Code::Unauthenticated);
}

async fn services(on: &Served) -> Result<Vec<String>, Status> {
    use tonic_reflection::pb::v1::{
        ServerReflectionRequest, server_reflection_client::ServerReflectionClient,
        server_reflection_request::MessageRequest, server_reflection_response::MessageResponse,
    };
    let mut asks = ServerReflectionClient::new(on.by.clone());
    let ask = |what| ServerReflectionRequest {
        host: String::new(),
        message_request: Some(what),
    };
    let both = [
        ask(MessageRequest::ListServices(String::new())),
        ask(MessageRequest::FileContainingSymbol(
            "shop.Orders.PlaceOrder".to_owned(),
        )),
    ];
    let said = asks
        .server_reflection_info(futures_util::stream::iter(both))
        .await?;
    let mut said = said.into_inner();
    let mut next = async || said.message().await.unwrap().unwrap().message_response;
    let Some(MessageResponse::ListServicesResponse(all)) = next().await else {
        unreachable!("no services are told");
    };
    let Some(MessageResponse::FileDescriptorResponse(file)) = next().await else {
        unreachable!("no file is told");
    };
    let file = &file.file_descriptor_proto[0];
    assert!(file.windows(10).any(|some| some == b"PlaceOrder"));
    Ok(all.service.into_iter().map(|one| one.name).collect())
}

#[tokio::test]
async fn it_is_told_whether_it_serves_and_what_there_is_where_the_interface_is() {
    use tonic_health::pb::{
        HealthCheckRequest, health_check_response::ServingStatus, health_client::HealthClient,
    };
    let app = shop().await;
    let on = served(&app).await;
    let mut health = HealthClient::new(on.by.clone());
    let of = |service: &str| HealthCheckRequest {
        service: service.to_owned(),
    };
    for service in ["", "shop.OrdersService"] {
        let said = health.check(of(service)).await.unwrap().into_inner();
        assert_eq!(said.status(), ServingStatus::Serving);
    }
    let (code, ..) = refused(health.check(of("shop.Nothing")).await);
    assert_eq!(code, Code::NotFound);
    let mut watched = health.watch(of("")).await.unwrap().into_inner();
    let said = watched.message().await.unwrap().unwrap();
    assert_eq!(said.status(), ServingStatus::Serving);

    let all = services(&on).await.unwrap();
    assert!(all.contains(&"shop.OrdersService".to_owned()), "{all:?}");
    let http = reqwest::get(format!("{}/api/grpc.proto", on.at));
    assert_eq!(http.await.unwrap().text().await.unwrap(), PROTO);

    let production = [
        ("APP_ENVIRONMENT", "production"),
        ("APP_CLOCK", ""),
        ("APP_PUBLIC_URL", "https://shop.example.com"),
    ];
    let real = TestApp::start(::shop::app(), &production).await;
    let on = served(&real).await;
    let (code, ..) = refused(services(&on).await);
    assert_eq!(code, Code::Unimplemented);
    let none = on.call("StoresService/ListStore", json!({}), &[]).await;
    assert_eq!(none.unwrap().0["data"], json!([]));
}

#[tokio::test]
async fn an_instance_that_takes_no_requests_takes_no_calls_and_says_so() {
    use roka::web::Takes;
    use tonic_health::pb::{
        HealthCheckRequest, health_check_response::ServingStatus, health_client::HealthClient,
    };
    let app = shop().await;
    let on = served(&app).await;
    let mut health = HealthClient::new(on.by.clone());
    for (takes, serves, code) in [
        (Takes::None, ServingStatus::NotServing, Code::Unavailable),
        (
            Takes::Last,
            ServingStatus::NotServing,
            Code::Unauthenticated,
        ),
        (Takes::All, ServingStatus::Serving, Code::Unauthenticated),
    ] {
        app.program.server.takes(takes);
        let said = health.check(HealthCheckRequest::default()).await.unwrap();
        assert_eq!(said.into_inner().status(), serves, "{takes:?}");
        let called = on.call("OrdersService/ListOrder", json!({}), &[]).await;
        assert_eq!(refused(called).0, code, "{takes:?}");
    }
}

#[tokio::test]
async fn where_the_system_does_not_say_so_nobody_is_called() {
    let app = TestApp::start(readings::app(), &[]).await;
    let on = served(&app).await;
    let none = on.call("StoresService/ListStore", json!({}), &[]).await;
    // Nobody there speaks it: that is no answer of the system, but a connection that came to nothing.
    let code = none.unwrap_err().code();
    assert!(matches!(code, Code::Unknown | Code::Unavailable), "{code}");
}

#[tokio::test]
async fn a_number_that_was_given_is_kept_and_what_is_gone_leaves_its_own_to_nobody() {
    let app = shop().await;
    let written = |kept: &str| {
        let now = Grpc::new("").written(&app.program.server, "shop", Some(kept));
        now.unwrap()
    };
    let now = written(PROTO);
    assert_eq!((now.proto.as_str(), now.broken.len()), (PROTO, 0));

    // As it was before: a field more, one that is of another kind now, and one that was not there.
    let body = |text: &str| {
        let at = text.find("message WantedLine {").unwrap();
        let end = text[at..].find('}').unwrap();
        text[at..at + end].to_owned()
    };
    let was = "message WantedLine {\n    reserved 2;\n    optional string wish = 1;\n    optional int64 quantity = 4;\n  ";
    let kept = PROTO.replace(&body(PROTO), was);
    let now = written(&kept);
    let lines = body(&now.proto);
    let lines: Vec<_> = lines.lines().map(str::trim).skip(1).collect();
    assert_eq!(
        lines[..3],
        [
            "reserved 1 to 2, 4;",
            "optional string product_id = 5;",
            "optional int32 quantity = 6;",
        ]
    );
    assert_eq!(
        now.broken,
        [
            "Orders.WantedLine.quantity is int32 = 6 now, and was int64 = 4",
            "Orders.WantedLine.wish is gone",
        ]
    );
    assert_eq!(written(&now.proto).proto, now.proto);
}

#[tokio::test]
async fn a_program_whose_routes_say_something_else_than_its_file_does_not_begin() {
    let old = PROTO.replace(
        "optional int32 quantity = 2;",
        "optional int64 quantity = 2;",
    );
    let app = ::shop::app().grpc(Grpc::new(String::leak(old)));
    let program = Program::described(app).await.unwrap();
    let why = program.router().unwrap_err().to_string();
    assert!(why.contains("Orders.WantedLine.quantity"), "{why}");
    assert!(why.contains("shop proto <file>"), "{why}");
}

const SHOP_URL: EnvSetting = EnvSetting::new("APP_TEST_SHOP_URL", "Where the shop is").optional();
const SHOP_KEY: EnvSetting = EnvSetting::new("APP_TEST_SHOP_KEY", "What it knows us by")
    .secret()
    .optional();
const SHOP: Partner = Partner::new("shop", SHOP_URL)
    .key(SHOP_KEY)
    .within(Duration::from_secs(5));

/// What a system has of a partner's `.proto`: the messages it asks with and reads.
#[derive(Clone, PartialEq, Message)]
struct Id {
    #[prost(string, optional, tag = "1")]
    id: Option<String>,
}
#[derive(Clone, PartialEq, Message)]
struct Opened {
    #[prost(message, optional, tag = "1")]
    order: Option<Order>,
}
#[derive(Clone, PartialEq, Message)]
struct Order {
    #[prost(string, tag = "4")]
    status: String,
    #[prost(message, repeated, tag = "10")]
    can: Vec<Can>,
}
#[derive(Clone, PartialEq, Message)]
struct Can {
    #[prost(string, tag = "1")]
    name: String,
}

impl Id {
    fn of(id: &str) -> Self {
        Self {
            id: Some(id.to_owned()),
        }
    }
}

#[derive(Serialize, Schema)]
struct There {
    status: Option<String>,
    can: Vec<String>,
}

const GET_ORDER: &str = "/shop.OrdersService/GetOrdersId";

async fn there(visit: Visit, Path(id): Path<String>) -> Result<Json<There>> {
    let asked: Result<Opened, _> =
        roka_grpc::ask(&visit, &SHOP, Twice::Harmless, GET_ORDER, &Id::of(&id)).await?;
    let order = match asked {
        Err(no) if no.status == 5 => None,
        other => other?.order,
    };
    let can = order.iter().flat_map(|one| &one.can);
    Ok(Json(There {
        can: can.map(|one| one.name.clone()).collect(),
        status: order.as_ref().map(|one| one.status.clone()),
    }))
}

async fn cancelled(visit: Visit, Path(id): Path<String>) -> Result<Json<There>> {
    let method = "/shop.OrdersService/OrderCancel";
    let done: Order =
        roka_grpc::ask(&visit, &SHOP, Twice::Known("cancel"), method, &Id::of(&id)).await??;
    Ok(Json(There {
        status: Some(done.status),
        can: Vec::new(),
    }))
}

fn desk() -> App {
    let module = Module::new("desk").routes([
        get("/api/there/{id}", PUBLIC, there).refuses(&["shop_refused", "shop_away"]),
        post("/api/cancelled/{id}", PUBLIC, cancelled)
            .refuses(&["shop_refused"])
            .repeatable("the shop knows it again"),
    ]);
    App::new("desk", "0.1.0")
        .partner(SHOP)
        .simulates("shop", made_up)
        .module(module)
}

async fn made_up(
    asked: Asked,
) -> std::result::Result<axum::http::Response<axum::body::Bytes>, No<String>> {
    let _: Id = roka_grpc::asked(&asked.request).map_err(|why| No::Refused(why.to_string()))?;
    assert_eq!(asked.answers, Answers::Usual);
    Ok(roka_grpc::answered(&Opened {
        order: Some(Order {
            status: "made up".to_owned(),
            can: Vec::new(),
        }),
    }))
}

#[tokio::test]
async fn a_partner_is_asked_in_grpc_as_by_http() {
    let app = shop().await;
    let (_, store, product) = open_store(&app, "manager@example.com", 20).await;
    let (ann, _) = key(&app, "ann").await;
    let who = app.anyone().with_key(&ann);
    let placed = who.post("/api/orders", order(&store, &product, 1)).await;
    let id = placed.ok()["order"]["id"].as_str().unwrap().to_owned();
    let on = served(&app).await;
    let settings = [
        ("APP_TEST_SHOP_URL", on.at.as_str()),
        ("APP_TEST_SHOP_KEY", &ann),
    ];
    let desk_app = TestApp::start(desk(), &settings).await;
    let anyone = desk_app.anyone();
    let said = anyone.get(&format!("/api/there/{id}")).await.ok();
    assert_eq!(
        said,
        json!({"status": "placed", "can": ["cancel", "address"]})
    );
    let none = format!("/api/there/{}", uuid::Uuid::nil());
    let said = anyone.get(&none).await.ok();
    assert_eq!(said, json!({"status": null, "can": []}));
    // What it is refused, and nothing is done about, comes back as a refusal of ours.
    let cancel = format!("/api/orders/{id}/cancel");
    who.post(&cancel, json!({})).await.ok();
    let again = format!("/api/cancelled/{id}");
    let no = anyone.post(&again, json!({}));
    let no = no.await;
    no.refused(422, "shop_refused");

    let nobody = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let away = format!("http://{}", nobody.local_addr().unwrap());
    drop(nobody);
    let away = TestApp::start(desk(), &[("APP_TEST_SHOP_URL", &away)]).await;
    let no = away.anyone().get(&none).await;
    assert_eq!((no.status, no.code()), (503, "shop_away"));

    let made_up = TestApp::start(desk(), &[("APP_SIMULATED", "shop")]).await;
    let said = made_up.anyone().get(&none).await.ok();
    assert_eq!(said["status"], "made up");
}
