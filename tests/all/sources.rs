#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "a test stops where something is not as it should be"
)]

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

use roka::{
    calls::Twice,
    prelude::*,
    sources::{
        Answer, Elsewhere, Joined, Kind, MayWrite, Records, Sight, Source, change, look, values,
    },
};
use roka_testing::{Blank, Client, TestApp};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::{TcpListener, TcpStream},
};
use uuid::Uuid;

use crate::until;

const BRANCH: Place = Place::new("branch");
const SEE: Permission = Permission::new("goods.see", "See the goods").in_places(&[BRANCH]);
const KEEP: Permission = Permission::new("goods.keep", "Keep the goods").in_places(&[BRANCH]);
const SEES: Role = Role::new("sees", "Sees goods", &[SEE]);
const KEEPS: Role = Role::new("keeps", "Keeps goods", &[SEE, KEEP]);
const NORTH: Uuid = Uuid::from_u128(1);
const SOUTH: Uuid = Uuid::from_u128(2);

#[derive(Clone, Debug, PartialEq, Serialize, Schema, Elsewhere)]
#[elsewhere(kind = "goods", table = "goods")]
struct Goods {
    #[elsewhere(id)]
    id: i64,
    #[elsewhere(column = "sku_code")]
    code: String,
    name: Option<String>,
    price: Decimal,
    site: i32,
    keeper: Option<String>,
    counted: Option<Timestamp>,
    until: Option<Date>,
    #[elsewhere(version)]
    version: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Schema, Elsewhere)]
#[elsewhere(kind = "count", table = "count_of")]
struct Count {
    #[elsewhere(id)]
    id: String,
    many: i64,
}

#[derive(Clone, Copy)]
struct Of {
    writes: Source<MayWrite>,
    slow: Source,
}

const STOCK_URL: &str = "APP_TEST_STOCK_URL";
const SLOW_URL: &str = "APP_TEST_SLOW_URL";
const POSTGRES: Of = Of {
    writes: Source::postgres("stock", STOCK_URL, "The goods of the firm").may_write(),
    slow: Source::postgres("slow", SLOW_URL, "The same, looked at for a moment")
        .most(1)
        .within(Duration::from_secs(1)),
};
const MYSQL: Of = Of {
    writes: Source::mysql("stock", STOCK_URL, "The goods of the firm").may_write(),
    slow: Source::mysql("slow", SLOW_URL, "The same, looked at for a moment")
        .most(1)
        .within(Duration::from_secs(1)),
};

fn site_of(place: &Uuid) -> i32 {
    match *place {
        NORTH => 1,
        SOUTH => 2,
        _ => 0,
    }
}

#[derive(Record)]
struct Called {
    name: String,
}

impl Of {
    fn goods(self) -> Records<Goods, MayWrite> {
        let within = |permission| {
            Sight::within(Goods::site, permission, BRANCH, |_, places| async move {
                Ok(places.iter().map(site_of).collect())
            })
        };
        let his = Sight::his(Goods::keeper, |db| async move {
            let account = db.caller().account;
            let sql = "SELECT name FROM through.helper WHERE id = $1";
            let all: Vec<Called> = db.all(sql, &[&account]).await?;
            Ok(all.into_iter().map(|one| one.name).collect())
        });
        Records::of(self.writes)
            .seen_by(within(SEE).or(his))
            .changed_by(within(KEEP))
            .filter(Goods::code)
            .filter(Goods::name)
            .filter(Goods::price)
            .filter(Goods::until)
            .sort_by([Goods::name.up()])
            .sort_by([Goods::site.down(), Goods::price.up()])
            .search(Goods::code)
            .search(Goods::name)
    }

    fn counts(self) -> Records<Count, MayWrite> {
        Records::of(self.writes)
            .seen_by(Sight::everybody())
            .changed_by(Sight::only(Count::id, "a".to_owned()))
    }

    fn takes_long(self) -> &'static str {
        match self.writes.about().kind {
            Kind::Postgres => "SELECT 1::bigint AS n FROM pg_sleep(60)",
            Kind::Mysql => {
                "SELECT count(*) AS n FROM information_schema.columns a, information_schema.columns b, information_schema.columns c"
            }
        }
    }

    fn mark(self) -> &'static str {
        match self.writes.about().kind {
            Kind::Postgres => "$1",
            Kind::Mysql => "?",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Schema)]
struct Given {
    code: String,
    name: Option<String>,
    price: Decimal,
    site: i32,
}

#[derive(Deserialize, Schema)]
struct Way {
    first: String,
    then: String,
}

#[derive(Deserialize, Schema)]
struct Marked {
    id: String,
    twice: bool,
}

