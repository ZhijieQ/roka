//! A type of the system's own as a field: kept as another that a column has, narrowed and ordered by as that is, and never read as what
//! it may not be.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, json};

/// A share of a whole.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Single)]
#[serde(try_from = "Decimal", into = "Decimal")]
#[single(as = Decimal, ordered)]
struct Share(Decimal);

impl From<Share> for Decimal {
    fn from(share: Share) -> Self {
        share.0
    }
}
impl TryFrom<Decimal> for Share {
    type Error = &'static str;
    fn try_from(n: Decimal) -> Result<Self, Self::Error> {
        if n < Decimal::ZERO || n > Decimal::from(1) {
            return Err("a share is from 0 to 1");
        }
        Ok(Self(n))
    }
}
impl Schema for Share {
    fn schema() -> Value {
        Decimal::schema()
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Bin {
    id: Id<Bin>,
    size: Share,
    from_at: Timestamp,
    to_at: Timestamp,
}
impl Resource for Bin {
    const NAME: &'static str = "bin";
    const TABLE: &'static str = "through.bin";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Deserialize, Schema)]
struct NewBin {
    size: Share,
}

async fn add(tx: Tx, Json(input): Json<NewBin>) -> Result<Created<Bin>> {
    let nth = tx.count(anyone::<Bin>()).await?;
    let from_at = tx.now() + SignedDuration::from_hours(nth);
    let it = Bin {
        id: tx.new_id(),
        size: input.size,
        from_at,
        to_at: from_at + SignedDuration::from_mins(1),
    };
    tx.insert(&it).await?;
    Ok(Created(it))
}

async fn large(db: Reader) -> Result<Json<Vec<Share>>> {
    let half = Share("0.5".parse()?);
    let large = db.find_all(Bin::size.at_least(half).sort_down(Bin::size));
    Ok(Json(large.await?.into_iter().map(|bin| bin.size).collect()))
}

#[tokio::test]
async fn a_type_of_ones_own_is_kept_in_a_column() {
    let bins = Listing::<Bin>::new().filter(Bin::size).sort(Bin::size);
    let module = Module::new("bins").resource::<Bin>().routes([
        post("/api/bins", SIGNED_IN, add),
        get("/api/large", SIGNED_IN, large),
        list("/api/bins", SIGNED_IN, bins),
    ]);
    let app = App::new("bins", "0.1.0")
        .migrations(migrations!("through"))
        .module(module);
    let app = TestApp::start(app, &[]).await;
    let ann = app.person("ann").await;
    for size in ["0.75", "0.25", "0.5"] {
        ann.post("/api/bins", json!({"size": size})).await.ok();
    }
    let too_much = ann.post("/api/bins", json!({"size": "1.5"})).await;
    assert!((400..500).contains(&too_much.status), "{}", too_much.body);
    assert_eq!(ann.get("/api/large").await.ok(), json!(["0.75", "0.5"]));
    let sizes = async |asked: &str| {
        let all = ann.get(&format!("/api/bins?{asked}")).await.ok();
        let all = all["data"].as_array().unwrap().iter();
        all.map(|bin| bin["size"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(sizes("sort=size").await, ["0.25", "0.5", "0.75"]);
    assert_eq!(sizes("size=0.3..0.6").await, ["0.5"]);
    assert_eq!(sizes("size=0.25").await, ["0.25"]);
    // What came into the table by another way, and is no share, is not given out as one.
    app.sql::<i32>(
        "UPDATE through.bin SET size = 7 WHERE size = 0.5 RETURNING 1",
        &[],
    )
    .await;
    assert_eq!(ann.get("/api/large").await.status, 500);
}
