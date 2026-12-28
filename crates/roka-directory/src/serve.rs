use std::sync::Arc;

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path as AxumPath, RawQuery, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get as axum_get,
};
use roka_core::{Error, Refusal, Result};
use roka_web::{Problem, Visit};
use serde_json::{Value, json};

use crate::{
    kept::{self, MOST, Search},
    path,
    schemas::{self, Of, same},
    value::Asked,
    wrong::{Kind, scim_type, wrong},
};

const LARGEST: usize = 8 << 20;

type At = State<Arc<str>>;

pub(crate) fn router(public_url: &str) -> Router {
    let at: Arc<str> = format!("{}/scim/v2", public_url.trim_end_matches('/')).into();
    let mut router = Router::new()
        .route("/scim/v2/ServiceProviderConfig", axum_get(abilities))
        .route("/scim/v2/ResourceTypes", axum_get(types))
        .route("/scim/v2/ResourceTypes/{id}", axum_get(of_types))
        .route("/scim/v2/Schemas", axum_get(all_schemas))
        .route("/scim/v2/Schemas/{id}", axum_get(of_schemas));
    for of in [Of::Person, Of::Team] {
        let place = of.place();
        let every = axum_get(move |visit, at, query| search(of, visit, at, query))
            .post(move |visit, at, query, body| create(of, visit, at, query, body));
        let one = axum_get(move |visit, at, id, query| look(of, visit, at, id, query))
            .put(move |visit, at, id, query, body| replace(of, visit, at, id, query, body))
            .patch(move |visit, at, id, query, body| change(of, visit, at, id, query, body))
            .delete(move |visit, id| delete(of, visit, id));
        router = router
            .route(&format!("/scim/v2/{place}"), every)
            .route(&format!("/scim/v2/{place}/{{id}}"), one);
    }
    router.layer(DefaultBodyLimit::max(LARGEST)).with_state(at)
}

fn answer(status: StatusCode, body: &Value) -> Response {
    let mut response = (status, body.to_string()).into_response();
    let kind = HeaderValue::from_static("application/scim+json");
    response.headers_mut().insert(header::CONTENT_TYPE, kind);
    response
}

fn refused(error: Error) -> Response {
    let (kind, detail) = match error.refusal() {
        Some(no) if no.status == 404 => (None, "there is no such resource".to_owned()),
        Some(no) if no.said.is_empty() => (scim_type(&no.code), no.code.clone()),
        Some(no) => (scim_type(&no.code), no.said.clone()),
        None => (None, "it could not be done; ask again later".to_owned()),
    };
    let mut response = Problem(error).into_response();
    let status = response.status();
    let mut body = json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:Error"],
        "status": status.as_u16().to_string(),
        "detail": detail,
    });
    if let (Some(kind), Some(body)) = (kind, body.as_object_mut()) {
        body.insert("scimType".to_owned(), json!(kind));
    }
    let said = answer(status, &body);
    let (parts, body) = said.into_parts();
    *response.body_mut() = body;
    let headers = response.headers_mut();
    headers.remove(header::CONTENT_LENGTH);
    headers.extend(parts.headers);
    response
}

fn done(result: Result<Response>) -> Response {
    result.unwrap_or_else(refused)
}

fn listed(all: &[Value]) -> Response {
    let body = json!({
        "schemas": ["urn:ietf:params:scim:api:messages:2.0:ListResponse"],
        "totalResults": all.len(),
        "startIndex": 1,
        "itemsPerPage": all.len(),
        "Resources": all,
    });
    answer(StatusCode::OK, &body)
}

fn known(all: Vec<Value>, id: &str) -> Response {
    let its = |one: &Value| {
        one.get("id")
            .and_then(Value::as_str)
            .is_some_and(|it| same(it, id))
    };
    match all.iter().find(|one| its(one)) {
        Some(one) => answer(StatusCode::OK, one),
        None => refused(Refusal::not_found().into()),
    }
}

async fn abilities(State(at): At) -> Response {
    let most = usize::try_from(MOST).unwrap_or_default();
    answer(StatusCode::OK, &schemas::abilities(&at, most))
}
async fn types(State(at): At) -> Response {
    listed(&schemas::types(&at))
}
async fn of_types(State(at): At, AxumPath(id): AxumPath<String>) -> Response {
    known(schemas::types(&at), &id)
}
async fn all_schemas(State(at): At) -> Response {
    listed(&schemas::all(&at))
}
async fn of_schemas(State(at): At, AxumPath(id): AxumPath<String>) -> Response {
    known(schemas::all(&at), &id)
}