#[derive(Serialize, Deserialize)]
struct Mark {
    id: String,
    twice: bool,
    kind: String,
}
impl Task for Mark {
    const NAME: &'static str = "goods.mark";
    async fn run(self, job: Job) -> Result<()> {
        let of = if self.kind == "mysql" {
            MYSQL
        } else {
            POSTGRES
        };
        let twice = if self.twice {
            Twice::Harmless
        } else {
            Twice::Double
        };
        let sql = format!(
            "UPDATE count_of SET many = many + 1 WHERE id = {}",
            of.mark()
        );
        change(&job, of.writes, twice, |there| {
            let (sql, id) = (&sql, &self.id);
            async move { there.change(sql, values![id.clone()]).await }
        })
        .await
        .map(drop)
    }
}
fn made_up() -> Vec<Goods> {
    let one = |id: i64, site| Goods {
        id,
        code: format!("made-{id}"),
        name: None,
        price: 1.into(),
        site,
        keeper: None,
        counted: None,
        until: None,
        version: 1,
    };
    vec![one(1, 1), one(2, 2)]
}

fn app(of: Of) -> App {
    let goods = Arc::new(of.goods());
    let (one, add, alter, remove) = (goods.clone(), goods.clone(), goods.clone(), goods.clone());
    let seen = goods;
    let name = of.writes.about().kind;
    let kind = if name == Kind::Mysql {
        "mysql"
    } else {
        "postgres"
    };
    App::new("sources", "0.1.0")
        .migrations(migrations!("through"))
        .source(
            Joined::of(of.writes)
                .records(&of.goods(), made_up)
                .records(&of.counts(), Vec::new)
                .answers(|asked| {
                    let is_it = asked.sql.contains("price <");
                    is_it.then(|| Answer::rows([(7_i64,)]))
                }),
        )
        .source(of.slow)
        .module(
            Module::new("goods")
                .place(BRANCH)
                .role(SEES)
                .role(KEEPS)
                .task::<Mark>()
                .routes([
                    of.goods().list("/api/goods", SIGNED_IN),
                    get("/api/goods/{id}", SEE, move |visit: Visit, Path(id): Path<i64>| {
                        let goods = one.clone();
                        async move { goods.one(&visit, &id).await.map(Json) }
                    })
                    .scoped(),
                    post("/api/goods", KEEP, move |visit: Visit, Json(new): Json<Given>| {
                        let goods = add.clone();
                        async move {
                            let made = goods.add(&visit, Twice::Double, |it| {
                                it.set(Goods::code, new.code.clone())
                                    .set(Goods::name, new.name.clone())
                                    .set(Goods::price, new.price)
                                    .set(Goods::site, new.site);
                            });
                            made.await.map(Json)
                        }
                    })
                    .scoped()
                    .repeatable("the test says when"),
                    put(
                        "/api/goods/{id}",
                        KEEP,
                        move |visit: Visit, Path(id): Path<i64>, Json(new): Json<Given>| {
                            let goods = alter.clone();
                            async move {
                                let done = goods.alter(&visit, Twice::Harmless, &id, |_, it| {
                                    it.set(Goods::code, new.code.clone())
                                        .set(Goods::name, new.name.clone())
                                        .set(Goods::price, new.price)
                                        .set(Goods::site, new.site);
                                    Ok(())
                                });
                                done.await.map(Json)
                            }
                        },
                    )
                    .scoped()
                    .repeatable("the last one counts"),
                    delete("/api/goods/{id}", KEEP, move |visit: Visit, Path(id): Path<i64>| {
                        let goods = remove.clone();
                        async move { goods.remove(&visit, Twice::Harmless, &id).await.map(Json) }
                    })
                    .scoped()
                    .repeatable("it is gone once"),
                    of.counts().list("/api/counts", SEE),
                    get("/api/cheap", SIGNED_IN, move |visit: Visit| {
                        let goods = seen.clone();
                        async move {
                            let seen = goods.seen(&visit.reader().await?).await?;
                            let mark = of.mark();
                            let (and, with) = seen.behind(values![Decimal::from(3)]);
                            let sql = format!("SELECT id FROM goods WHERE price < {mark} AND {and} ORDER BY id");
                            let found = look(&visit, of.writes, |there| {
                                let (sql, with) = (&sql, &with);
                                async move { there.all::<(i64,)>(sql, with.clone()).await }
                            });
                            Ok(Json(found.await?.into_iter().map(|(id,)| id).collect::<Vec<_>>()))
                        }
                    }),
                    get("/api/long", SIGNED_IN, move |visit: Visit| async move {
                        let asked = look(&visit, of.slow, |there| async move {
                            there.one::<(i64,)>(of.takes_long(), Vec::new()).await
                        });
                        asked.await.map(|(n,)| Json(n))
                    }),
                    get("/api/sneaks", SIGNED_IN, move |visit: Visit| async move {
                        let asked = look(&visit, of.slow, |there| async move {
                            there
                                .all::<(i64,)>("UPDATE goods SET price = 0", Vec::new())
                                .await
                        });
                        asked.await.map(|rows| Json(rows.len()))
                    }),
                    get("/api/asks", SIGNED_IN, move |visit: Visit| async move {
                        let asked = look(&visit, of.writes, |there| async move {
                            there.one::<(i64,)>("SELECT 1 AS n", Vec::new()).await
                        });
                        asked.await.map(|(n,)| Json(n))
                    }),
                    post("/api/crossed/{first}/{then}", SIGNED_IN, {
                        let both = Arc::new(tokio::sync::Barrier::new(2));
                        move |visit: Visit, Path(at): Path<Way>| {
                            let both = both.clone();
                            async move {
                                let Way { first, then } = at;
                                let has_met = AtomicBool::new(false);
                                let mark = of.mark();
                                let sql = format!(
                                    "UPDATE count_of SET many = many + 1 WHERE id = {mark}"
                                );
                                change(&visit, of.writes, Twice::Harmless, |there| {
                                    let (sql, both, has_met) = (&sql, &both, &has_met);
                                    let (first, then) = (first.clone(), then.clone());
                                    async move {
                                        there.change(sql, values![first]).await?;
                                        if !has_met.swap(true, SeqCst) {
                                            both.wait().await;
                                        }
                                        there.change(sql, values![then]).await.map(drop)
                                    }
                                })
                                .await
                            }
                        }
                    })
                    .repeatable("the test says when"),
                    post("/api/marks/{id}/{twice}", SIGNED_IN, {
                        move |tx: Tx, Path(at): Path<Marked>| async move {
                            let Marked { id, twice } = at;
                            let kind = kind.to_owned();
                            tx.enqueue(Mark { id, twice, kind })
                        }
                    }),
                ]),
        )
}

