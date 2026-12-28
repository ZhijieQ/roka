//! Rows that belong to a record and are seen and changed with it ([`Part`]).

use std::collections::{BTreeMap, HashMap};

use anyhow::anyhow;
use roka_database::{Batch, Got, Param};
use serde_json::{Map, Value as Json};
use tokio_postgres::types::Type;
use uuid::Uuid;

use super::{
    locked,
    touched::PARTS,
    write::{columns_of, key_names, keyed, rows_into, written},
};
use crate::{
    Id, Moves, Params, Part, Reader, Refusal, Resource, Result, Tx, hot_side, which::Sight,
};

/// What a row writes to its columns, as the database is sent each value (none for an empty one).
type Written = Vec<Option<Vec<u8>>>;

impl Reader {
    /// The rows that belong to one record, where he sees the record or this transaction locked or made it (what it may save, it
    /// may read the parts of: [`crate::Unchecked::lock`] of a record he does not see). Of any other it is not there to him: 404,
    /// never an empty list he would take for a record without parts.
    pub async fn parts_of<P: Part>(&self, of: Id<P::Of>) -> Result<Vec<P>> {
        self.parts_of_one(of, Sight::His).await
    }
    /// The same of many, in one trip: each he sees with its parts, which may be none; one he does not see is not among them.
    pub async fn parts_of_all<P: Part>(
        &self,
        of: &[Id<P::Of>],
    ) -> Result<HashMap<Id<P::Of>, Vec<P>>> {
        self.parts_of_many(of, Sight::His).await
    }

    pub(super) async fn parts_of_one<P: Part>(
        &self,
        of: Id<P::Of>,
        sight: Sight,
    ) -> Result<Vec<P>> {
        self.parts_of_many(&[of], sight)
            .await?
            .remove(&of)
            .ok_or_else(|| Refusal::unseen(<P::Of as Resource>::NAME, [of.uuid()]).into())
    }

    pub(super) async fn parts_of_many<P: Part>(
        &self,
        of: &[Id<P::Of>],
        sight: Sight,
    ) -> Result<HashMap<Id<P::Of>, Vec<P>>> {
        self.known::<P::Of>()?;
        if !self.context().kinds.is_part(P::TABLE) {
            return Err(anyhow!(
                "{} is no part of any module: Module::part::<{}>()",
                P::TABLE,
                std::any::type_name::<P>()
            )
            .into());
        }
        if of.is_empty() {
            return Ok(HashMap::new());
        }
        let ids: Vec<Uuid> = of.iter().map(|id| Uuid::from(*id)).collect();
        self.watch_these::<P::Of>(ids.iter().copied());
        // The records he sees, and beside them the parts of all: those of the others are for nobody.
        let mut params = Params::default();
        let at = params.add(ids.clone());
        let head = <P::Of as Resource>::TABLE;
        let held: Vec<Uuid> = {
            let held = locked(&self.0.held);
            let mine = |id: &&Uuid| held.contains(&(head, **id));
            ids.iter().filter(mine).copied().collect()
        };
        self.undo(head, &ids).await?;
        let seen = match sight {
            Sight::Whole => "true".to_owned(),
            Sight::His if held.len() == ids.len() => "true".to_owned(),
            Sight::His => {
                let held = params.add(held);
                let visible = self.rule(&<P::Of as Resource>::visible(), &mut params);
                format!("(id = ANY ({held}) OR {visible})")
            }
        };
        let mut batch = Batch::default();
        batch.read(
            format!("whose parts are {}", P::TABLE),
            format!("SELECT id FROM {head} WHERE id = ANY ({at}) AND {seen}"),
            params.into_vec(),
        );
        batch.read(
            format!("parts {}", P::TABLE),
            format!(
                "SELECT {} FROM {} WHERE {of} = ANY ($1) ORDER BY {of}, {}",
                P::columns().join(", "),
                P::TABLE,
                P::ORDER_BY,
                of = P::OF,
            ),
            vec![Box::new(ids)],
        );
        let mut got = self.send_batch(batch).await?.into_iter().map(Got::rows);
        let mut all: HashMap<Id<P::Of>, Vec<P>> = HashMap::new();
        for row in got.next().unwrap_or_default() {
            all.insert(row.try_get(0)?, Vec::new());
        }
        for row in got.next().unwrap_or_default() {
            let part = P::read(&row)?;
            if let Some(of) = part.of()
                && let Some(his) = all.get_mut(&Id::new(of))
            {
                his.push(part);
            }
        }
        Ok(all)
    }
}

