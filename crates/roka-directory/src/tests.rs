#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test stops where something is not as it should be"
)]

use serde_json::{Value, json};

use crate::{
    path::{filter, path},
    schemas::Of,
    value::{Asked, Said, apply, operations, whole},
    wrong::Kind,
};

fn said(value: Value) -> Said {
    match value {
        Value::Object(said) => said,
        other => panic!("{other} is no object"),
    }
}

fn bjensen() -> Said {
    said(json!({
        "id": "2819c223-7f76-453a-919d-413861904646",
        "externalId": "bjensen",
        "userName": "bjensen@example.com",
        "name": {"formatted": "Ms. Barbara J Jensen III", "familyName": "Jensen", "givenName": "Barbara"},
        "title": "Tour Guide",
        "userType": "Employee",
        "active": true,
        "emails": [
            {"value": "bjensen@example.com", "type": "work", "primary": true},
            {"value": "babs@jensen.org", "type": "home"}
        ],
        "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User": {
            "employeeNumber": "701984", "department": "Tour Operations", "manager": {"value": "26118915"}
        },
        "meta": {"resourceType": "User", "lastModified": "2011-05-13T04:42:34Z"}
    }))
}

#[test]
fn filters_of_the_standard_find_what_they_say() {
    let him = bjensen();
    let finds = |text: &str| {
        filter(text)
            .unwrap_or_else(|wrong| panic!("{wrong:?}"))
            .holds(&him)
    };
    for text in [
        "userName eq \"bjensen@example.com\"",
        "USERNAME Eq \"BJensen@example.com\"",
        "name.familyName co \"ense\"",
        "userName sw \"b\"",
        "urn:ietf:params:scim:schemas:core:2.0:User:userName sw \"B\"",
        "title pr",
        "meta.lastModified gt \"2011-05-13T04:42:33Z\"",
        "meta.lastModified ge \"2011-05-13T04:42:34.000Z\"",
        "meta.lastModified le \"2011-05-13T06:42:34+02:00\"",
        "title pr and userType eq \"Employee\"",
        "title pr or userType eq \"Intern\"",
        "userType eq \"Employee\" and (emails co \"example.com\" or emails.value co \"example.org\")",
        "userType ne \"Intern\" and not (emails co \"example.net\" or emails.value co \"example.org\")",
        "userType eq \"Employee\" and (emails.type eq \"work\")",
        "userType eq \"Employee\" and emails[type eq \"work\" and value co \"@example.com\"]",
        "emails[type eq \"work\" and value co \"@example.com\"] or ims[type eq \"xmpp\" and value co \"@foo.com\"]",
        "emails[type eq \"work\"].value eq \"bjensen@example.com\"",
        "active eq true",
        "active eq \"True\"",
        "nickName eq null",
        "externalId eq \"bjensen\"",
        "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User:employeeNumber eq \"701984\"",
        "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User:manager.value eq \"26118915\"",
    ] {
        assert!(finds(text), "{text}");
    }
    for text in [
        "title pr and userType eq \"Intern\"",
        "emails[type eq \"home\" and value co \"@example.com\"]",
        "emails[type eq \"home\"].value eq \"bjensen@example.com\"",
        "externalId eq \"BJENSEN\"",
        "nickName pr",
        "active eq false",
    ] {
        assert!(!finds(text), "{text}");
    }
}

#[test]
fn what_is_no_filter_is_refused() {
    let deep = format!("{}title pr{}", "(".repeat(5000), ")".repeat(5000));
    for text in [
        "userName",
        "userName eq",
        "userName is \"a\"",
        "userName eq \"a",
        "userName eq \"a\" and",
        "(userName pr",
        "not userName pr",
        "emails[type eq \"work\"",
        "userName eq bjensen",
        "active gt true",
        "a b c d",
        &deep,
    ] {
        assert_eq!(filter(text).unwrap_err().kind, Kind::Filter, "{text}");
    }
    assert!(path("emails[type eq \"work\"].value").is_ok());
    assert_eq!(path("emails[").unwrap_err().kind, Kind::Path);
    assert_eq!(path("a b").unwrap_err().kind, Kind::Path);
}

