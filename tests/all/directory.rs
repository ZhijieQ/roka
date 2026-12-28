#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use std::sync::{Arc, Mutex};

use reqwest::Method;
use roka::{
    directory::{Changed, Directories, Listed, SCIM},
    prelude::*,
};
use roka_testing::{Answer, Client, TestApp, Value, json};

static HEARD: Mutex<usize> = Mutex::new(0);

const ENTERPRISE: &str = "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User";

async fn start() -> (TestApp, Client) {
    let hears = Module::new("hears").hears(|_: Tx, _: Arc<Changed>| async {
        *HEARD.lock().unwrap() += 1;
        Ok(())
    });
    let app = TestApp::start(App::new("directory", "0.1.0").module(hears), &[]).await;
    let (client, account) = app.program("directory").await;
    app.grant(&account.to_string(), "directory", None).await;
    (app, client)
}

async fn sends(client: &Client, method: Method, path: &str, body: Value) -> Answer {
    let sent = body.to_string().into();
    let path = format!("/scim/v2{path}");
    let (answer, _) = client
        .raw(method, &path, sent, "application/scim+json")
        .await;
    answer
}

async fn looks(client: &Client, path: &str) -> Answer {
    client.get(&format!("/scim/v2{path}")).await
}

fn wrong(answer: &Answer, status: u16, kind: Option<&str>) {
    assert_eq!(answer.status, status, "{:?}", answer.body);
    assert_eq!(
        answer.body["schemas"][0],
        "urn:ietf:params:scim:api:messages:2.0:Error"
    );
    assert_eq!(answer.body["status"], status.to_string());
    assert_eq!(answer.body.get("scimType").and_then(Value::as_str), kind);
}

async fn list(app: &TestApp) -> Vec<Listed> {
    let all: Arc<Directories> = app.context().shared().unwrap();
    let list = all.get(SCIM).unwrap().list(app.context()).await.unwrap();
    assert!(list.is_whole);
    list.people
}

