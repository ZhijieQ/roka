//! What is kept sealed and yet found by all of it (`Marked`).
#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka::prelude::*;
use roka_testing::{TestApp, json};

const KNOW: Permission = Permission::new("people.know", "Know people by their passports");

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Person {
    id: Id<Person>,
    name: String,
    passport: Option<Marked>,
}

impl Resource for Person {
    const NAME: &'static str = "person";
    const TABLE: &'static str = "through.person";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Deserialize, Schema)]
struct Says {
    name: String,
    passport: Option<String>,
}

async fn put_in(tx: Tx, Json(input): Json<Says>) -> Result<Json<Person>> {
    let id = tx.new_id();
    let passport = input.passport.map(|d| tx.seal(Person::passport, id, &d));
    let it = Person {
        id,
        name: input.name,
        passport: passport.transpose()?,
    };
    tx.insert(&it).await?;
    Ok(Json(it))
}

#[derive(Deserialize, Schema)]
struct By {
    passport: String,
}

/// A POST, so that the number stands in no address, which are kept in logs.
async fn known_by(db: Tx, Json(by): Json<By>) -> Result<Json<Option<Person>>> {
    Ok(Json(
        db.find_sealed(Person::passport, &by.passport, may(KNOW))
            .await?,
    ))
}

async fn passport(db: Reader, Path(id): Path<Id<Person>>) -> Result<Json<Option<String>>> {
    Ok(Json(db.reveal(Person::passport, id, may(KNOW)).await?))
}

fn app() -> App {
    App::new("sealed", "0.1.0")
        .migrations(migrations!("through"))
        .module(
            Module::new("people")
                .resource::<Person>()
                .permissions(&[KNOW])
                .routes([
                    post("/api/people", SIGNED_IN, put_in),
                    post("/api/people/known", SIGNED_IN, known_by),
                    get("/api/people/{id}/passport", SIGNED_IN, passport),
                ]),
        )
}

/// Nothing in a block is found by its mark, so it does not go into one.
#[tokio::test]
#[should_panic(expected = "is looked for by its sealed passport")]
async fn what_is_found_by_a_mark_is_not_pressed() {
    let pressed = Module::new("pressed").may_be_pressed("through.person", "nobody counts them");
    TestApp::start(app().module(pressed), &[]).await;
}

#[tokio::test]
async fn what_is_sealed_with_a_mark_is_found_by_all_of_it_and_is_there_once() {
    let old = format!("old:{}", "cd".repeat(32));
    let app = TestApp::start(app(), &[("APP_KEYS", &old)]).await;
    let (admin, bob) = (app.admin().await, app.person("bob").await);
    let ann = json!({"name": "Ann", "passport": "11010119900307123X"});
    let ann = admin.post("/api/people", ann).await.ok();
    assert_eq!(ann["passport"], "••••");
    for name in ["Bo", "Cy"] {
        let none = json!({"name": name, "passport": null});
        admin.post("/api/people", none).await.ok();
    }
    // However it is typed; and none like it goes in again.
    let again = json!({"name": "Ann again", "passport": "110101 19900307 123x"});
    admin
        .post("/api/people", again)
        .await
        .refused(409, "already_exists");
    let known = async |who: &roka_testing::Client, passport: &str| {
        let asked = json!({"passport": passport});
        let found = who.post("/api/people/known", asked).await.ok();
        found["name"].as_str().map(str::to_owned)
    };
    assert_eq!(
        known(admin, "110101 19900307 123x").await.as_deref(),
        Some("Ann")
    );
    assert_eq!(known(admin, "110101199003071").await, None);
    // Who may not see it whole does not find by it whether it is there.
    assert_eq!(known(&bob, "11010119900307123X").await, None);
    let seen: Vec<String> = app
        .sql(
            "SELECT detail::text FROM roka.audit WHERE action = 'find_sealed' ORDER BY id",
            &[],
        )
        .await;
    assert_eq!(seen.len(), 3);
    assert!(seen.iter().all(|one| !one.contains("1101")), "{seen:?}");

    // Another key: it is found before it is sealed anew, and after, and its number opens.
    let both = format!("new:{},{old}", "ef".repeat(32));
    let changed = app.again(self::app(), &[("APP_KEYS", &both)]).await;
    let admin = changed.admin().await;
    assert_eq!(
        known(admin, "11010119900307123X").await.as_deref(),
        Some("Ann")
    );
    let place = roka::core::sealed_place("through.person", "passport", true);
    let done = changed.program.seal_anew().await.unwrap();
    let (_, done) = done.iter().find(|(at, _)| *at == place).unwrap();
    assert_eq!((done.rows, done.shut.len()), (1, 0));
    let new = format!("new:{}", "ef".repeat(32));
    let later = changed.again(self::app(), &[("APP_KEYS", &new)]).await;
    let admin = later.admin().await;
    assert_eq!(
        known(admin, "11010119900307123X").await.as_deref(),
        Some("Ann")
    );
    let whole = format!("/api/people/{}/passport", ann["id"].as_str().unwrap());
    assert_eq!(admin.get(&whole).await.ok(), "11010119900307123X");
}