const TABLES_POSTGRES: &str = "
    CREATE TABLE goods (id bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, sku_code text NOT NULL UNIQUE, name text,
        price numeric(14,4) NOT NULL, site int NOT NULL, keeper text, counted timestamptz, until date, version int NOT NULL DEFAULT 1);
    CREATE TABLE count_of (id text PRIMARY KEY, many bigint NOT NULL);";
const TABLES_MYSQL: &str = "
    CREATE TABLE goods (id bigint AUTO_INCREMENT PRIMARY KEY, sku_code varchar(40) NOT NULL UNIQUE, name varchar(80),
        price decimal(14,4) NOT NULL, site int NOT NULL, keeper varchar(40), counted timestamp(6) NULL, until date, version int NOT NULL DEFAULT 1);
    CREATE TABLE count_of (id varchar(40) PRIMARY KEY, many bigint NOT NULL)";
const ROWS: &str = "
    INSERT INTO goods (sku_code, name, price, site, keeper, counted, until) VALUES
        ('N-1', 'Nail', 1.1001, 1, NULL, '2026-01-02 03:04:05.678901', '2027-01-31'),
        ('N-2', NULL, 2.5, 1, NULL, NULL, NULL),
        ('N-3', 'Rope 50%', 10, 1, 'Hal', NULL, '2028-02-29'),
        ('S-1', 'Saw', 1.1, 2, 'Hal', NULL, NULL),
        ('S-2', NULL, 7, 2, NULL, NULL, NULL),
        ('S-3', 'Awl', 99999999.9999, 2, NULL, NULL, NULL);
    INSERT INTO count_of VALUES ('a', 0), ('b', 0)";

enum Lies {
    Postgres(Blank),
    Mysql { root: String, name: String },
}

impl Lies {
    fn address(&self) -> String {
        match self {
            Self::Postgres(blank) => format!("{}?sslmode=disable", blank.owner),
            Self::Mysql { root, name } => format!("{root}/{name}?tls=off"),
        }
    }
    async fn does(&self, sql: &str) {
        match self {
            Self::Postgres(blank) => {
                let db = roka_database::single(&blank.owner).await.unwrap();
                db.batch_execute(sql).await.unwrap();
            }
            Self::Mysql { root, name } => {
                use mysql_async::prelude::Queryable as _;
                let mut db = mysql(&format!("{root}/{name}")).await;
                db.query_drop(sql).await.unwrap();
                db.disconnect().await.unwrap();
            }
        }
    }
    async fn number(&self, sql: &str) -> i64 {
        match self {
            Self::Postgres(blank) => {
                let db = roka_database::single(&blank.owner).await.unwrap();
                db.query_one(sql, &[]).await.unwrap().get(0)
            }
            Self::Mysql { root, name } => {
                use mysql_async::prelude::Queryable as _;
                let mut db = mysql(&format!("{root}/{name}")).await;
                let found: Option<i64> = db.query_first(sql).await.unwrap();
                db.disconnect().await.unwrap();
                found.unwrap()
            }
        }
    }
    async fn long_ones(&self) -> i64 {
        let sql = match self {
            Self::Postgres(blank) => format!(
                "SELECT count(*) FROM pg_stat_activity WHERE datname = '{}' AND state = 'active' AND query LIKE '%pg_sleep(60)%' AND pid <> pg_backend_pid()",
                blank.name
            ),
            Self::Mysql { name, .. } => format!(
                "SELECT count(*) FROM information_schema.processlist WHERE db = '{name}' AND info LIKE 'SELECT count(*) AS n%'"
            ),
        };
        self.number(&sql).await
    }
}

async fn mysql(url: &str) -> mysql_async::Conn {
    let opts = mysql_async::Opts::from_url(url).unwrap();
    let opts = mysql_async::OptsBuilder::from_opts(opts).prefer_socket(false);
    mysql_async::Conn::new(opts).await.unwrap()
}

struct Firm {
    app: TestApp,
    lies: Lies,
}