impl Tx {
    /// Puts `rows` in place of all the parts of a record this transaction locked or made (an order's lines, changed with it).
    /// Only what differs is written: rows that are no more are taken away, new ones put in, the same ones left as they are. What
    /// was taken away and put in stands in the audit of the record as `parts.<table>`, `{"removed": […], "added": […]}`, with
    /// the parts' secret fields as nothing; one that is changed ([`Part::KEY`]) is in both; where their personal fields are in it, it goes from the audit with whom the record
    /// is about. Of a record it holds no lock on, or rows that say they belong to another, it is a mistake of the code.
    pub async fn replace_parts<P: Part + serde::Serialize>(
        &self,
        of: Id<P::Of>,
        rows: &[P],
    ) -> Result<()> {
        self.held::<P::Of>(of.uuid())?;
        self.before_moving::<P::Of>(&[of.uuid()]).await?;
        if let Some(other) = rows.iter().find(|row| row.of() != Some(of.uuid())) {
            return Err(anyhow!(
                "a part put in {} of {} {of} says it belongs to {:?}",
                P::TABLE,
                <P::Of as Resource>::NAME,
                other.of()
            )
            .into());
        }
        let before: Vec<P> = self.parts_of_one(of, Sight::Whole).await?;
        // What is the same on both sides stays; each row counts once, so two alike are two. Same means the same values are
        // written to the columns, as the database is sent them: not what shows (a sealed value, a field not serialized).
        // A row whose values cannot be told (a type the program cannot write for its column) matches none, and is written anew.
        let types = self.types::<P>(P::TABLE).await?;
        let mut old: BTreeMap<Written, Vec<&P>> = BTreeMap::new();
        let mut removed = Vec::new();
        for row in &before {
            match as_written(row, &types) {
                Some(values) => old.entry(values).or_default().push(row),
                None => removed.push(row),
            }
        }
        let mut added = Vec::new();
        for row in rows {
            let same = as_written(row, &types).and_then(|values| old.get_mut(&values)?.pop());
            if same.is_none() {
                added.push(row);
            }
        }
        removed.extend(old.into_values().flatten());
        if removed.is_empty() && added.is_empty() {
            return Ok(());
        }
        let altered = altered::<P>(&mut removed, &mut added, &types)?;
        // A row taken away is found by all it holds: a part need have no id.
        let columns = P::columns().join(", ");
        let mut batch = Batch::default();
        for row in &removed {
            let mut with: Vec<Param> = vec![Box::new(of)];
            row.write(&mut with);
            let marks: Vec<String> = (2..=with.len()).map(|n| format!("${n}")).collect();
            let sql = format!(
                "DELETE FROM {hot} WHERE ctid = (SELECT ctid FROM {hot} WHERE {of_column} = $1 AND ({columns}) IS NOT DISTINCT FROM ({marks}) LIMIT 1)",
                hot = hot_side(P::TABLE),
                of_column = P::OF,
                marks = marks.join(", "),
            );
            batch.change(
                format!("take a part of {of} from {}", P::TABLE),
                Some(1),
                sql,
                with,
            );
        }
        let key = columns_of::<P>(|field| P::KEY.contains(&field));
        let rest = columns_of::<P>(|field| field != P::OF && !P::KEY.contains(&field));
        for (_, now) in &altered {
            let mut with = keyed(*now, &rest);
            with.push(Box::new(of));
            with.extend(keyed(*now, &key));
            let marks = |from: usize, many: usize| {
                let marks = (from..from + many).map(|n| format!("${n}"));
                marks.collect::<Vec<_>>().join(", ")
            };
            let sql = format!(
                "UPDATE {} SET ({}) = ROW ({}) WHERE {} = ${} AND ({}) = ({})",
                P::TABLE,
                key_names::<P>(&rest),
                marks(1, rest.len()),
                P::OF,
                rest.len() + 1,
                key_names::<P>(&key),
                marks(rest.len() + 2, key.len()),
            );
            let what = format!("change a part of {of} in {}", P::TABLE);
            batch.change(what, Some(1), sql, with);
        }
        batch.append(rows_into::<P, _>(P::TABLE, &added, ""));
        self.send_changes(batch).await?;
        for (was, now) in altered {
            removed.push(was);
            added.push(now);
        }
        let mut moves = Moves::of::<P::Of>();
        let ids = |rows: &[P]| -> Vec<Uuid> {
            let all = rows.iter().flat_map(|row| self.own(row));
            all.map(|one| one.id).collect()
        };
        let now = rows.iter().flat_map(|row| self.own(row)).collect();
        Self::owns(&mut moves, of.uuid(), ids(&before), now);
        self.have_moved(moves).await?;
        self.parts_changed(of.uuid(), &removed, &added)
    }

