#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, json};

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Receipt {
    id: Id<Receipt>,
    their_no: Serial,
    lot: Option<Serial>,
    kind: String,
}
impl Resource for Receipt {
    const NAME: &'static str = "receipt";
    const TABLE: &'static str = "through.receipt";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Deserialize, Schema, Fields)]
struct Receive {
    their_no: Serial,
    lot: Option<Serial>,
}
impl Asks for Receive {
    type Of = New;
    async fn form(form: &mut Form<Self>, _: &New, _: &Reader) -> Result<()> {
        form.usual(Receive::lot, "l-7".parse::<Serial>()?);
        Ok(())
    }
}
async fn receive(tx: Tx, Json(input): Json<Receive>) -> Result<Created<Receipt>> {
    tx.fits(&input).await?;
    let there = tx.find_maybe(Receipt::their_no.is(input.their_no.clone()));
    if let Some(there) = there.await? {
        return Err(refuse("known_already").with("their_no", there.their_no));
    }
    let it = Receipt {
        id: tx.new_id(),
        their_no: input.their_no,
        lot: input.lot,
        kind: "receipt".to_owned(),
    };
    tx.insert(&it).await.if_exists("known_already")?;
    Ok(Created(it))
}

async fn receive_all(tx: Tx, Json(input): Json<Vec<Serial>>) -> Result<Json<Vec<Receipt>>> {
    let all: Vec<_> = input
        .iter()
        .map(|their_no| Receipt {
            id: tx.new_id(),
            their_no: their_no.clone(),
            lot: None,
            kind: "receipt".to_owned(),
        })
        .collect();
    let rule = || anyone::<Receipt>();
    let mut there = tx
        .insert_or_lock_all(&all, Receipt::their_no, rule())
        .await?;
    for (one, their_no) in there.iter_mut().zip(input) {
        one.their_no = their_no;
        tx.save(one).await?;
    }
    Ok(Json(there))
}

async fn known(tx: Tx, Json(input): Json<Vec<Serial>>) -> Result<Json<usize>> {
    let known = tx.find_all(Receipt::their_no.is_one_of(input)).await?;
    Ok(Json(known.len()))
}

fn system(migrations: roka::core::Set) -> App {
    let receipts = Listing::<Receipt>::new()
        .filter(Receipt::their_no)
        .filter(Receipt::lot)
        .sort(Receipt::their_no)
        .sort(Receipt::lot)
        .group(Receipt::lot)
        .search(Receipt::their_no)
        .search(Receipt::lot);
    let module = Module::new("receipts").resource::<Receipt>().routes([
        post("/api/receipts", SIGNED_IN, receive)
            .asks::<Receive>()
            .refuses(&[Code::new("known_already").tells::<Serial>("their_no")]),
        post("/api/receipts/all", SIGNED_IN, receive_all),
        post("/api/receipts/known", SIGNED_IN, known),
        list("/api/receipts", SIGNED_IN, receipts),
    ]);
    App::new("receipts", "0.1.0")
        .migrations(migrations)
        .module(module)
}

#[tokio::test]
async fn a_number_on_a_paper_is_one_however_it_is_written_and_stays_as_it_was() {
    let app = TestApp::start(system(migrations!("through")), &[]).await;
    let ann = app.person("ann").await;
    let form = ann.get("/api/receipts/form").await.ok();
    assert_eq!(form["fields"][0]["type"], "serial", "{form}");
    assert_eq!(form["fields"][1]["usual"], "l-7", "{form}");

    let receive = async |their_no: &str, lot: &str| {
        ann.post("/api/receipts", json!({"their_no": their_no, "lot": lot}))
            .await
    };
    let came = receive(" aB 12 ", "ａ 9").await.ok();
    let kept = (&came["their_no"], &came["lot"]);
    assert_eq!(kept, (&json!("aB 12"), &json!("ａ 9")));
    for again in ["AB12", "ab\u{3000}12", "\u{ff21}B12\u{200b}"] {
        let no = receive(again, "b").await;
        assert_eq!(no.body["values"]["their_no"], "aB 12", "{}", no.body);
        no.refused(422, "known_already");
    }
    receive("f\u{2013}2", "A9").await.ok();
    receive("F-10", "b").await.ok();
    let blank = receive("  ", "b").await;
    assert_eq!(blank.status, 422, "{}", blank.body);

    let get = async |asked: &str| ann.get(&format!("/api/receipts?{asked}")).await.ok();
    let numbers = |all: &Value| -> Vec<String> {
        let all = all["data"].as_array().unwrap().iter();
        all.map(|one| one["their_no"].as_str().unwrap().to_owned())
            .collect()
    };
    let found = async |asked: &str| numbers(&get(asked).await);
    assert_eq!(found("their_no=ab12").await, ["aB 12"]);
    assert_eq!(
        found("their_no=ab12,f-2&sort=their_no").await,
        ["aB 12", "f\u{2013}2"]
    );
    assert_eq!(found("lot=a9&sort=their_no").await, ["aB 12", "f\u{2013}2"]);
    assert_eq!(found("lot=!A%209").await, ["F-10"]);
    assert_eq!(found("search=b12").await, ["aB 12"]);
    assert_eq!(found("search=%EF%BC%A6%E2%80%932").await, ["f\u{2013}2"]);
    assert_eq!(found("search=a9%20%EF%BC%A6").await, ["f\u{2013}2"]);
    assert_eq!(found("search=%EF%BC%A7").await, [""; 0]);
    let mut asked = "sort=their_no&limit=1".to_owned();
    let mut one_by_one = Vec::new();
    loop {
        let page = get(&asked).await;
        one_by_one.extend(numbers(&page));
        let Some(next) = page["next_cursor"].as_str() else {
            break;
        };
        asked = format!("sort=their_no&limit=1&cursor={next}");
    }
    assert_eq!(one_by_one, ["aB 12", "F-10", "f\u{2013}2"]);
    let groups = get("group=lot").await;
    let totals: Vec<_> = groups["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| &g["total"])
        .collect();
    assert_eq!(totals, [&json!(1), &json!(2)], "{groups}");

    let known = ann
        .post("/api/receipts/known", json!(["AB12", "f-2", "z"]))
        .await;
    assert_eq!(known.ok(), json!(2));
    let all = ann
        .post("/api/receipts/all", json!(["AB-12", "Ab12", "F-2"]))
        .await
        .ok();
    assert_eq!(all[1]["id"], came["id"]);
    assert_eq!(
        found("sort=their_no").await,
        ["AB-12", "Ab12", "F-10", "F-2"]
    );
    let (mut by_lot, mut next) = (Vec::new(), String::new());
    loop {
        let page = get(&format!("sort=lot&limit=1{next}")).await;
        by_lot.extend(numbers(&page));
        let Some(cursor) = page["next_cursor"].as_str() else {
            break;
        };
        next = format!("&cursor={cursor}");
    }
    assert_eq!(by_lot, ["Ab12", "F-2", "F-10", "AB-12"]);
}

#[tokio::test]
async fn the_database_and_the_program_know_the_same_ones() {
    let app = TestApp::start(system(migrations!("through")), &[]).await;
    let list = include_str!("../../crates/roka-values/src/serials.tsv");
    let letters = (1..0x4_0000).chain(0xE_0000..0xE_1000);
    let letters = letters.filter_map(char::from_u32);
    let written = list.split(['\t', '\n']).filter(|one| !one.is_empty());
    let written = written
        .map(str::to_owned)
        .chain(letters.map(|c| format!("{c}a")));
    let written: Vec<_> = written.collect();
    let which = |written: &String| written.parse::<Serial>().unwrap().which().into_owned();
    let which: Vec<_> = written.iter().map(which).collect();
    let other: Vec<String> = app
        .sql(
            "SELECT format('%s is %s and %s', written, which, roka.serial(written)) FROM unnest($1::text[], $2::text[]) AS all_of(written, which)
               WHERE roka.serial(written) IS DISTINCT FROM which COLLATE \"C\" AND unicode_assigned(written || which)",
            &[&written, &which],
        )
        .await;
    assert_eq!(other, [""; 0]);
}

#[tokio::test]
async fn which_are_the_same_can_be_said_otherwise() {
    let app = TestApp::start(system(migrations!("through")), &[]).await;
    let ann = app.person("ann").await;
    let one = json!({"their_no": "A/1", "lot": null});
    ann.post("/api/receipts", one.clone()).await.ok();
    let found = async |no: &str| {
        let all = ann.get(&format!("/api/receipts?their_no={no}")).await.ok();
        all["data"].as_array().unwrap().len()
    };
    assert_eq!((found("A/1").await, found("A1").await), (1, 0));
    app.sql::<i32>("CREATE OR REPLACE FUNCTION roka.serial(written text) RETURNS text IMMUTABLE STRICT PARALLEL SAFE LANGUAGE sql RETURN upper(replace(written, '/', ''))", &[]).await;
    app.sql::<i32>("SELECT 1 FROM roka.serials_anew()", &[])
        .await;
    assert_eq!((found("A/1").await, found("a1").await), (1, 1));
}

#[tokio::test]
async fn an_index_goes_by_which_it_is_and_not_by_how_it_was_written() {
    let app = TestApp::start(system(migrations!("through")), &[]).await;
    let draft = app.program.draft_of_tables("receipt").unwrap();
    for line in [
        "their_no text NOT NULL, -- where no two have the same: a UNIQUE INDEX by roka.serial(it)",
        "CREATE INDEX receipt_lot ON through.receipt (roka.serial(lot), id);",
        "USING gin (roka.letter_pairs(coalesce(roka.serial(their_no), '') || ' ' || coalesce(roka.serial(lot), '')));",
    ] {
        assert!(draft.contains(line), "{line}: {draft}");
    }
    let db = app.owner_connection().await;
    db.batch_execute("DROP INDEX through.receipt_lot; ALTER TABLE through.receipt ADD CONSTRAINT receipt_no UNIQUE (their_no)")
        .await
        .unwrap();
    let told = app.program.check_tables().await.unwrap_err().to_string();
    let wrong: Vec<_> = told.lines().skip(1).map(str::trim).collect();
    assert_eq!(
        wrong,
        [
            "rows are looked up or put in order by what no index begins with: through.receipt (roka.serial(lot)) (GET /api/receipts)",
            "rows are looked up or put in order by what no index begins with: through.receipt (roka.serial(lot), id) (GET /api/receipts)",
            "the index through.receipt_no goes by how through.receipt.their_no was written, so that f-1 and F-1 are two to it: make it one of roka.serial(their_no)",
        ]
    );
}
