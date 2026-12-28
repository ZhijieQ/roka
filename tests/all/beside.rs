//! Records that go with another's (`Module::goes_with`): remarks beside a crate and beside a shelf, two kinds in one table
//! (`Resource::AMONG`). They are seen by who sees what they are beside, but for whoever has only that one shared with him (`unshared`), and go
//! when it goes, with what they had and what goes with them.
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::{
    core::{Along, MANAGE_BIN},
    prelude::*,
};
use roka_testing::{TestApp, json};

use crate::{none_begins, none_begins_with_a_database};

const HANDLE: Permission = Permission::new("crates.handle", "Handle the crates");
const HANDLER: Role = Role::new("handler", "Handles the crates", &[HANDLE]);
const BIN_KEEPER: Role = Role::new("bin_keeper", "Looks after the bin", &[MANAGE_BIN]);

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Crate {
    id: Id<Crate>,
    owner_id: Id<Account>,
    name: String,
}
impl Resource for Crate {
    const NAME: &'static str = "crate";
    const TABLE: &'static str = "through.chest";
    const SHAREABLE: bool = true;
    fn owner() -> Option<OwnerColumn<Self>> {
        Some(Crate::owner_id.into())
    }
    fn visible() -> Rule<Self> {
        owned().or(may(HANDLE))
    }
    fn label() -> Option<Label<Self>> {
        Some(Crate::name.into())
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Shelf {
    id: Id<Shelf>,
    name: String,
}
impl Resource for Shelf {
    const NAME: &'static str = "shelf";
    const TABLE: &'static str = "through.shelf";
    fn visible() -> Rule<Self> {
        may(HANDLE)
    }
}

/// Under what, by the word that stands in the table.
macro_rules! remark {
    ($name:ident, $of:ty, $called:literal, $word:literal) => {
        #[derive(Clone, Debug, Serialize, Schema, Record)]
        struct $name {
            id: Id<$name>,
            under: String,
            record_id: Id<$of>,
            by_whom: Id<Account>,
            #[record(personal)]
            text: String,
        }
        impl Resource for $name {
            const NAME: &'static str = $called;
            const TABLE: &'static str = "through.aside";
            const AMONG: Option<(&'static str, &'static str)> = Some(("under", $word));
            fn owner() -> Option<OwnerColumn<Self>> {
                Some($name::by_whom.into())
            }
            fn subject() -> Option<OwnerColumn<Self>> {
                Some($name::by_whom.into())
            }
            fn visible() -> Rule<Self> {
                let beside = along($name::record_id);
                $name::under.is($word).and(unshared(beside))
            }
        }
    };
}
remark!(CrateRemark, Crate, "crate_remark", "crate");
remark!(ShelfRemark, Shelf, "shelf_remark", "shelf");

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Mark {
    id: Id<Mark>,
    remark_id: Id<CrateRemark>,
}
impl Resource for Mark {
    const NAME: &'static str = "mark";
    const TABLE: &'static str = "through.mark";
    fn visible() -> Rule<Self> {
        along(Mark::remark_id)
    }
}

#[derive(Deserialize, Schema)]
struct Said {
    text: String,
    file: Option<Id<File>>,
}

fn remark(tx: &Tx, record_id: Id<Crate>, text: String) -> Result<CrateRemark> {
    Ok(CrateRemark {
        id: tx.new_id(),
        under: "crate".to_owned(),
        record_id,
        by_whom: tx.account()?,
        text,
    })
}

async fn say(
    tx: Tx,
    Path(under): Path<Id<Crate>>,
    Json(input): Json<Said>,
) -> Result<Created<CrateRemark>> {
    let it = remark(&tx, under, input.text)?;
    let saying = Operation::new("say", CrateRemark::visible()).takes_files(&["image/png"]);
    tx.insert_by(&it, saying).await?;
    tx.attach(&it, &input.file.into_iter().collect::<Vec<_>>())
        .await?;
    tx.insert(&Mark {
        id: tx.new_id(),
        remark_id: it.id,
    })
    .await?;
    let owner = tx.find(under).await?.owner_id;
    let of = Text::words("crates.of", json!({"crate": Text::called(under)}));
    let with = json!({"of": Text::within(&of), "crate": Text::called(under)});
    tx.notify(owner, Notice::words("crates.said", with).about(it.id))?;
    Ok(Created(it))
}

async fn wrongly(tx: Tx, Path(under): Path<Id<Crate>>) -> Result<()> {
    let it = CrateRemark {
        under: "shelf".to_owned(),
        ..remark(&tx, under, "x".to_owned())?
    };
    tx.insert(&it).await
}

async fn one(db: Reader, Path(id): Path<Id<CrateRemark>>) -> Result<Json<CrateRemark>> {
    Ok(Json(db.find(id).await?))
}

async fn all_of_shelves(db: Reader) -> Result<Json<i64>> {
    let every = db.unchecked("how many there are, whoever sees them");
    Ok(Json(every.count::<ShelfRemark>(anyone()).await?))
}

async fn forget(tx: Tx, Path(id): Path<Id<Crate>>) -> Result<()> {
    let it = tx.lock(id, owned()).await?;
    tx.delete(&it).await
}

fn module() -> Module {
    Module::new("crates")
        .resource::<Crate>()
        .shareable::<Crate>()
        .resource::<Shelf>()
        .resource::<CrateRemark>()
        .resource::<ShelfRemark>()
        .resource::<Mark>()
        .goes_with(CrateRemark::record_id)
        .goes_with(ShelfRemark::record_id)
        .goes_with(Mark::remark_id)
        .along(Along {
            name: "readings",
            table: "through.reading",
            kind: "kind",
            record: "record_id",
            lets_go: None,
        })
        .role(HANDLER)
        .role(BIN_KEEPER)
        .notices(&["crates.said"])
        .routes([
            list(
                "/api/remarks",
                SIGNED_IN,
                Listing::<CrateRemark>::new().filter(CrateRemark::record_id),
            ),
            get("/api/remarks/{id}", SIGNED_IN, one),
            post("/api/crates/{id}/remarks", SIGNED_IN, say),
            post("/api/crates/{id}/wrongly", SIGNED_IN, wrongly),
            delete("/api/crates/{id}", SIGNED_IN, forget),
            get("/api/shelf-remarks", SIGNED_IN, all_of_shelves),
        ])
}

pub(crate) fn crates() -> App {
    App::new("beside", "0.1.0")
        .migrations(migrations!("through"))
        .words(
            r#"{
                "crates.said": {"en": "Something was said {of}; {crate}"},
                "crates.of": {"en": "under {crate}"}
            }"#,
        )
        .module(module())
}

#[tokio::test]
async fn what_is_beside_a_record_is_seen_with_it_but_not_by_a_share_and_goes_with_it() {
    let app = TestApp::start(crates(), &[]).await;
    let (ann, bob, cid) = (
        app.person("ann").await,
        app.person("bob").await,
        app.person("cid").await,
    );
    app.grant(&bob.account().await, "handler", None).await;
    let owner: uuid::Uuid = ann.account().await.parse().unwrap();
    let (id, shelf) = (uuid::Uuid::from_u128(1), uuid::Uuid::from_u128(2));
    let db = app.owner_connection().await;
    let sql = "INSERT INTO through.chest VALUES ($1, $2, 'tea')";
    db.execute(sql, &[&id, &owner]).await.unwrap();
    // One of the other kind in the same table, with the same record: that the ids differ is chance.
    let other = "INSERT INTO through.aside VALUES ($1, 'shelf', $2, $3, 'of a shelf')";
    db.execute(other, &[&shelf, &id, &owner]).await.unwrap();
    let read = "INSERT INTO through.reading VALUES ('crate', $1, $2), ('shelf', $1, $2)";
    db.execute(read, &[&id, &owner]).await.unwrap();

    let file = bob
        .upload("a.png", crate::picture::PIXEL.to_vec())
        .await
        .ok();
    let said = bob
        .post(
            &format!("/api/crates/{id}/remarks"),
            json!({"text": "wet", "file": file["id"]}),
        )
        .await
        .ok();
    let at = format!("/api/remarks/{}", said["id"].as_str().unwrap());
    ann.get(&at).await.ok();
    let under = format!("/api/remarks?record_id={id}");
    assert_eq!(ann.get(&under).await.ok()["total"], json!(1));
    // The other kind's is not among them, whoever asks and past every rule.
    ann.get(&format!("/api/remarks/{shelf}"))
        .await
        .refused(404, "not_found");
    assert_eq!(ann.get("/api/shelf-remarks").await.ok(), json!(1));
    let wrong = format!("/api/crates/{id}/wrongly");
    assert_eq!(ann.post(&wrong, json!({})).await.status, 500);

    // Whoever sees nothing of the crate sees nothing under it and says nothing there; nor does one it was shared with alone.
    let cid_id = cid.account().await;
    for shared in [false, true] {
        if shared {
            let share = json!({"account_id": cid_id, "kind": "crate", "record_id": id, "permissions": ["crates.handle"]});
            ann.post("/api/shares", share).await.ok();
        }
        cid.get(&at).await.refused(404, "not_found");
        assert_eq!(cid.get(&under).await.ok()["total"], json!(0));
        cid.post(
            &format!("/api/crates/{id}/remarks"),
            json!({"text": "hello"}),
        )
        .await
        .refused(403, "not_allowed");
    }

    // What a notice names is called as it is by now, or by nothing.
    app.work().await;
    let first = || async { ann.get("/api/me/notices").await.ok()["data"][0]["text"].clone() };
    assert_eq!(first().await, "Something was said under tea; tea");
    db.execute("UPDATE through.chest SET name = 'coffee'", &[])
        .await
        .unwrap();
    assert_eq!(first().await, "Something was said under coffee; coffee");

    ann.delete(&format!("/api/crates/{id}")).await.ok();
    assert_eq!(first().await, "Something was said under somebody; somebody");
    let left = app
        .sql::<String>("SELECT 'remark ' || under FROM through.aside UNION ALL SELECT 'mark' FROM through.mark UNION ALL SELECT 'read ' || kind FROM through.reading UNION ALL SELECT 'file' FROM roka_files.file WHERE record_id IS NOT NULL ORDER BY 1", &[])
        .await;
    assert_eq!(left, ["file", "read shelf", "remark shelf"]);
    let kept = app
        .sql::<String>("SELECT concat_ws(' ', kind, op, changes::text) FROM roka.audit WHERE op = 'delete' AND kind <> 'crate' ORDER BY kind", &[])
        .await;
    assert!(
        kept.len() == 2 && kept[0].contains("crate_remark") && !kept[0].contains("wet"),
        "{kept:?}"
    );
}

/// Whoever goes empties his own words, of each kind once.
#[tokio::test]
async fn his_words_of_each_kind_in_the_table_are_known_once_and_go_with_him() {
    let app = TestApp::start(crates(), &[]).await;
    let ann = app.person("ann").await;
    let owner: uuid::Uuid = ann.account().await.parse().unwrap();
    let db = app.owner_connection().await;
    for (under, text) in [("crate", "one"), ("shelf", "two")] {
        let sql =
            "INSERT INTO through.aside VALUES (gen_random_uuid(), $1, gen_random_uuid(), $2, $3)";
        db.execute(sql, &[&under, &owner, &text]).await.unwrap();
    }
    let known = ann.post("/api/me/known", json!({})).await.ok().to_string();
    assert_eq!(known.matches("\"one\"").count(), 1, "{known}");
    assert_eq!(known.matches("\"two\"").count(), 1, "{known}");
    ann.post("/api/me/close", json!({})).await.ok();
    let left = app
        .sql::<String>("SELECT text FROM through.aside", &[])
        .await;
    assert_eq!(left, ["", ""]);
}

#[tokio::test]
async fn what_goes_with_nothing_or_with_itself_does_not_start() {
    #[derive(Clone, Debug, Serialize, Schema, Record)]
    struct Ring {
        id: Id<Ring>,
        remark_id: Id<Ring>,
    }
    impl Resource for Ring {
        const NAME: &'static str = "ring";
        const TABLE: &'static str = "through.mark";
        fn visible() -> Rule<Self> {
            may(HANDLE)
        }
    }
    let app = |module: Module| App::new("beside", "0.1.0").module(module);
    none_begins([
        (
            app(Module::new("rings")
                .resource::<Ring>()
                .goes_with(Ring::remark_id)),
            "ring goes with itself",
        ),
        (
            app(Module::new("marks")
                .resource::<Mark>()
                .goes_with(Mark::remark_id)),
            "crate_remark is no kind of record known here",
        ),
    ])
    .await;
    let _ = none_begins_with_a_database::<0>;
}
