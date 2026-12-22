//! A field that is an exact decimal, one that is so much of a unit, and a record opened by another of its fields than its id.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, json};

const WEIGH: Permission = Permission::new("sacks.weigh", "Weigh a sack");

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Sack {
    id: Id<Sack>,
    code: String,
    weight: Decimal,
    holds: Option<Quantity>,
}

impl Resource for Sack {
    const NAME: &'static str = "sack";
    const TABLE: &'static str = "through.sack";
    fn visible() -> Rule<Self> {
        any([Sack::code.is("open"), may(WEIGH)])
    }
}

#[derive(Deserialize, Schema)]
struct NewSack {
    code: String,
    weight: Decimal,
    holds: Option<Quantity>,
}

async fn fill(tx: Tx, Json(input): Json<NewSack>) -> Result<Created<Sack>> {
    let it = Sack {
        id: tx.new_id(),
        code: input.code,
        weight: input.weight,
        holds: input.holds,
    };
    tx.insert(&it).await?;
    Ok(Created(it))
}

async fn by_code(db: Reader, Path(code): Path<String>) -> Result<Json<Sack>> {
    Ok(Json(db.find(Sack::code.is(code)).await?))
}

async fn by_weight(db: Reader, Path(weight): Path<Decimal>) -> Result<Json<Sack>> {
    Ok(Json(db.find(Sack::weight.is(weight)).await?))
}

fn sacks() -> App {
    App::new("weighed", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("sacks")
                .resource::<Sack>()
                .permissions(&[WEIGH])
                .routes([
                    post("/api/sacks", SIGNED_IN, fill),
                    get("/api/sacks/by-code/{code}", SIGNED_IN, by_code),
                    get("/api/sacks/by-weight/{weight}", SIGNED_IN, by_weight),
                    list(
                        "/api/sacks",
                        SIGNED_IN,
                        Listing::<Sack>::new()
                            .filter(Sack::weight)
                            .filter(Sack::holds)
                            .sort(Sack::weight)
                            .sort(Sack::holds),
                    ),
                ]),
        )
}

#[tokio::test]
async fn a_decimal_is_kept_as_it_was_written() {
    let app = TestApp::start(sacks(), &[]).await;
    let admin = app.admin().await;
    for (code, weight) in [("a", "0.1"), ("b", "12.50"), ("c", "9")] {
        let sack = json!({"code": code, "weight": weight});
        let made = admin.post("/api/sacks", sack).await.ok();
        assert_eq!(made["weight"], weight);
        let kept = admin.get(&format!("/api/sacks/by-code/{code}")).await.ok();
        assert_eq!(kept, made);
    }
    // In the order of what they are, not of how they are written.
    let heavy = admin.get("/api/sacks?weight=1..&sort=weight").await.ok();
    let codes: Vec<_> = heavy["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["code"].clone())
        .collect();
    assert_eq!(codes, ["c", "b"]);
    // A number of JSON may not be what was written any more.
    let inexact = json!({"code": "d", "weight": 0.1});
    admin
        .post("/api/sacks", inexact)
        .await
        .refused(422, "input_invalid");
}

#[tokio::test]
async fn a_quantity_is_kept_with_its_unit_and_goes_before_or_after_those_of_the_same() {
    let app = TestApp::start(sacks(), &[]).await;
    let admin = app.admin().await;
    for (code, holds) in [
        ("a", json!({"amount": "12.50", "unit": "kg"})),
        ("b", json!({"amount": "9", "unit": "kg"})),
        ("c", json!({"amount": "900", "unit": "g"})),
        ("d", Value::Null),
    ] {
        let sack = json!({"code": code, "weight": "1", "holds": holds});
        let made = admin.post("/api/sacks", sack).await.ok();
        assert_eq!(made["holds"], holds);
        let kept = admin.get(&format!("/api/sacks/by-code/{code}")).await.ok();
        assert_eq!(kept, made);
    }
    let codes = async |asked: &str| {
        let (mut all, mut next) = (String::new(), String::new());
        loop {
            let part = format!("/api/sacks?{asked}&limit=1{next}");
            let part = admin.get(&part).await.ok();
            for sack in part["data"].as_array().unwrap() {
                all.push_str(sack["code"].as_str().unwrap());
            }
            match part["next_cursor"].as_str() {
                Some(cursor) => next = format!("&cursor={cursor}"),
                None => return all,
            }
        }
    };
    assert_eq!(codes("sort=holds").await, "cbad");
    assert_eq!(codes("sort=-holds").await, "dabc");
    assert_eq!(codes("holds=kg:9.0").await, "b");
    assert_eq!(codes("holds=kg:9..kg:12.5&sort=holds").await, "ba");
    assert_eq!(codes("holds=kg:10..").await, "a");
    admin
        .get("/api/sacks?holds=12")
        .await
        .refused(400, "query_invalid");
    let blank = json!({"code": "e", "weight": "1", "holds": {"amount": "1", "unit": "fl oz"}});
    let refused = admin.post("/api/sacks", blank).await;
    refused.refused(422, "input_invalid");
}

#[tokio::test]
async fn one_is_opened_by_its_code_where_he_sees_it() {
    let app = TestApp::start(sacks(), &[]).await;
    let (admin, bob) = (app.admin().await, app.person("bob").await);
    for code in ["open", "shut"] {
        let sack = json!({"code": code, "weight": "1.0"});
        admin.post("/api/sacks", sack).await.ok();
    }
    bob.get("/api/sacks/by-code/open").await.ok();
    for code in ["shut", "none"] {
        bob.get(&format!("/api/sacks/by-code/{code}"))
            .await
            .refused(404, "not_found");
    }
    admin.get("/api/sacks/by-code/shut").await.ok();
    // Two of one weight: which one he means is not to be guessed.
    assert_eq!(admin.get("/api/sacks/by-weight/1").await.status, 500);
}
