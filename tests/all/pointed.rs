#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::{collections::BTreeSet, time::Duration};

use jiff::civil::Date;
use roka::prelude::*;
use roka_testing::{Client, TestApp};

use crate::none_begins_with_a_database;

const LOOK: Permission = Permission::new("sheets.look", "See all sheets");

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Sheet {
    id: Id<Sheet>,
    owner_id: Id<Account>,
    no: Serial,
    party: String,
    due_on: Option<Date>,
    total: Money,
    note: Option<String>,
}
impl Resource for Sheet {
    const NAME: &'static str = "sheet";
    const TABLE: &'static str = "through.sheet";
    fn owner() -> Option<OwnerColumn<Self>> {
        Some(Sheet::owner_id.into())
    }
    fn visible() -> Rule<Self> {
        owned().or(may(LOOK))
    }
    fn fields_seen() -> Vec<FieldRule<Self>> {
        vec![hidden(Sheet::note, owned())]
    }
}

/// Seen by whoever sees its sheet.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Turn {
    id: Id<Turn>,
    sheet_id: Id<Sheet>,
    title: String,
}
impl Resource for Turn {
    const NAME: &'static str = "turn";
    const TABLE: &'static str = "through.sheet_turn";
    fn visible() -> Rule<Self> {
        along(Turn::sheet_id)
    }
}

/// Seen by whom it is to, whether he sees the sheet or not.
#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Mention {
    id: Id<Mention>,
    sheet_id: Option<Id<Sheet>>,
    to_id: Id<Account>,
    title: String,
}
impl Resource for Mention {
    const NAME: &'static str = "mention";
    const TABLE: &'static str = "through.sheet_mention";
    fn visible() -> Rule<Self> {
        Mention::to_id.is_caller()
    }
}

fn by_all(sheet: ListAlong<Sheet>) -> ListAlong<Sheet> {
    sheet
        .filter(Sheet::no)
        .filter(Sheet::party)
        .filter(Sheet::due_on)
        .filter(Sheet::note)
        .sort(Sheet::no)
        .sort(Sheet::due_on)
        .sort(Sheet::total)
        .sort(Sheet::note)
        .search(Sheet::no)
        .search(Sheet::party)
}
fn holding(turns: Listing<Turn>, mentions: Listing<Mention>) -> App {
    let sheets = Module::new("sheets")
        .resource::<Sheet>()
        .resource::<Turn>()
        .resource::<Mention>()
        .role(Role::new("reader", "Reader", &[LOOK]))
        .routes([
            list("/api/turns", SIGNED_IN, turns).live(),
            list("/api/mentions", SIGNED_IN, mentions),
        ]);
    App::new("sheets", "0.1.0")
        .migrations(migrations!("through"))
        .module(sheets)
}
fn all() -> App {
    holding(
        Listing::new()
            .search(Turn::title)
            .filter(Turn::sheet_id)
            .group(Turn::sheet_id)
            .along(Turn::sheet_id, by_all),
        Listing::new().along(Mention::sheet_id, by_all),
    )
}

async fn some(app: &TestApp) -> [Client; 2] {
    let (ann, cid) = (app.person("ann").await, app.person("cid").await);
    app.grant(&cid.account().await, "reader", None).await;
    let (a, c) = (ann.account().await, cid.account().await);
    let sheets = "INSERT INTO through.sheet SELECT gen_random_uuid(), (CASE whose WHEN 'a' THEN $1 ELSE $2 END)::text::uuid, no, party, due::date, total, currency, 'note ' || no FROM (VALUES
        ('a', 'SO-3', '东海机电', '2026-03-01', 500, 'EUR'), ('c', 'SO-1', '北辰建材', '2026-01-05', 900, 'EUR'),
        ('c', 'PO-2', '东海食品', NULL, 700, 'CNY'), ('a', 'SO-4', '宏远', NULL, 100, 'EUR')) v (whose, no, party, due, total, currency) RETURNING 1";
    app.sql::<i32>(sheets, &[&a, &c]).await;
    let turns = "INSERT INTO through.sheet_turn SELECT gen_random_uuid(), s.id, t FROM (VALUES ('SO-3', 'three'), ('SO-3', 'three again'), ('SO-1', 'one'), ('PO-2', 'two'), ('SO-4', 'four')) v (n, t) JOIN through.sheet s ON s.no = n RETURNING 1";
    app.sql::<i32>(turns, &[]).await;
    let mentions = "INSERT INTO through.sheet_mention SELECT gen_random_uuid(), s.id, whom::uuid, t FROM (VALUES ('SO-3', 'three'), ('SO-1', 'one'), ('PO-2', 'two'), ('SO-4', 'four'), (NULL, 'none')) v (n, t) LEFT JOIN through.sheet s ON s.no = n, unnest(ARRAY[$1::text, $2]) AS whom RETURNING 1";
    app.sql::<i32>(mentions, &[&a, &c]).await;
    [ann, cid]
}