    /// Puts parts in with the records they say they belong to, which this transaction makes or has locked, beside those they have.
    /// Both can go at once: `tokio::try_join!(tx.insert(&order), tx.insert_parts(&lines))`. In the audit of a record that was there
    /// before it stands as in [`Tx::replace_parts`]; of any other record it is a mistake of the code.
    pub async fn insert_parts<P: Part + serde::Serialize>(&self, rows: &[P]) -> Result<()> {
        let mut added: BTreeMap<Uuid, Vec<&P>> = BTreeMap::new();
        for row in rows {
            let of = row
                .of()
                .ok_or_else(|| anyhow!("a part put in {} belongs to nothing", P::TABLE))?;
            added.entry(of).or_default().push(row);
        }
        let of: Vec<Uuid> = added.keys().copied().collect();
        self.before_moving::<P::Of>(&of).await?;
        self.send_changes(rows_into(P::TABLE, rows, "")).await?;
        let mut moves = Moves::of::<P::Of>();
        for (of, added) in added {
            // Looked at only now: the record may be on its way with them.
            self.held::<P::Of>(of)?;
            let now = added.iter().flat_map(|row| self.own(*row)).collect();
            Self::owns(&mut moves, of, Vec::new(), now);
            self.parts_changed(of, &[], &added)?;
        }
        self.have_moved(moves).await
    }

    /// Whose parts are changed was locked or made by this transaction.
    fn held<T: Resource>(&self, of: Uuid) -> Result<()> {
        if locked(&self.reader.0.held).contains(&(T::TABLE, of)) {
            return Ok(());
        }
        Err(anyhow!(
            "the parts of {} {of} are changed without its having been locked",
            T::NAME
        )
        .into())
    }

    /// Which parts of a record are others now, in its audit.
    fn parts_changed<P: Part + serde::Serialize>(
        &self,
        of: Uuid,
        removed: &[&P],
        added: &[&P],
    ) -> Result<()> {
        if removed.is_empty() && added.is_empty() {
            return Ok(());
        }
        let shown = |all: &[&P]| -> Result<Json> {
            let each = all.iter().map(|row| {
                let mut it = serde_json::to_value(row)?;
                if let Json::Object(fields) = &mut it {
                    for secret in P::SECRET {
                        if let Some(value) = fields.get_mut(*secret) {
                            *value = Json::Null;
                        }
                    }
                }
                Ok::<_, serde_json::Error>(it)
            });
            Ok(Json::Array(each.collect::<Result<_, _>>()?))
        };
        let speaks = !P::PERSONAL.is_empty();
        let (removed, added) = (shown(removed)?, shown(added)?);
        self.rows_changed::<P::Of>(of, P::TABLE, (removed, added), speaks);
        Ok(())
    }

    /// Writes into the history of a record this transaction locked or made which rows of another table it has no more and which it has now.
    /// `speaks`: they are personal data of whom the record is about, and the whole of it goes from the audit with him.
    #[doc(hidden)]
    pub fn rows_changed<T: Resource>(
        &self,
        of: Uuid,
        table: &str,
        (removed, added): (Json, Json),
        speaks: bool,
    ) {
        // Of what this transaction made, nobody saw what it had before.
        if self.changes().created.contains(&(T::TABLE, of)) {
            return;
        }
        let field = format!("{PARTS}{table}");
        let mut changed = Map::new();
        let rows = serde_json::json!({"removed": removed, "added": added});
        changed.insert(field.clone(), rows);
        let personal = speaks.then(|| self.owner_held::<T>(of)).flatten();
        let personal = personal.map(|owner| (owner, vec![field]));
        self.touched_with::<T>(of, Some(changed), personal, "update");
    }

    /// Whom a record this transaction locked is about, as it was locked.
    fn owner_held<T: Resource>(&self, id: Uuid) -> Option<Uuid> {
        let column = T::subject()?.name;
        let changes = self.changes();
        changes
            .before
            .get(&(T::TABLE, id))?
            .seen
            .get(column)?
            .as_str()?
            .parse()
            .ok()
    }
}

/// Of those that go and those that come, the ones that are the same by their key: what they were and what they are, no longer among
/// either.
fn altered<'a, P: Part>(
    removed: &mut Vec<&'a P>,
    added: &mut Vec<&'a P>,
    types: &[Type],
) -> Result<Vec<(&'a P, &'a P)>> {
    if let Some(none) = P::KEY
        .iter()
        .find(|k| !P::fields().iter().any(|(f, _)| f == *k))
    {
        let table = P::TABLE;
        return Err(anyhow!("{table} has no field {none}, which its KEY names").into());
    }
    let key = columns_of::<P>(|field| P::KEY.contains(&field));
    if key.is_empty() {
        return Ok(Vec::new());
    }
    let of = |row: &P| written(keyed(row, &key), key.iter().map(|nth| types[*nth].clone()));
    let mut before: HashMap<Written, &'a P> = HashMap::new();
    for row in removed.iter() {
        if let Some(key) = of(row) {
            before.insert(key, row);
        }
    }
    let mut both = Vec::new();
    added.retain(|now| {
        let was = of(now).and_then(|key| before.remove(&key));
        both.extend(was.map(|was| (was, *now)));
        was.is_none()
    });
    removed.retain(|row| !both.iter().any(|(was, _)| std::ptr::eq(*was, *row)));
    Ok(both)
}

fn as_written<P: Part>(row: &P, types: &[Type]) -> Option<Written> {
    let mut all = Vec::new();
    row.write(&mut all);
    written(all, types.iter().cloned())
}