#[derive(Default)]
struct Query {
    filter: Option<String>,
    from: Option<String>,
    count: Option<String>,
    only: Option<String>,
    not: Option<String>,
}

impl Query {
    fn of(raw: Option<&str>) -> Self {
        let mut it = Self::default();
        for (name, value) in url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
            let place = match name.to_ascii_lowercase().as_str() {
                "filter" => &mut it.filter,
                "startindex" => &mut it.from,
                "count" => &mut it.count,
                "attributes" => &mut it.only,
                "excludedattributes" => &mut it.not,
                _ => continue,
            };
            *place = Some(value.into_owned());
        }
        it
    }
    fn asked(&self) -> Result<Asked> {
        Ok(Asked::of(self.only.as_deref(), self.not.as_deref())?)
    }
    fn search(&self) -> Result<Search> {
        let number = |text: &Option<String>, name: &str| {
            let text = text
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty());
            text.map(|text| {
                text.parse::<i64>()
                    .map_err(|_| wrong(Kind::Value, format!("{name} is a whole number")))
            })
            .transpose()
        };
        let filter = self.filter.as_deref().map(str::trim);
        Ok(Search {
            filter: filter
                .filter(|text| !text.is_empty())
                .map(path::filter)
                .transpose()?,
            from: number(&self.from, "startIndex")?.unwrap_or(1),
            count: number(&self.count, "count")?,
        })
    }
}

fn sent(body: &Bytes) -> Result<Value> {
    Ok(serde_json::from_slice(body).map_err(|error| wrong(Kind::Syntax, error.to_string()))?)
}

async fn search(of: Of, visit: Visit, State(at): At, RawQuery(query): RawQuery) -> Response {
    let query = Query::of(query.as_deref());
    let work = async {
        let reader = visit.reader().await?;
        let found = kept::search(of, &at, &reader, query.search()?, &query.asked()?).await?;
        Ok(answer(StatusCode::OK, &found))
    };
    done(work.await)
}

async fn look(
    of: Of,
    visit: Visit,
    State(at): At,
    AxumPath(id): AxumPath<String>,
    RawQuery(query): RawQuery,
) -> Response {
    let work = async {
        let asked = Query::of(query.as_deref()).asked()?;
        let reader = visit.reader().await?;
        let found = kept::one(of, &at, &reader, &id, &asked).await?;
        Ok(answer(StatusCode::OK, &found))
    };
    done(work.await)
}