fn titles(page: &Value) -> Vec<String> {
    let all = page["data"].as_array().unwrap().iter();
    all.map(|one| one["title"].as_str().unwrap().to_owned())
        .collect()
}
async fn there(who: &Client, asked: &str) -> String {
    let at = asked.replace(' ', "%20");
    let page = who.get(&format!("/api/{at}")).await.ok();
    let mut all = titles(&page);
    assert_eq!(page["total"], all.len(), "{asked}");
    let mut next = "limit=1".to_owned();
    let mut found = Vec::new();
    loop {
        let page = who.get(&format!("/api/{at}&{next}")).await.ok();
        found.extend(titles(&page));
        let Some(cursor) = page["next_cursor"].as_str() else {
            break;
        };
        next = format!("limit=1&cursor={cursor}");
    }
    assert_eq!(found, all, "{asked}, one at a time");
    if !asked.contains("sort=") {
        all.sort();
    }
    all.join(", ")
}

#[tokio::test]
async fn what_stands_in_the_sheet_narrows_orders_and_finds_its_turns() {
    let app = TestApp::start(all(), &[]).await;
    let [ann, cid] = some(&app).await;
    for (asked, his, hers) in [
        ("turns?sheet_no=SO-1", "one", ""),
        (
            "turns?sheet_no=so－3",
            "three, three again",
            "three, three again",
        ),
        ("turns?sheet_no=!SO-3", "four, one, two", "four"),
        ("turns?sheet_party=宏远,北辰建材", "four, one", "four"),
        ("turns?sheet_due_on=2026-01-01..2026-02-01", "one", ""),
        ("turns?sheet_due_on=", "four, two", "four"),
        (
            "turns?sheet_due_on=!",
            "one, three, three again",
            "three, three again",
        ),
        (
            "turns?sheet_due_on=!,!2026-01-05",
            "three, three again",
            "three, three again",
        ),
        ("turns?sheet_due_on=2026-01-05,", "four, one, two", "four"),
        (
            "turns?search=东海",
            "three, three again, two",
            "three, three again",
        ),
        ("turns?search=东海 again", "three again", "three again"),
        ("turns?search=again SO-3", "three again", "three again"),
        ("turns?search=again SO-1", "", ""),
        ("turns?search=two", "two", ""),
        (
            "turns?search=o",
            "four, one, three, three again, two",
            "four, three, three again",
        ),
        (
            "turns?sort=sheet_no&sheet_no=!SO-3",
            "two, one, four",
            "four",
        ),
        (
            "turns?sort=-sheet_no&sheet_no=!SO-3",
            "four, one, two",
            "four",
        ),
        (
            "turns?sort=sheet_due_on&search=e&sheet_no=SO-1,PO-2",
            "one",
            "",
        ),
        (
            "turns?sort=sheet_total&sheet_no=!SO-3",
            "two, four, one",
            "four",
        ),
        (
            "turns?sort=-sheet_total&sheet_no=!SO-3",
            "one, four, two",
            "four",
        ),
        ("turns?sheet_note=note SO-1", "one", ""),
        ("turns?sheet_note=note SO-3", "", "three, three again"),
        ("turns?sheet_note=", "four, three, three again", ""),
        (
            "turns?sort=sheet_note&sheet_no=!SO-3",
            "two, one, four",
            "four",
        ),
    ] {
        assert_eq!(there(&cid, asked).await, his, "{asked}");
        assert_eq!(there(&ann, asked).await, hers, "{asked}, as Ann");
    }
}