impl Firm {
    async fn postgres() -> Self {
        let bare = TestApp::start(App::new("bare", "0.1.0"), &[]).await;
        let lies = Lies::Postgres(bare.blank().await);
        lies.does(TABLES_POSTGRES).await;
        Self::with(POSTGRES, lies, &[]).await
    }
    async fn mysql(root: String) -> Self {
        use mysql_async::prelude::Queryable as _;
        let name = format!("test_{}", Uuid::new_v4().simple());
        let mut db = mysql(&root).await;
        db.query_drop(format!("CREATE DATABASE {name}"))
            .await
            .unwrap();
        db.disconnect().await.unwrap();
        let lies = Lies::Mysql { root, name };
        lies.does(TABLES_MYSQL).await;
        Self::with(MYSQL, lies, &[]).await
    }
    async fn with(of: Of, lies: Lies, more: &[(&str, &str)]) -> Self {
        lies.does(ROWS).await;
        let at = lies.address();
        let mut settings = vec![(STOCK_URL, at.as_str()), (SLOW_URL, at.as_str())];
        settings.extend(more);
        let app = TestApp::start(app(of), &settings).await;
        Self { app, lies }
    }
    async fn person(&self, name: &str, role: &str, at: Uuid) -> Client {
        let one = self.app.person(name).await;
        let at = at.to_string();
        let account = one.account().await;
        self.app.grant(&account, role, Some(("branch", &at))).await;
        one
    }

    async fn all(&self) {
        self.shows_what_may_be_seen().await;
        self.lists_as_its_own().await;
        self.goes_on_without_a_gap().await;
        self.writes_down_first().await;
        self.stops_what_takes_too_long().await;
        self.is_only_looked_at().await;
        self.begins_anew_after_a_deadlock().await;
        self.tells_what_is_not_as_agreed().await;
    }