fn changed(was: Said, all: Value) -> Result<Said, Kind> {
    let mut it = was;
    let sent =
        json!({"schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"], "Operations": all});
    for one in operations(Of::Person, sent).map_err(|wrong| wrong.kind)? {
        apply(Of::Person, &mut it, one).map_err(|wrong| wrong.kind)?;
    }
    whole(Of::Person, Value::Object(it)).map_err(|wrong| wrong.kind)
}

fn babs() -> Said {
    whole(
        Of::Person,
        json!({
            "userName": "babs",
            "name": {"familyName": "Jensen", "givenName": "Barbara"},
            "nickName": "Babs",
            "emails": [{"value": "old@example.com", "type": "work", "primary": true}],
            "addresses": [
                {"type": "work", "streetAddress": "1 Old Street", "locality": "Oldtown"},
                {"type": "home", "streetAddress": "2 Home Street"}
            ]
        }),
    )
    .unwrap()
}

#[test]
fn changes_of_the_standard_alter_what_they_say() {
    let it = changed(
        babs(),
        json!([{"op": "add", "value": {"emails": [{"value": "babs@jensen.org", "type": "home"}], "nickname": "Barb"}}]),
    )
    .unwrap();
    assert_eq!(it["nickName"], "Barb");
    assert_eq!(it["emails"].as_array().unwrap().len(), 2);

    let it = changed(
        babs(),
        json!([{"op": "replace", "path": "addresses[type eq \"work\"]", "value": {
            "type": "work", "streetAddress": "911 Universal City Plaza", "locality": "Hollywood", "primary": true
        }}]),
    )
    .unwrap();
    assert_eq!(it["addresses"][0]["locality"], "Hollywood");
    assert_eq!(it["addresses"][1]["streetAddress"], "2 Home Street");

    let it = changed(
        babs(),
        json!([{"op": "replace", "path": "addresses[type eq \"work\"].streetAddress", "value": "1010 Broadway Ave"}]),
    )
    .unwrap();
    assert_eq!(it["addresses"][0]["streetAddress"], "1010 Broadway Ave");
    assert_eq!(it["addresses"][0]["locality"], "Oldtown");

    let it = changed(
        babs(),
        json!([
            {"op": "remove", "path": "addresses[type eq \"home\"]"},
            {"op": "remove", "path": "nickName"},
            {"op": "add", "path": "emails", "value": [{"value": "new@example.com", "type": "home", "primary": true}]}
        ]),
    )
    .unwrap();
    assert_eq!(it["addresses"].as_array().unwrap().len(), 1);
    assert!(!it.contains_key("nickName"));
    assert_eq!(it["emails"][0].get("primary"), None);
    assert_eq!(it["emails"][1]["primary"], true);
}

#[test]
fn changes_as_large_directories_send_them() {
    let number = "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User";
    let it = changed(
        babs(),
        json!([
            {"op": "Replace", "path": "emails[type eq \"work\"].value", "value": "new@example.com"},
            {"op": "Add", "path": "phoneNumbers[type eq \"mobile\"].value", "value": "+1 555 0100"},
            {"op": "Replace", "path": "name.familyName", "value": "Smith"},
            {"op": "Replace", "path": "active", "value": "False"},
            {"op": "Add", "path": format!("{number}:employeeNumber"), "value": "E7"},
            {"op": "Add", "path": format!("{number}:manager"), "value": "boss-id"}
        ]),
    )
    .unwrap();
    assert_eq!(it["emails"][0]["value"], "new@example.com");
    assert_eq!(
        it["phoneNumbers"],
        json!([{"type": "mobile", "value": "+1 555 0100"}])
    );
    assert_eq!(
        it["name"],
        json!({"familyName": "Smith", "givenName": "Barbara"})
    );
    assert_eq!(it["active"], false);
    assert_eq!(
        it[number],
        json!({"employeeNumber": "E7", "manager": {"value": "boss-id"}})
    );

    let it = changed(
        babs(),
        json!([{"op": "replace", "value": {
            "displayName": "Bjfe", "name.givenName": "Kkom", "name.familyName": "Unua", format!("{number}:employeeNumber"): "Aklq"
        }}]),
    )
    .unwrap();
    assert_eq!(it["displayName"], "Bjfe");
    assert_eq!(
        it["name"],
        json!({"givenName": "Kkom", "familyName": "Unua"})
    );
    assert_eq!(it[number]["employeeNumber"], "Aklq");

    let it = changed(
        babs(),
        json!([{"op": "replace", "value": {"active": false, "id": "x"}}]),
    )
    .unwrap();
    assert_eq!(it["active"], false);
    assert!(!it.contains_key("id"));
}