#[tokio::test]
async fn of_a_sheet_he_does_not_see_nothing_is_learnt_by_what_is_asked() {
    let app = TestApp::start(all(), &[]).await;
    let [ann, cid] = some(&app).await;
    for (asked, his, hers) in [
        ("mentions?sheet_no=SO-1", "one", ""),
        (
            "mentions?sheet_no=!SO-3",
            "four, none, one, two",
            "four, none, one, two",
        ),
        (
            "mentions?sheet_due_on=",
            "four, none, two",
            "four, none, one, two",
        ),
        ("mentions?sheet_due_on=!", "one, three", "three"),
        ("mentions?search=SO", "four, one, three", "four, three"),
        ("mentions?search=北辰", "one", ""),
    ] {
        assert_eq!(there(&cid, asked).await, his, "{asked}");
        assert_eq!(there(&ann, asked).await, hers, "{asked}, as Ann");
    }
    assert_eq!(
        there(&cid, "mentions?sort=sheet_no").await,
        "two, one, three, four, none"
    );
    assert_eq!(
        there(&cid, "mentions?sort=-sheet_no").await,
        "none, four, three, one, two"
    );
    let hers = there(&ann, "mentions?sort=sheet_no").await;
    assert!(hers.starts_with("three, four, "), "{hers}");
    let hers = there(&ann, "mentions?sort=-sheet_no").await;
    assert!(hers.ends_with(", four, three"), "{hers}");
}

#[tokio::test]
async fn from_a_place_on_in_groups_and_open_it_goes_by_the_sheet_too() {
    let app = TestApp::start(all(), &[]).await;
    let [_, cid] = some(&app).await;
    let at = "/api/turns?sort=sheet_no&sheet_no=!SO-3&limit=2&around=";
    let page = cid.get(&format!("{at}SO-1")).await.ok();
    assert_eq!(
        (titles(&page), &page["at"]),
        (vec!["two".into(), "one".into()], &json!(1))
    );
    let next = page["next_cursor"].as_str().unwrap();
    let on = format!("/api/turns?sort=sheet_no&sheet_no=!SO-3&limit=2&cursor={next}");
    assert_eq!(titles(&cid.get(&on).await.ok()), ["four"]);
    let id = page["data"][1]["id"].as_str().unwrap();
    let same = cid.get(&format!("{at}{id}")).await.ok();
    assert_eq!(titles(&same), titles(&page));
    let back = cid
        .get("/api/turns?sort=sheet_no&sheet_no=!SO-3&limit=1&around=SO-4")
        .await
        .ok();
    let before = back["prev_cursor"].as_str().unwrap();
    let before = format!("/api/turns?sort=sheet_no&sheet_no=!SO-3&limit=1&cursor={before}");
    assert_eq!(titles(&cid.get(&before).await.ok()), ["one"]);

    let grouped = cid
        .get("/api/turns?group=sheet_id&sort=-sheet_no&sheet_party=东海机电")
        .await
        .ok();
    assert_eq!(grouped["groups"][0]["total"], 2);

    let soon = Duration::from_secs(5);
    let mut open = cid.live("/api/turns?sheet_party=宏远").await;
    assert_eq!(titles(&open.next(soon).await.unwrap()), ["four"]);
    app.sql::<i32>(
        "UPDATE through.sheet SET party = '宏远' WHERE no = 'SO-1' RETURNING 1",
        &[],
    )
    .await;
    app.context()
        .events
        .tell(BTreeSet::from([roka::core::Topic::new("sheet")]));
    assert_eq!(
        open.next(soon).await.unwrap()["data"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[tokio::test]
async fn without_an_index_on_either_side_it_does_not_start() {
    let by = |turns| holding(turns, Listing::new());
    let owner = Listing::new().along(Turn::sheet_id, |sheet| sheet.search(Sheet::party));
    none_begins_with_a_database([(
        by(owner),
        "through.sheet USING gin (roka.letter_pairs(party)) (GET /api/turns)",
    )])
    .await;
}

#[test]
#[should_panic(expected = "and has a field called so")]
fn one_that_is_called_as_a_field_of_its_own_is_none() {
    let _ = Listing::<Turn>::new()
        .filter(Turn::sheet_id)
        .along(Turn::sheet_id, |sheet| sheet.filter(Sheet::id));
}

#[tokio::test]
async fn by_a_field_of_it_that_only_some_see_it_is_not_searched() {
    let turns = Listing::new().along(Turn::sheet_id, |sheet| sheet.search(Sheet::note));
    let app = TestApp::start(holding(turns, Listing::new()), &[]).await;
    let [_, cid] = some(&app).await;
    let said = cid.get("/api/turns?search=note").await;
    assert_eq!(said.status, 500);
    let cause = said.body["cause"].as_str().unwrap();
    assert!(
        cause.contains("sheet: note is not seen whole by everybody"),
        "{cause}"
    );
}
