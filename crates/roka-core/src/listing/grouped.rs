//! A list in groups of what has a field the same: the group with the newest of all first, of each the first few and how many there are.

use std::collections::HashMap;

use serde::Serialize;
use serde_json::{Value as Json, json};
use uuid::Uuid;

use super::{
    InList, ListQuery, Listing, Look, OldInList, Params, Reader, Refusal, Resource, Result, Schema,
    Side, Wanted, sees,
};
use crate::label::shown;

/// How many groups there are where nothing is said, and how many of each.
pub(super) const USUAL: i64 = 20;
pub(super) const EACH: i64 = 5;
/// There are many groups on a page: each is counted no further.
const MOST_OF_ONE: i64 = 1000;

/// What was asked for by `group=`: the group with the newest of all first.
#[derive(Debug, Serialize)]
pub struct Groups<T> {
    pub groups: Vec<Group<T>>,
    /// Where it goes on with other groups; none at the end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old: Option<OldInList>,
}

/// Those of a list that have the field the same.
#[derive(Debug, Serialize)]
pub struct Group<T> {
    /// As it stands in each of them; null of those that have none, and of those of which he does not see it.
    pub value: Json,
    /// No further than 1000.
    pub total: i64,
    pub total_is_capped: bool,
    pub data: Vec<T>,
}

impl<T: Schema> Schema for Groups<T> {
    fn schema() -> Json {
        json!({"type": "object", "required": ["groups"], "additionalProperties": false, "properties": {
            "groups": {"type": "array", "items": {"type": "object", "required": ["value", "total", "total_is_capped", "data"], "additionalProperties": false, "properties": {
                "value": {"description": "What they have the same, as it stands in each of them; null of those that have none. The list narrowed by it reads the group on."},
                "total": {"type": "integer", "description": "Counted no further than 1000."},
                "total_is_capped": bool::schema(),
                "data": Vec::<T>::schema()
            }}},
            "next_cursor": {"type": "string", "description": "Where it goes on with other groups; left out at the end."},
            "old": OldInList::schema()
        }})
    }
}

impl Reader {
    /// The list in groups, where that was asked (`group=`); none where it was not.
    #[doc(hidden)]
    pub async fn list_grouped<T: Resource>(
        &self,
        how: &Listing<T>,
        query: &ListQuery,
    ) -> Result<Option<Groups<InList<T>>>> {
        let mut asked = Wanted::read(how, query)?;
        let Some((by, each)) = asked.group else {
            return Ok(None);
        };
        self.begun(how)?;
        // What is old is in no group.
        let side = self.side(how, &asked).await?;
        let kind = match side.goes {
            true => Some(T::NAME.to_owned()),
            false => side.asks.or(side.of),
        };
        let side = Side {
            goes: side.goes,
            asks: kind.filter(|_| asked.can.is_empty()),
            ..Side::default()
        };
        let list = self.name_of::<T>(query);
        let last = match asked.cursor.take() {
            None => None,
            Some(cursor) => {
                let last = self.last_of(&cursor, &list);
                Some(last.ok_or_else(|| Refusal::new(400, "cursor_invalid"))?.id)
            }
        };
        let make = |_: Look| -> Result<(String, Params)> {
            let mut params = Params::default();
            let wanted = self.wanted(how, &asked, &mut params)?;
            let his = sees::<T>(self, by.name, &mut params);
            let seen = by.seen(self, (T::TABLE, his), &mut params)?;
            let begins = last.map(|last| params.add(last));
            let (size, each) = (params.add(asked.size), params.add(each));
            let columns = crate::field::select::<T>(self, &mut params, false, false);
            let sql = Walk {
                from: &side.from::<T>(),
                wanted: &wanted,
                column: by.name,
                seen: seen.as_deref(),
                begins: begins.as_deref(),
            }
            .sql(&columns, &asked.order.sql(), &size, &each);
            Ok((sql, params))
        };
        let (there, rows) = self.beside(&side, make).await?;
        let more = match rows.first() {
            Some(row) => row.try_get::<_, i64>("its found")? > asked.size,
            None => false,
        };
        let mut groups: Vec<(Uuid, Group<T>)> = Vec::new();
        for row in &rows {
            let (newest, there) = (row.try_get("its newest")?, T::read(row)?);
            if groups.last().is_none_or(|(id, _)| *id != newest) {
                let total: i64 = row.try_get("its total")?;
                let value = match row.try_get("its none")? {
                    true => Json::Null,
                    false => serde_json::to_value(&there)?[by.name].take(),
                };
                let group = Group {
                    value,
                    total: total.min(MOST_OF_ONE),
                    total_is_capped: total > MOST_OF_ONE,
                    data: Vec::new(),
                };
                groups.push((newest, group));
            }
            if let Some((_, group)) = groups.last_mut() {
                group.data.push(there);
            }
        }
        let next_cursor = match groups.last().filter(|_| more) {
            None => None,
            Some((newest, _)) => Some(self.goes_on_at(&list, *newest, false)?),
        };
        let mut groups: Vec<_> = groups.into_iter().map(|(_, group)| group).collect();
        self.name_groups(by.names, &mut groups).await?;
        Ok(Some(Groups {
            groups: self.with_can(how, asked.tells_can, groups).await?,
            next_cursor,
            old: side.old(there)?.if_any(),
        }))
    }