    async fn shows_what_may_be_seen(&self) {
        let nora = self.person("nora", "sees", NORTH).await;
        let found = nora.get("/api/goods").await.ok();
        assert_eq!(
            (codes(&found), found["total"].as_i64()),
            (
                vec!["N-3", "N-2", "N-1"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
                Some(3)
            )
        );
        let nail = nora.get("/api/goods/1").await.ok();
        assert_eq!(nail["price"], "1.1001");
        assert_eq!(nail["counted"], "2026-01-02T03:04:05.678901Z");
        assert_eq!(nail["until"], "2027-01-31");
        nora.get("/api/goods/4").await.refused(404, "not_found");
        nora.get("/api/goods/400").await.refused(404, "not_found");

        let hal = self.app.person("hal").await;
        let id: Uuid = hal.account().await.parse().unwrap();
        let is = "INSERT INTO through.helper VALUES ($1, $2, 'Hal') RETURNING 1";
        self.app.sql::<i32>(is, &[&id, &SOUTH]).await;
        assert_eq!(codes(&hal.get("/api/goods").await.ok()), ["S-1", "N-3"]);
        assert_eq!(hal.get("/api/cheap").await.ok(), json!([4]));

        let admin = self.app.admin().await;
        assert_eq!(codes(&admin.get("/api/goods").await.ok()).len(), 6);
        assert_eq!(admin.get("/api/cheap").await.ok(), json!([1, 2, 4]));
        let no = nora.get("/api/counts").await;
        no.refused(403, "not_allowed");
        assert_eq!(admin.get("/api/counts").await.ok()["total"], 2);
    }

    async fn lists_as_its_own(&self) {
        let admin = self.app.admin().await;
        for (asked, wanted) in [
            ("code=N-1,S-1", vec!["S-1", "N-1"]),
            ("code=!N-1,!S-1,!S-2,!S-3", vec!["N-3", "N-2"]),
            ("price=2..10", vec!["S-2", "N-3", "N-2"]),
            ("price=1.1001", vec!["N-1"]),
            ("name=", vec!["S-2", "N-2"]),
            ("name=!&price=5..", vec!["S-3", "N-3"]),
            ("until=2027-01-01..2027-12-31", vec!["N-1"]),
            ("search=50%25", vec!["N-3"]),
            ("search=Rope%20N-", vec!["N-3"]),
            ("search=_", vec![]),
            (
                "sort=-site,price&price=..7",
                vec!["S-1", "S-2", "N-1", "N-2"],
            ),
            (
                "sort=site,-price&price=..7",
                vec!["N-2", "N-1", "S-2", "S-1"],
            ),
            ("page=2&page_size=4", vec!["N-2", "N-1"]),
        ] {
            let found = admin.get(&format!("/api/goods?{asked}")).await.ok();
            assert_eq!(codes(&found), wanted, "{asked}");
        }
        for wrong in [
            "price=much",
            "site=1",
            "sort=price",
            "price=!1,2",
            "page=0",
            "cursor=x",
        ] {
            let no = admin.get(&format!("/api/goods?{wrong}")).await;
            let code = if wrong == "cursor=x" {
                "cursor_invalid"
            } else {
                "query_invalid"
            };
            no.refused(400, code);
        }
    }

    async fn goes_on_without_a_gap(&self) {
        let admin = self.app.admin().await;
        for order in [
            "",
            "&sort=name",
            "&sort=-name",
            "&sort=-site,price",
            "&sort=site,-price",
        ] {
            let whole = admin.get(&format!("/api/goods?{order}")).await.ok();
            let mut found = Vec::new();
            let mut at = String::new();
            for _ in 0..4 {
                let asked = format!("/api/goods?limit=2{order}{at}");
                let part = admin.get(&asked).await.ok();
                found.extend(codes(&part));
                let Some(next) = part["next_cursor"].as_str() else {
                    at.clear();
                    break;
                };
                at = format!("&cursor={next}");
            }
            assert_eq!((found, at.as_str()), (codes(&whole), ""), "{order}");
        }
    }

    async fn writes_down_first(&self) {
        let keeps = self.person("kim", "keeps", NORTH).await;
        let new = |code: &str, site| json!({"code": code, "name": "Wire", "price": "0.0001", "site": site});
        let made = keeps.post("/api/goods", new("N-9", 1)).await.ok();
        assert_eq!(
            (&made["price"], &made["version"]),
            (&json!("0.0001"), &json!(1))
        );
        let id = made["id"].as_i64().unwrap();
        let again = keeps.post("/api/goods", new("N-9", 1)).await;
        again.refused(409, "already_exists");
        let there = keeps.post("/api/goods", new("S-9", 2)).await;
        there.refused(403, "not_allowed");
        let long = "x".repeat(200);
        if matches!(self.lies, Lies::Mysql { .. }) {
            let no = keeps.post("/api/goods", new(&long, 1)).await;
            no.refused(422, "input_invalid");
        }
        let one = format!("/api/goods/{id}");
        let seen = |version: &str| keeps.copied().with_header("if-match", version);
        let done = seen("\"1\"").put(&one, new("N-10", 1)).await.ok();
        assert_eq!(
            (&done["code"], &done["version"]),
            (&json!("N-10"), &json!(2))
        );
        let late = seen("\"1\"").put(&one, new("N-11", 1)).await;
        late.refused(409, "changed_meanwhile");
        let away = keeps.put(&one, new("N-10", 2)).await;
        away.refused(403, "not_allowed");
        keeps
            .put("/api/goods/5", new("S-2", 1))
            .await
            .refused(404, "not_found");
        keeps.delete(&one).await.ok();
        keeps.delete(&one).await.refused(404, "not_found");
        let left = "SELECT count(*) FROM goods WHERE sku_code IN ('N-9', 'N-10', 'N-11', 'S-9')";
        assert_eq!(self.lies.number(left).await, 0);

        let lines: Vec<Value> = self
            .app
            .sql(
                "SELECT jsonb_build_array(action, outcome, detail->'op', detail->'id', changes->'code', codes) FROM roka.audit WHERE detail->>'source' = 'stock' ORDER BY id",
                &[],
            )
            .await;
        let gone = json!(["not_allowed", "out_of_scope", "goods.keep"]);
        let begun = |action: &str, op: &str, id: Value| {
            json!([format!("{action}.begun"), "done", op, id, null, []])
        };
        let (add, put, delete) = ("post_goods", "put_goods_id", "delete_goods_id");
        let mut wanted = vec![
            begun(add, "insert", json!(null)),
            json!([add, "done", "insert", id, [null, "N-9"], []]),
            begun(add, "insert", json!(null)),
            json!([add, "refused", "insert", null, null, ["already_exists"]]),
            begun(add, "insert", json!(null)),
            json!([add, "refused", "insert", null, null, gone]),
        ];
        if matches!(self.lies, Lies::Mysql { .. }) {
            wanted.push(begun(add, "insert", json!(null)));
            wanted.push(json!([
                add,
                "refused",
                "insert",
                null,
                null,
                ["input_invalid"]
            ]));
        }
        wanted.extend([
            begun(put, "update", json!(id)),
            json!([put, "done", "update", id, ["N-9", "N-10"], []]),
            begun(put, "update", json!(id)),
            json!([put, "refused", "update", id, null, ["changed_meanwhile"]]),
            begun(put, "update", json!(id)),
            json!([put, "refused", "update", id, null, gone]),
            begun(put, "update", json!(5)),
            json!([put, "refused", "update", 5, null, ["not_found"]]),
            begun(delete, "delete", json!(id)),
            json!([delete, "done", "delete", id, ["N-10", null], []]),
            begun(delete, "delete", json!(id)),
            json!([delete, "refused", "delete", id, null, ["not_found"]]),
        ]);
        let ends = |line: &Value, action: &str| {
            let name = line[0].as_str().unwrap();
            name.rsplit_once('.').map_or(name == action, |(_, _)| true)
        };
        assert_eq!(lines.len(), wanted.len(), "{lines:#?}");
        for (line, wanted) in lines.iter().zip(&wanted) {
            assert_eq!(
                line.as_array().unwrap()[1..],
                wanted.as_array().unwrap()[1..],
                "{line}"
            );
            assert!(ends(line, wanted[0].as_str().unwrap()), "{line} {wanted}");
            let is_begun = |line: &Value| line[0].as_str().unwrap().ends_with(".begun");
            assert_eq!(is_begun(line), is_begun(wanted), "{line}");
        }
    }

    async fn stops_what_takes_too_long(&self) {
        let admin = self.app.admin().await;
        let begun = Instant::now();
        let (one, other) = tokio::join!(admin.get("/api/long"), admin.get("/api/long"));
        for no in [&one, &other] {
            no.refused(503, "source_away");
            assert_eq!(no.body["values"]["name"], "slow", "{:?}", no.body);
        }
        assert!(begun.elapsed() < Duration::from_secs(4));
        until::holds("the statements are stopped there", async || {
            self.lies.long_ones().await == 0
        })
        .await;
        let ready = self.app.anyone().get("/readyz").await;
        assert_eq!(ready.status, 200);
        assert_eq!(admin.get("/api/asks").await.ok(), 1);
    }

    async fn is_only_looked_at(&self) {
        let admin = self.app.admin().await;
        let no = admin.get("/api/sneaks").await;
        assert_eq!(no.status, 500, "{:?}", no.body);
        let why = no.body["cause"].as_str().unwrap();
        let looked = "something is written where only is looked";
        assert!(why.contains(looked), "{why}");
        let zero = "SELECT count(*) FROM goods WHERE price = 0";
        assert_eq!(self.lies.number(zero).await, 0);
    }

    async fn begins_anew_after_a_deadlock(&self) {
        let admin = self.app.admin().await;
        let (a, b) = tokio::join!(
            admin.post("/api/crossed/a/b", json!({})),
            admin.post("/api/crossed/b/a", json!({}))
        );
        a.ok();
        b.ok();
        let sum = "SELECT CAST(sum(many) AS signed) FROM count_of";
        let sum = match self.lies {
            Lies::Postgres(_) => sum.replace("signed", "bigint"),
            Lies::Mysql { .. } => sum.to_owned(),
        };
        assert_eq!(self.lies.number(&sum).await, 4);
    }

    async fn tells_what_is_not_as_agreed(&self) {
        let admin = self.app.admin().await;
        self.lies
            .does("ALTER TABLE goods RENAME COLUMN sku_code TO code_of")
            .await;
        let no = admin.get("/api/goods").await;
        no.refused(502, "source_unfit");
        assert_eq!(no.body["values"]["name"], "stock");
        let said = checked(&self.app).await;
        let wrong = "--   the source stock: goods is not as was agreed";
        assert!(said.iter().any(|line| line.starts_with(wrong)), "{said:#?}");
        let open = "--   the source stock answers";
        assert!(said.iter().any(|line| line.starts_with(open)), "{said:#?}");
        self.app.program.run_round("watch.look").await.unwrap();
        self.lies
            .does("ALTER TABLE goods RENAME COLUMN code_of TO sku_code")
            .await;
        admin.get("/api/goods").await.ok();
        let said = checked(&self.app).await;
        let well = "ok   the source stock: its tables are as was agreed";
        assert!(said.iter().any(|line| line.starts_with(well)), "{said:#?}");
    }
}

async fn checked(app: &TestApp) -> Vec<String> {
    let mut said = Vec::new();
    let done = app.program.check(|line| said.push(line.to_owned())).await;
    done.unwrap();
    said
}

fn codes(found: &Value) -> Vec<String> {
    let all = found["data"].as_array().unwrap().iter();
    all.map(|one| one["code"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn another_postgresql_is_looked_at_and_written_to() {
    Firm::postgres().await.all().await;
}

fn at_nobody() -> String {
    "postgres://nobody:secret@127.0.0.1:1/stock?sslmode=disable".to_owned()
}

async fn with_address(source: App, more: &[(&str, &str)]) -> TestApp {
    TestApp::start(source, more).await
}

#[tokio::test]
async fn one_that_is_away_keeps_nothing_else_from_going_on() {
    let at = at_nobody();
    let app = with_address(app(POSTGRES), &[(STOCK_URL, &at), (SLOW_URL, &at)]).await;
    let admin = app.admin().await;
    let no = admin.get("/api/goods").await;
    no.refused(503, "source_away");
    assert_eq!(no.body["values"]["name"], "stock");
    let said = no.body.to_string();
    assert!(
        !said.contains("nobody") && !said.contains("127.0.0.1"),
        "{said}"
    );
    assert!(no.headers.contains_key("retry-after"));
    assert_eq!(app.anyone().get("/readyz").await.status, 200);
    let said = checked(&app).await;
    let away = "--   the source stock is away";
    assert!(said.iter().any(|line| line.starts_with(away)), "{said:#?}");
    assert!(
        !said.iter().any(|line| line.contains("secret")),
        "{said:#?}"
    );

    admin.post("/api/marks/a/false", json!({})).await.ok();
    app.work().await;
    let tries = "SELECT count(*) FROM roka_tasks.task WHERE name = 'goods.mark' AND NOT stopped AND tries = 1";
    assert_eq!(app.sql::<i64>(tries, &[]).await, [1], "it is tried again");
}

#[tokio::test]
async fn what_the_system_cannot_do_without_makes_it_not_ready() {
    const NEEDED: Source = Source::postgres("stock", STOCK_URL, "The goods").needed();
    let system = || App::new("needed", "0.1.0").source(NEEDED);
    let is_ready = async |app: &TestApp| app.anyone().get("/readyz").await.status == 200;
    let app = with_address(system(), &[(STOCK_URL, &at_nobody())]).await;
    assert!(!is_ready(&app).await);
    let blank = app.blank().await;
    let at = format!("{}?sslmode=disable", blank.owner);
    let app = with_address(system(), &[(STOCK_URL, &at)]).await;
    until::holds("it is ready once the source answers", async || {
        is_ready(&app).await
    })
    .await;
}

#[tokio::test]
async fn an_address_that_is_none_does_not_start() {
    for (at, wanted) in [
        (None, "APP_TEST_STOCK_URL is not set"),
        (Some("mysql://a:b@h/d"), STOCK_URL),
        (Some("not one"), STOCK_URL),
    ] {
        let all = |name: &str| match name {
            STOCK_URL => at.map(str::to_owned),
            _ => Some(at_nobody()),
        };
        let joined = vec![Joined::of(POSTGRES.writes)];
        let opened = roka::sources::Sources::open(joined, all, |_| true, false);
        let error = opened.map(drop).unwrap_err();
        assert!(format!("{error:#}").contains(wanted), "{error:#}");
    }
}

async fn cuts_at_commit(to: String) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        loop {
            let (mut near, _) = listener.accept().await.unwrap();
            let mut far = TcpStream::connect(&to).await.unwrap();
            tokio::spawn(async move {
                let (mut one, mut other) = (vec![0; 1 << 16], vec![0; 1 << 16]);
                loop {
                    tokio::select! {
                        n = near.read(&mut one) => {
                            let Some(said) = n.ok().filter(|n| *n > 0).map(|n| &one[..n]) else { return };
                            far.write_all(said).await.unwrap();
                            if said.windows(6).any(|part| part == b"COMMIT") {
                                return;
                            }
                        }
                        n = far.read(&mut other) => {
                            let Some(said) = n.ok().filter(|n| *n > 0).map(|n| &other[..n]) else { return };
                            near.write_all(said).await.unwrap();
                        }
                    }
                }
            });
        }
    });
    at
}

#[tokio::test]
async fn whether_it_was_written_is_not_known_where_it_breaks_at_the_end() {
    let firm = Firm::postgres().await;
    let Lies::Postgres(blank) = &firm.lies else {
        return;
    };
    let (before, rest) = blank.owner.rsplit_once('@').unwrap();
    let (host, name) = rest.split_once('/').unwrap();
    let through = cuts_at_commit(host.to_owned()).await;
    let at = format!("{before}@{through}/{name}?sslmode=disable");
    let app = firm.app.again(app(POSTGRES), &[(STOCK_URL, &at)]).await;
    let admin = app.admin().await;
    let new = json!({"code": "Z-1", "name": null, "price": "1", "site": 1});
    let no = admin.post("/api/goods", new).await;
    no.refused(502, "source_write_unknown");
    let begun = "SELECT count(*) FROM roka.audit WHERE detail->>'op' = 'insert' AND (action LIKE '%.begun' OR codes = '{source_write_unknown}') AND detail->>'source' = 'stock'";
    assert_eq!(app.sql::<i64>(begun, &[]).await, [2]);
    let other = json!({"code": "Z-2", "name": null, "price": "1", "site": 1});
    let no = admin.put("/api/goods/1", other).await;
    no.refused(503, "source_away");

    for (twice, stopped) in [(true, 0_i64), (false, 1)] {
        let asked = format!("/api/marks/a/{twice}");
        admin.post(&asked, json!({})).await.ok();
        app.work().await;
        let sql = "SELECT count(*) FROM roka_tasks.task WHERE name = 'goods.mark' AND stopped";
        assert_eq!(app.sql::<i64>(sql, &[]).await, [stopped], "{twice}");
    }
}

#[tokio::test]
async fn a_task_writes_there_once_what_may_be_done_once() {
    let firm = Firm::postgres().await;
    let admin = firm.app.admin().await;
    admin.post("/api/marks/a/false", json!({})).await.ok();
    admin.post("/api/marks/b/true", json!({})).await.ok();
    firm.app.work().await;
    let sum = "SELECT sum(many)::bigint FROM count_of WHERE many = 1";
    assert_eq!(firm.lies.number(sum).await, 2);
    let left: Vec<i64> = firm
        .app
        .sql("SELECT count(*) FROM roka_tasks.task", &[])
        .await;
    assert_eq!(left, [0]);
}

#[tokio::test]
async fn nobody_brings_more_places_than_fit() {
    const FEW: Source = Source::postgres("stock", STOCK_URL, "The goods");
    let many = |n: i32| {
        let his = Sight::his(Goods::site, move |_| async move {
            Ok((0..n).collect::<Vec<_>>())
        });
        Records::<Goods, _>::of(FEW).seen_by(his)
    };
    let blind = Records::<Goods, _>::of(FEW);
    let bare = TestApp::start(App::new("bare", "0.1.0"), &[]).await;
    let lies = Lies::Postgres(bare.blank().await);
    lies.does(TABLES_POSTGRES).await;
    lies.does(ROWS).await;
    let system = App::new("many", "0.1.0").source(FEW).module(
        Module::new("goods").routes([
            many(10_000).list("/api/fits", SIGNED_IN),
            many(10_001)
                .list("/api/too-many", SIGNED_IN)
                .named("too_many"),
            blind.list("/api/blind", SIGNED_IN).named("blind"),
        ]),
    );
    let app = TestApp::start(system, &[(STOCK_URL, &lies.address())]).await;
    let ann = app.person("ann").await;
    assert_eq!(ann.get("/api/fits").await.ok()["total"], 6);
    ann.get("/api/too-many")
        .await
        .refused(422, "source_too_wide");
    assert_eq!(ann.get("/api/blind").await.ok()["total"], 0);
}

#[tokio::test]
async fn in_a_system_for_trying_nothing_goes_to_the_real_one() {
    let bare = TestApp::start(App::new("bare", "0.1.0"), &[]).await;
    let lies = Lies::Postgres(bare.blank().await);
    lies.does(TABLES_POSTGRES).await;
    let host = "127.0.0.1";
    let develop = ("APP_SYSTEM", "develop");
    let firm = Firm::with(POSTGRES, lies, &[develop]).await;
    let nora = firm.person("nora", "keeps", NORTH).await;
    assert_eq!(codes(&nora.get("/api/goods").await.ok()), ["made-1"]);
    let new = json!({"code": "N-1", "name": "Nail", "price": "2", "site": 1});
    let made = nora.post("/api/goods", new.clone()).await.ok();
    assert_eq!((&made["id"], &made["version"]), (&json!(3), &json!(1)));
    let away = json!({"code": "N-1", "name": "Nail", "price": "2", "site": 2});
    nora.put("/api/goods/3", away)
        .await
        .refused(403, "not_allowed");
    let one = nora.with_header("if-match", "\"1\"");
    assert_eq!(
        one.put("/api/goods/3", new.clone()).await.ok()["version"],
        2
    );
    one.put("/api/goods/3", new)
        .await
        .refused(409, "changed_meanwhile");
    assert_eq!(
        codes(&one.get("/api/goods?search=nail&sort=name").await.ok()),
        ["N-1"]
    );
    assert_eq!(one.get("/api/cheap").await.ok(), json!([7]));
    one.get("/api/asks")
        .await
        .refused(422, "stock_not_simulated");
    assert_eq!(firm.lies.number("SELECT count(*) FROM goods").await, 6);

    let admin = firm.app.admin().await;
    let sent = admin.get("/api/outside/stock/sent").await.ok();
    assert!(sent.to_string().contains("INSERT INTO"), "{sent}");
    for (of, answers, at) in [("stock", "refuses", "asks"), ("slow", "silent", "long")] {
        let how = format!("/api/outside/{of}/answers");
        admin.put(&how, json!({"answers": answers})).await.ok();
        let no = admin.get(&format!("/api/{at}")).await;
        no.refused(503, "source_away");
        assert_eq!(no.body["values"]["name"], of);
    }
    let is = json!({"simulated": false});
    let no = admin.put("/api/outside/stock", is.clone()).await;
    no.refused(422, "not_switchable");

    let tested = format!("stock@{host}");
    let again = firm
        .app
        .again(app(POSTGRES), &[("APP_TEST_ACCOUNTS", &tested)])
        .await;
    let admin = again.admin().await;
    admin.put("/api/outside/stock", is).await.ok();
    assert_eq!(admin.get("/api/asks").await.ok(), 1);
    assert_eq!(codes(&admin.get("/api/goods").await.ok()).len(), 6);
}

fn given(name: &str) -> String {
    let at = std::env::var(name);
    at.unwrap_or_else(|_| panic!("{name} is not set: the address of one to try this with"))
}

#[tokio::test]
#[ignore = "wants a MySQL"]
async fn a_mysql_is_looked_at_and_written_to() {
    Firm::mysql(given("APP_TEST_MYSQL_URL")).await.all().await;
}

#[tokio::test]
#[ignore = "wants a MariaDB"]
async fn a_mariadb_is_looked_at_and_written_to() {
    Firm::mysql(given("APP_TEST_MARIADB_URL")).await.all().await;
}

#[tokio::test]
#[ignore = "wants a MySQL"]
async fn a_mysql_nobody_vouches_for_is_away() {
    let firm = Firm::mysql(given("APP_TEST_MYSQL_URL")).await;
    let sealed = firm.lies.address().replace("?tls=off", "");
    let unknown = sealed.replace("127.0.0.1", "localhost");
    firm.app.admin().await;
    for (name, at, answers) in [("ann", &sealed, 503), ("ben", &unknown, 200)] {
        let app = firm.app.again(app(MYSQL), &[(STOCK_URL, at)]).await;
        let got = app.person(name).await.get("/api/asks").await;
        assert_eq!(got.status, answers, "{at}: {:?}", got.body);
    }
}