#[test]
fn changes_that_cannot_be_are_refused() {
    for (all, kind) in [
        (
            json!([{"op": "replace", "path": "emails[type eq \"other\"].value", "value": "a@b.c"}]),
            Kind::NoTarget,
        ),
        (json!([{"op": "remove"}]), Kind::NoTarget),
        (json!([{"op": "move", "path": "title"}]), Kind::Syntax),
        (
            json!([{"op": "add", "path": "emails[", "value": 1}]),
            Kind::Path,
        ),
        (json!([{"op": "add", "value": "x"}]), Kind::Value),
        (json!([{"op": "remove", "path": "userName"}]), Kind::Value),
        (
            json!([{"op": "replace", "path": "active", "value": "maybe"}]),
            Kind::Value,
        ),
        (json!("x"), Kind::Syntax),
        (
            Value::Array(vec![json!({"op": "remove", "path": "title"}); 1001]),
            Kind::TooMany,
        ),
    ] {
        assert_eq!(changed(babs(), all.clone()).unwrap_err(), kind, "{all}");
    }
}

#[test]
fn what_is_kept_is_clean() {
    let it = whole(
        Of::Person,
        json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"], "id": "their-own", "password": "hunter2",
            "USERNAME": "a", "groups": [], "title": null, "emails": {"value": "a@b.c", "primary": "True"},
            "URN:ietf:params:scim:schemas:extension:enterprise:2.0:user": {"EmployeeNumber": 7, "manager": [{"value": "m"}]},
            "urn:example:own:1.0:User": {"shoe": "42"}
        }),
    )
    .unwrap();
    assert_eq!(
        Value::Object(it),
        json!({
            "userName": "a", "emails": [{"value": "a@b.c", "primary": true}],
            "urn:ietf:params:scim:schemas:extension:enterprise:2.0:User": {"employeeNumber": "7", "manager": {"value": "m"}},
            "urn:example:own:1.0:User": {"shoe": "42"}
        })
    );
    assert!(whole(Of::Person, json!({"displayName": "nobody"})).is_err());
    assert!(whole(Of::Person, json!({"userName": "a\u{0}b"})).is_err());
}

#[test]
fn only_what_is_asked_for_is_told() {
    let him = bjensen();
    let told = |only: Option<&str>, not: Option<&str>| {
        Value::Object(Asked::of(only, not).unwrap().of_it(him.clone()))
    };
    assert_eq!(
        told(Some("userName,name.familyName,emails.value"), None),
        json!({
            "id": him["id"], "userName": "bjensen@example.com", "name": {"familyName": "Jensen"},
            "emails": [{"value": "bjensen@example.com"}, {"value": "babs@jensen.org"}]
        })
    );
    let less = told(None, Some("emails,name.formatted,id"));
    assert_eq!(less["id"], him["id"]);
    assert_eq!(less.get("emails"), None);
    assert_eq!(
        less["name"],
        json!({"familyName": "Jensen", "givenName": "Barbara"})
    );
}