    /// What a group has the same is told as each of them tells it: by what it is called.
    async fn name_groups<T>(
        &self,
        names: Option<&'static str>,
        groups: &mut [Group<T>],
    ) -> Result<()> {
        let Some(of) = names else {
            return Ok(());
        };
        let id = |group: &Group<T>| group.value.as_str().and_then(|id| id.parse::<Uuid>().ok());
        let ids: Vec<_> = groups.iter().filter_map(id).map(|id| (of, id)).collect();
        let labels = self.labels(ids).await?;
        for group in groups {
            if let Some(id) = id(group) {
                group.value = shown(&labels, of, id);
            }
        }
        Ok(())
    }

    async fn with_can<T: Resource>(
        &self,
        how: &Listing<T>,
        told: bool,
        groups: Vec<Group<T>>,
    ) -> Result<Vec<Group<InList<T>>>> {
        let mut each = match told {
            false => HashMap::new(),
            true => {
                let all = groups.iter().flat_map(|group| &group.data);
                let ids = all.filter_map(crate::Record::id).collect();
                self.can_each::<T>(ids, &how.can).await?
            }
        };
        let mut one = |record: T| InList {
            can: record.id().and_then(|id| each.remove(&id)),
            record,
        };
        let groups = groups.into_iter().map(|group| Group {
            value: group.value,
            total: group.total,
            total_is_capped: group.total_is_capped,
            data: group.data.into_iter().map(&mut one).collect(),
        });
        Ok(groups.collect())
    }
}

/// How the groups are found: from the newest on, each next one is the newest that is in none of the groups met so far. So a great many
/// of one group are passed over at once, whatever number of groups there is (1 M rows in 50 000 groups, the newest 300 000 in three of
/// them: 0.2 s; asking of each row whether it is the newest of its group: 3.7 s).
struct Walk<'a> {
    from: &'a str,
    wanted: &'a str,
    column: &'a str,
    seen: Option<&'a str>,
    /// Behind this one: the groups with something from there on were had.
    begins: Option<&'a str>,
}

impl Walk<'_> {
    fn sql(&self, columns: &str, by: &str, size: &str, each: &str) -> String {
        let Self {
            from,
            wanted,
            column,
            seen,
            begins,
        } = self;
        let key = match seen {
            Some(seen) => format!("CASE WHEN {seen} THEN {column} END"),
            None => (*column).to_owned(),
        };
        let same = match seen {
            Some(seen) => format!("{column} = \"its key\" AND {seen}"),
            None => format!("{column} = \"its key\""),
        };
        let none = match seen {
            Some(seen) => {
                format!("\"its key\" IS NULL AND ({column} IS NULL OR ({seen}) IS NOT TRUE)")
            }
            None => format!("\"its key\" IS NULL AND {column} IS NULL"),
        };
        let start = begins
            .map(|id| format!(" AND id < {id}"))
            .unwrap_or_default();
        let had = |these: &str| match begins {
            Some(id) => {
                format!("EXISTS (SELECT FROM {from} WHERE {wanted} AND id >= {id} AND {these})")
            }
            None => "false".to_owned(),
        };
        let is_new = format!("SELECT NOT ({} OR {}) AS is_new", had(&same), had(&none));
        let part = |these: &str| {
            format!(
                "(SELECT {columns} FROM {from} WHERE {wanted} AND {these} ORDER BY {by} LIMIT {each})"
            )
        };
        let count = |these: &str| {
            format!(
                "(SELECT count(*) FROM (SELECT FROM {from} WHERE {wanted} AND {these} LIMIT {}) AS counted)",
                MOST_OF_ONE + 1
            )
        };
        format!(
            "WITH RECURSIVE walk (met, met_key, had, had_none, is_new, found) AS (
               (SELECT first.*, one.is_new, one.is_new::int::bigint FROM (
                  SELECT id AS \"its newest\", {key} AS \"its key\", array_remove(ARRAY[{key}], NULL) AS had, ({key}) IS NULL AS had_none
                  FROM {from} WHERE {wanted}{start} ORDER BY id DESC LIMIT 1) AS first CROSS JOIN LATERAL ({is_new}) AS one)
               UNION ALL
               SELECT next.\"its newest\", next.\"its key\", CASE WHEN next.\"its key\" IS NULL THEN walk.had ELSE walk.had || next.\"its key\" END,
                 walk.had_none OR next.\"its key\" IS NULL, one.is_new, walk.found + one.is_new::int
               FROM walk CROSS JOIN LATERAL (
                  SELECT id AS \"its newest\", {key} AS \"its key\" FROM {from}
                  WHERE {wanted} AND id < walk.met AND CASE WHEN ({key}) IS NULL THEN NOT walk.had_none ELSE ({key}) <> ALL (walk.had) END
                  ORDER BY id DESC LIMIT 1) AS next CROSS JOIN LATERAL ({is_new}) AS one
               WHERE walk.found <= {size}),
             head AS (SELECT met AS \"its newest\", met_key AS \"its key\" FROM walk WHERE is_new ORDER BY met DESC LIMIT {size})
             SELECT each.*, head.\"its newest\", head.\"its key\" IS NULL AS \"its none\", (SELECT max(found) FROM walk) AS \"its found\",
               {} + {} AS \"its total\"
             FROM head CROSS JOIN LATERAL (SELECT part.*, row_number() OVER () AS \"its place\" FROM ({} UNION ALL {}) AS part) AS each
             ORDER BY head.\"its newest\" DESC, each.\"its place\"",
            count(&same),
            count(&none),
            part(&same),
            part(&none),
        )
    }
}