async fn create(
    of: Of,
    visit: Visit,
    State(at): At,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Response {
    let work = async {
        let asked = &Query::of(query.as_deref()).asked()?;
        let (sent, at) = (&sent(&body)?, &*at);
        let made = visit
            .transaction_as(name_of(of, "create"), |tx| async move {
                let id = kept::create(&tx, of, sent.clone()).await?;
                let found = kept::one(of, at, &tx, &id.to_string(), asked).await?;
                Ok((id, found))
            })
            .await?;
        let mut response = answer(StatusCode::CREATED, &made.1);
        let place = format!("{at}/{}/{}", of.place(), made.0);
        if let Ok(place) = HeaderValue::from_str(&place) {
            response.headers_mut().insert(header::LOCATION, place);
        }
        Ok(response)
    };
    done(work.await)
}

async fn replace(
    of: Of,
    visit: Visit,
    State(at): At,
    AxumPath(id): AxumPath<String>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Response {
    let work = async {
        let asked = &Query::of(query.as_deref()).asked()?;
        let (sent, at, id) = (&sent(&body)?, &*at, id.as_str());
        let found = visit
            .transaction_as(name_of(of, "replace"), |tx| async move {
                kept::replace(&tx, of, id, sent.clone()).await?;
                kept::one(of, at, &tx, id, asked).await
            })
            .await?;
        Ok(answer(StatusCode::OK, &found))
    };
    done(work.await)
}

async fn change(
    of: Of,
    visit: Visit,
    State(at): At,
    AxumPath(id): AxumPath<String>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Response {
    let work = async {
        let asked = &Query::of(query.as_deref()).asked()?;
        let (sent, at, id) = (&sent(&body)?, &*at, id.as_str());
        let is_told = of == Of::Person || asked.is_only();
        let found = visit
            .transaction_as(name_of(of, "change"), |tx| async move {
                kept::change(&tx, of, id, sent.clone()).await?;
                match is_told {
                    true => kept::one(of, at, &tx, id, asked).await.map(Some),
                    false => Ok(None),
                }
            })
            .await?;
        Ok(match found {
            Some(found) => answer(StatusCode::OK, &found),
            None => StatusCode::NO_CONTENT.into_response(),
        })
    };
    done(work.await)
}

async fn delete(of: Of, visit: Visit, AxumPath(id): AxumPath<String>) -> Response {
    let id = id.as_str();
    let work = visit.transaction_as(name_of(of, "delete"), |tx| async move {
        kept::delete(&tx, of, id).await
    });
    done(work.await.map(|()| StatusCode::NO_CONTENT.into_response()))
}

fn name_of(of: Of, does: &str) -> String {
    match of {
        Of::Person => format!("directory.person.{does}"),
        Of::Team => format!("directory.team.{does}"),
    }
}

pub(crate) fn described() -> Vec<(&'static str, Value)> {
    let mut all = vec![
        (
            "GET /scim/v2/ServiceProviderConfig",
            "abilities",
            "What of SCIM 2.0 it does.",
            200,
        ),
        (
            "GET /scim/v2/ResourceTypes",
            "types",
            "The kinds of resources.",
            200,
        ),
        (
            "GET /scim/v2/ResourceTypes/{id}",
            "type",
            "One kind of resource.",
            200,
        ),
        (
            "GET /scim/v2/Schemas",
            "schemas",
            "The attributes that are known.",
            200,
        ),
        ("GET /scim/v2/Schemas/{id}", "schema", "One schema.", 200),
    ];
    all.extend([
        (
            "GET /scim/v2/Users",
            "people",
            "Finds people: filter, startIndex, count, attributes, excludedAttributes.",
            200,
        ),
        (
            "POST /scim/v2/Users",
            "person.create",
            "Makes a person.",
            201,
        ),
        ("GET /scim/v2/Users/{id}", "person", "One person.", 200),
        (
            "PUT /scim/v2/Users/{id}",
            "person.replace",
            "Puts another in the place of a person.",
            200,
        ),
        (
            "PATCH /scim/v2/Users/{id}",
            "person.change",
            "Alters some of a person.",
            200,
        ),
        (
            "DELETE /scim/v2/Users/{id}",
            "person.delete",
            "Deletes a person: he has left.",
            204,
        ),
        ("GET /scim/v2/Groups", "teams", "Finds groups.", 200),
        ("POST /scim/v2/Groups", "team.create", "Makes a group.", 201),
        ("GET /scim/v2/Groups/{id}", "team", "One group.", 200),
        (
            "PUT /scim/v2/Groups/{id}",
            "team.replace",
            "Puts another in the place of a group.",
            200,
        ),
        (
            "PATCH /scim/v2/Groups/{id}",
            "team.change",
            "Alters some of a group, mostly who is in it.",
            204,
        ),
        (
            "DELETE /scim/v2/Groups/{id}",
            "team.delete",
            "Deletes a group; who is in it stays.",
            204,
        ),
    ]);
    all.into_iter()
        .map(|(address, name, says, status)| {
            let mut it = json!({
                "operationId": format!("directory.{name}"),
                "description": says,
                "responses": {"default": roka_web::refused()},
            });
            if address.ends_with("{id}") {
                it["parameters"] = json!([{"name": "id", "in": "path", "required": true, "schema": {"type": "string"}}]);
            }
            if ["POST", "PUT", "PATCH"].iter().any(|method| address.starts_with(method)) {
                it["requestBody"] = json!({"required": true, "content": {"application/scim+json": {"schema": {}}}});
            }
            let found = match status {
                204 => json!({"description": "Done."}),
                _ => json!({"description": "As RFC 7644 has it.", "content": {"application/scim+json": {"schema": {}}}}),
            };
            it["responses"][status.to_string()] = found;
            (address, it)
        })
        .collect()
}
