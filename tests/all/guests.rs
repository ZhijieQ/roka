//! Guests: accounts that are let in only where a route says so, whatever else there is and whatever comes to be.

use super::shop::code_of;
use roka::{App, prelude::*};
use roka_testing::{Body, Client, Method, PASSWORD, TestApp, json};

/// Who asks, as the handler finds him.
async fn who(db: Reader) -> Result<Json<Option<Id<Account>>>> {
    Ok(Json(db.caller().account))
}

fn app() -> App {
    App::new("guests", "0.1.0").module(Module::new("doors").routes([
        get("/api/signed", SIGNED_IN, who),
        get("/api/public", PUBLIC, who),
        get("/api/opened", SIGNED_IN, who).for_guests(),
        get("/api/both", PUBLIC, who).for_guests(),
    ]))
}

async fn guest(app: &TestApp, username: &str) -> (Client, String) {
    let new = json!({"kind": "guest", "username": username, "password": PASSWORD});
    let made = app.admin().await.post("/api/accounts", new).await.ok();
    let id = made["account"]["id"].as_str().unwrap().to_owned();
    assert_eq!(made["link"], json!(null), "nobody is sent a link: {made}");
    (app.anyone().signed_in(username, PASSWORD).await, id)
}

/// A route that says nothing refuses him where one signs in, and takes him for nobody where anybody may ask: whoever writes a route
/// need not think of guests.
#[tokio::test]
async fn a_guest_is_let_in_only_where_it_says_so() {
    let app = TestApp::start(app(), &[]).await;
    let (him, id) = guest(&app, "lin").await;
    let no = him.get("/api/signed").await;
    no.refused(403, "not_allowed");
    assert_eq!(no.body["reason"], "guests_not_here");
    assert_eq!(him.get("/api/public").await.ok(), json!(null));
    assert_eq!(him.get("/api/opened").await.ok(), json!(id));
    assert_eq!(him.get("/api/both").await.ok(), json!(id));
    assert_eq!(him.get("/api/me").await.ok()["kind"], "guest");
}

/// He is given nothing, by whatever way there is to give: he would hold it nowhere, and count as one who does.
#[tokio::test]
async fn a_guest_is_given_nothing() {
    let app = TestApp::start(app(), &[]).await;
    let (_, id) = guest(&app, "lin").await;
    let admin = app.admin().await;
    let role = json!({"account_id": id, "role": "administrator", "scope": "everything"});
    let no = admin.post("/api/grants", role).await;
    no.refused(422, "account_unknown");
    let key = json!({"name": "script", "until": app.now() + jiff::SignedDuration::from_hours(1)});
    let no = admin.post(&format!("/api/accounts/{id}/keys"), key).await;
    no.refused(422, "not_a_program");
    let look = json!({"why": "to see"});
    let no = admin.post(&format!("/api/accounts/{id}/look"), look).await;
    no.refused(422, "not_a_person");
    let link = admin
        .post(&format!("/api/accounts/{id}/link"), json!({}))
        .await;
    link.refused(422, "account_shut");
}

/// Whoever adds him says his password, as good as anybody's has to be; nobody else is given one.
#[tokio::test]
async fn a_guest_has_a_username_and_the_password_he_is_given() {
    let app = TestApp::start(app(), &[]).await;
    let admin = app.admin().await;
    for (new, code) in [
        (
            json!({"kind": "guest", "username": "lin"}),
            "password_of_guest",
        ),
        (
            json!({"kind": "guest", "password": PASSWORD}),
            "login_missing",
        ),
        (
            json!({"kind": "guest", "username": "lin", "email": "lin@example.com", "password": PASSWORD}),
            "guest_by_username",
        ),
        (
            json!({"kind": "guest", "username": "lin", "password": "admin"}),
            "password_too_short",
        ),
        (
            json!({"kind": "person", "username": "lin", "password": PASSWORD}),
            "password_of_guest",
        ),
    ] {
        admin.post("/api/accounts", new).await.refused(422, code);
    }
}