#[tokio::test]
async fn a_directory_sends_its_people_and_groups() {
    let (app, client) = start().await;
    app.admin().await.get("/scim/v2/Users").await.ok();
    app.anyone()
        .get("/scim/v2/Users")
        .await
        .refused(401, "not_signed_in");
    let person = app.person("somebody").await;
    assert_eq!(person.get("/scim/v2/Users").await.status, 403);

    let abilities = looks(&client, "/ServiceProviderConfig").await.ok();
    assert_eq!(abilities["patch"]["supported"], true);
    assert_eq!(looks(&client, "/Schemas").await.ok()["totalResults"], 3);
    assert_eq!(
        looks(&client, "/ResourceTypes/User").await.ok()["endpoint"],
        "/Users"
    );
    let schema = looks(&client, &format!("/Schemas/{ENTERPRISE}")).await.ok();
    assert_eq!(schema["name"], "EnterpriseUser");

    let none = looks(
        &client,
        "/Users?filter=userName%20eq%20%22ada%40firm.example%22",
    )
    .await
    .ok();
    assert_eq!(none["totalResults"], 0);
    assert_eq!(none["Resources"], json!([]));

    let ada = json!({
        "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User", ENTERPRISE],
        "externalId": "0a21f0f2", "userName": "Ada@firm.example", "active": true, "displayName": "Ada L",
        "emails": [{"primary": true, "type": "work", "value": "Ada@firm.example"}],
        "meta": {"resourceType": "User"}, "name": {"formatted": "Ada L", "familyName": "L", "givenName": "Ada"}, "roles": [],
        ENTERPRISE: {"employeeNumber": "E1", "department": "Works"}
    });
    let made = sends(&client, Method::POST, "/Users", ada.clone()).await;
    assert_eq!(made.status, 201, "{:?}", made.body);
    let id = made.body["id"].as_str().unwrap().to_owned();
    assert!(
        made.body["meta"]["location"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/scim/v2/Users/{id}"))
    );
    assert_eq!(made.body["userName"], "Ada@firm.example");
    wrong(
        &sends(&client, Method::POST, "/Users", ada.clone()).await,
        409,
        Some("uniqueness"),
    );
    for filter in [
        "userName%20eq%20%22ada%40firm.example%22",
        "externalId%20eq%20%220a21f0f2%22",
        "emails%5Btype%20eq%20%22work%22%5D.value%20eq%20%22ada%40firm.example%22",
    ] {
        let found = looks(&client, &format!("/Users?filter={filter}"))
            .await
            .ok();
        assert_eq!(found["Resources"][0]["id"], *id, "{filter}");
    }

    let grace = json!({"schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"], "userName": "grace@firm.example",
        "name": {"givenName": "Grace", "familyName": "H"}, "emails": [{"primary": true, "value": "grace@firm.example", "type": "work"}],
        "displayName": "Grace H", "locale": "en-US", "externalId": "00ujl29u0le5T6Aj10h7", "groups": [], "password": "hunter2", "active": true});
    let grace = sends(&client, Method::POST, "/Users", grace).await;
    assert_eq!(grace.body.get("password"), None);
    let other = grace.body["id"].as_str().unwrap().to_owned();
    let kept: Vec<i64> = app
        .sql(
            "SELECT count(*) FROM roka_directory.person WHERE said::text LIKE '%1mz050nq%'",
            &[],
        )
        .await;
    assert_eq!(kept, [0]);

    let page = looks(&client, "/Users?startIndex=2&count=1&attributes=userName")
        .await
        .ok();
    assert_eq!(
        (
            &page["totalResults"],
            &page["startIndex"],
            &page["itemsPerPage"]
        ),
        (&json!(2), &json!(2), &json!(1))
    );
    assert_eq!(page["Resources"][0]["userName"], "grace@firm.example");
    assert_eq!(page["Resources"][0].get("meta"), None);

    let team = json!({"schemas": ["urn:ietf:params:scim:schemas:core:2.0:Group", "http://schemas.microsoft.com/2006/11/ResourceManagement/ADSCIM/2.0/Group"],
        "externalId": "8aa1a0c0", "displayName": "Sales", "meta": {"resourceType": "Group"}});
    let team = sends(&client, Method::POST, "/Groups", team).await;
    assert_eq!((team.status, &team.body["members"]), (201, &json!([])));
    let place = format!("/Groups/{}", team.body["id"].as_str().unwrap());
    wrong(
        &sends(
            &client,
            Method::POST,
            "/Groups",
            json!({"displayName": "sales"}),
        )
        .await,
        409,
        Some("uniqueness"),
    );
    let change = |op: &str, path: Option<String>, value: Value| {
        let mut one = json!({"op": op, "value": value});
        if let Some(path) = path {
            one["path"] = json!(path);
        }
        json!({"schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"], "Operations": [one]})
    };
    let both =
        json!([{"$ref": null, "value": id}, {"value": other, "display": "grace@firm.example"}]);
    let added = sends(
        &client,
        Method::PATCH,
        &place,
        change("Add", Some("members".to_owned()), both),
    )
    .await;
    assert_eq!(added.status, 204);
    let gone = change(
        "Remove",
        Some("members".to_owned()),
        json!([{"$ref": null, "value": id}]),
    );
    assert_eq!(
        sends(&client, Method::PATCH, &place, gone).await.status,
        204
    );
    let its = looks(&client, &place).await.ok();
    assert_eq!(its["members"].as_array().unwrap().len(), 1);
    assert_eq!(its["members"][0]["display"], "Grace H");
    let hers = looks(&client, &format!("/Users/{other}")).await.ok();
    assert_eq!(hers["groups"][0]["display"], "Sales");
    let without = looks(
        &client,
        "/Groups?excludedAttributes=members&filter=displayName%20eq%20%22Sales%22",
    )
    .await
    .ok();
    assert_eq!(without["Resources"][0].get("members"), None);
    let renamed = change(
        "replace",
        None,
        json!({"id": "x", "displayName": "Selling"}),
    );
    assert_eq!(
        sends(&client, Method::PATCH, &place, renamed).await.status,
        204
    );
    let unknown = change(
        "add",
        Some("members".to_owned()),
        json!([{"value": "2819c223-7f76-453a-919d-413861904646"}]),
    );
    wrong(
        &sends(&client, Method::PATCH, &place, unknown).await,
        400,
        Some("invalidValue"),
    );

    let boss = change("Add", Some(format!("{ENTERPRISE}:manager")), json!(id));
    let boss = sends(&client, Method::PATCH, &format!("/Users/{other}"), boss)
        .await
        .ok();
    assert_eq!(boss[ENTERPRISE]["manager"]["value"], *id);
    let people = list(&app).await;
    assert_eq!(
        people[0],
        Listed {
            key: id.clone(),
            name: "Ada L".to_owned(),
            is_here: true,
            number: Some("E1".to_owned()),
            mail: Some("ada@firm.example".to_owned()),
            username: Some("Ada@firm.example".to_owned()),
            mobile: None,
            units: vec!["Works".to_owned()],
            boss: None,
        }
    );
    assert_eq!(
        (people[1].units.clone(), people[1].boss.clone()),
        (vec!["Selling".to_owned()], Some(id.clone()))
    );

    let heard = *HEARD.lock().unwrap();
    let off = change("replace", None, json!({"active": false}));
    let his = format!("/Users/{id}");
    assert_eq!(
        sends(&client, Method::PATCH, &his, off.clone()).await.ok()["active"],
        false
    );
    assert_eq!(*HEARD.lock().unwrap(), heard + 1);
    sends(&client, Method::PATCH, &his, off).await.ok();
    assert_eq!(*HEARD.lock().unwrap(), heard + 1);
    assert_eq!(looks(&client, &his).await.ok()["active"], false);
    assert!(!list(&app).await[0].is_here);

    let half = json!({"Operations": [
        {"op": "replace", "path": "displayName", "value": "Half"},
        {"op": "replace", "path": "emails[type eq \"other\"].value", "value": "x@firm.example"}
    ]});
    wrong(
        &sends(&client, Method::PATCH, &his, half).await,
        400,
        Some("noTarget"),
    );
    assert_eq!(looks(&client, &his).await.ok()["displayName"], "Ada L");
    let anew = sends(
        &client,
        Method::PUT,
        &his,
        json!({"userName": "ada@firm.example", "active": true}),
    )
    .await
    .ok();
    assert_eq!(anew.get("displayName"), None);

    assert_eq!(client.delete(&format!("/scim/v2{his}")).await.status, 204);
    wrong(&looks(&client, &his).await, 404, None);
    wrong(&client.delete(&format!("/scim/v2{his}")).await, 404, None);
    wrong(&looks(&client, "/Users/nobody").await, 404, None);
    wrong(
        &looks(&client, "/Users?filter=userName%20is%20%22x%22").await,
        400,
        Some("invalidFilter"),
    );
    let (broken, _) = client
        .raw(
            Method::POST,
            "/scim/v2/Users",
            "{".into(),
            "application/scim+json",
        )
        .await;
    wrong(&broken, 400, Some("invalidSyntax"));
    let gone = list(&app).await;
    assert_eq!(
        (gone[0].is_here, gone[0].mail.as_deref()),
        (false, Some("ada@firm.example"))
    );
    assert_eq!(
        sends(&client, Method::POST, "/Users", ada).await.status,
        201
    );
    assert_eq!(client.delete(&format!("/scim/v2{place}")).await.status, 204);
    assert_eq!(list(&app).await.len(), 3);
}