/// He sets up a second factor, and gives its secret.
async fn second_factor(app: &TestApp, who: &Client) -> String {
    let begun = who.post("/api/me/factor", json!({})).await.ok();
    let secret = begun["secret"].as_str().unwrap().to_owned();
    let code = json!({"code": code_of(app, &secret)});
    who.post("/api/me/factor/verify", code).await.ok();
    secret
}

/// Where everybody has to set up a second factor, a guest goes on without: it stands before what is real.
#[tokio::test]
async fn a_guest_needs_no_second_factor_where_all_others_do() {
    let app = TestApp::start(app(), &[("APP_SECOND_FACTOR", "required")]).await;
    let admin = app.admin().await;
    second_factor(&app, admin).await;
    let new = json!({"kind": "guest", "username": "lin", "password": PASSWORD});
    let made = admin.post("/api/accounts", new).await.ok();
    let lin = app.anyone().signed_in("lin", PASSWORD).await;
    assert_eq!(lin.get("/api/opened").await.ok(), made["account"]["id"]);
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Parcel {
    id: Id<Parcel>,
    name: String,
}

impl Resource for Parcel {
    const NAME: &'static str = "parcel";
    const TABLE: &'static str = "through.consignment";
    fn visible() -> Rule<Self> {
        anyone()
    }
}

#[derive(Clone, Debug, Serialize, Schema, Record)]
struct Remark {
    id: Id<Remark>,
    name: String,
}

impl Resource for Remark {
    const NAME: &'static str = "remark";
    const TABLE: &'static str = "through.consignment";
    const FOR_GUESTS: bool = true;
    fn visible() -> Rule<Self> {
        Remark::name.is("said")
    }
}

async fn give(
    tx: Tx,
    Path(to): Path<String>,
    Json(file): Json<Id<roka::files::File>>,
) -> Result<()> {
    let id = tx.new_id::<Parcel>();
    let (parcel, remark) = (
        Parcel {
            id,
            name: to.clone(),
        },
        Remark {
            id: Id::new(id.uuid()),
            name: to.clone(),
        },
    );
    if to == "parcel" {
        tx.insert(&parcel).await?;
        return tx.attach(&parcel, &[file]).await;
    }
    tx.insert(&remark).await?;
    tx.attach(&remark, &[file]).await
}

/// He opens what he sent himself, and what belongs to a kind that is for guests where he sees that one; what lies beside any other record he
/// is not told of, though anybody who works there opens it.
#[tokio::test]
async fn a_guest_opens_the_files_that_are_for_guests() {
    let files = App::new("files", "0.1.0").migrations(migrations!("through"));
    let files = files.module(
        Module::new("parcels")
            .resource::<Parcel>()
            .resource::<Remark>()
            .routes([post("/api/give/{to}", SIGNED_IN, give).for_guests()]),
    );
    let app = TestApp::start(files, &[]).await;
    let (lin, _) = guest(&app, "lin").await;
    let ann = app.person("ann").await;
    let sent = async |who: &Client| {
        let sent = who.upload("a.pdf", b"%PDF-1.4 hello".to_vec()).await;
        sent.ok()["id"].as_str().unwrap().to_owned()
    };
    let at = |id: &str| format!("/api/files/{id}");
    let opens = async |who: &Client, id: &str| {
        who.raw(Method::GET, &at(id), Body::empty(), "")
            .await
            .0
            .status
    };

    let his = sent(&lin).await;
    assert_eq!(opens(&lin, &his).await, 200);
    let hers = sent(&ann).await;
    assert_eq!(opens(&lin, &hers).await, 404);
    for (to, status) in [("parcel", 404), ("said", 200), ("unsaid", 404)] {
        let id = sent(&ann).await;
        ann.post(&format!("/api/give/{to}"), json!(id)).await.ok();
        assert_eq!(opens(&lin, &id).await, status, "{to}");
    }
}
