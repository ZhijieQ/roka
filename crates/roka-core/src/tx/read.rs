use std::any::type_name;

use anyhow::anyhow;
use serde_json::Value as Json;
use tokio_postgres::{Row, types::FromSql};
use uuid::Uuid;

use super::{Asking, Ruled, its_own};
use crate::{
    Caller, Kind, Params, Reader, Record, Refusal, Resource, Result, Rule, Topic, Which,
    field::select, rule::Here, which::Sight,
};

pub(super) fn not_there<T: Resource>(named: Option<Vec<Uuid>>) -> Refusal {
    match named {
        Some(ids) => Refusal::unseen(T::NAME, ids),
        None => Refusal::not_found(),
    }
}

impl Reader {
    /// Opens one; 404 for what is not there and for what he may not see, the same for both. By its id, or by a rule no two of
    /// them fit (`Order::number.is(number)`): two that do are a mistake of the code, said as soon as there are, unless an order
    /// says that the first of them is meant.
    pub async fn find<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<T> {
        let which = which.into();
        let named = which.ids();
        let found = self.find_one(which, Sight::His).await?;
        found.ok_or_else(|| not_there::<T>(named).into())
    }
    pub async fn find_maybe<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<Option<T>> {
        self.find_one(which.into(), Sight::His).await
    }
    /// All of them he sees, in their order; those named by their ids that he does not see are not among them.
    pub async fn find_all<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<Vec<T>> {
        self.find_them(which.into(), Sight::His).await
    }
    /// How many of them he sees.
    pub async fn count<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<i64> {
        self.count_them(which.into(), Sight::His).await
    }
    /// Whether he sees any of them.
    pub async fn exists<T: Resource>(&self, which: impl Into<Which<T>>) -> Result<bool> {
        self.is_any(which.into(), Sight::His).await
    }

    pub(super) async fn find_one<T: Resource>(
        &self,
        which: Which<T>,
        sight: Sight,
    ) -> Result<Option<T>> {
        let whole = sight == Sight::Whole;
        let Some(id) = which.one().filter(|_| self.stands_still()) else {
            let mut found = self.find_them(which.only_one(), sight).await?;
            only_one(&found)?;
            return Ok(found.pop());
        };
        if let Some(row) = self.known_record(type_name::<T>(), whole, id) {
            self.meant(&which, sight, &mut Params::default())?;
            return Ok(Some(T::read(&row)?));
        }
        let Some(row) = self.rows_that(&which, sight).await?.pop() else {
            return Ok(None);
        };
        Ok(Some(T::read(&self.knows_record(
            type_name::<T>(),
            whole,
            id,
            row,
        ))?))
    }

    pub(super) async fn find_them<T: Resource>(
        &self,
        which: Which<T>,
        sight: Sight,
    ) -> Result<Vec<T>> {
        let rows = self.rows_that(&which, sight).await?;
        Ok(rows.iter().map(T::read).collect::<Result<_, _>>()?)
    }
    async fn rows_that<T: Resource>(&self, which: &Which<T>, sight: Sight) -> Result<Vec<Row>> {
        let mut params = Params::default();
        let meant = self.meant(which, sight, &mut params)?;
        let columns = select::<T>(self, &mut params, false, sight == Sight::Whole);
        let sql = format!(
            "SELECT {columns} FROM {} WHERE {meant}{}",
            T::TABLE,
            which.tail()
        );
        let with: Vec<_> = params.refs().collect();
        let mut rows = self.rows_due(&[T::NAME], which.ids(), &sql, &with).await?;
        if rows.is_empty() && self.undo_those(which).await? {
            rows = self.rows_of(&sql, &with).await?;
        }
        Ok(rows)
    }

    pub(super) async fn count_them<T: Resource>(
        &self,
        which: Which<T>,
        sight: Sight,
    ) -> Result<i64> {
        let mut params = Params::default();
        let meant = self.meant(&which, sight, &mut params)?;
        let sql = if which.is_limited() {
            format!(
                "SELECT count(*) FROM (SELECT FROM {} WHERE {meant}{}) AS counted",
                T::TABLE,
                which.tail()
            )
        } else {
            format!("SELECT count(*) FROM {} WHERE {meant}", T::TABLE)
        };
        self.value_of(&which, &sql, &params).await
    }

    pub(super) async fn is_any<T: Resource>(&self, which: Which<T>, sight: Sight) -> Result<bool> {
        let mut params = Params::default();
        let meant = self.meant(&which, sight, &mut params)?;
        let sql = format!("SELECT EXISTS (SELECT FROM {} WHERE {meant})", T::TABLE);
        self.value_of(&which, &sql, &params).await
    }
    async fn value_of<T: Resource, V: for<'a> FromSql<'a>>(
        &self,
        which: &Which<T>,
        sql: &str,
        params: &Params,
    ) -> Result<V> {
        let with: Vec<_> = params.refs().collect();
        self.undo_those(which).await?;
        let rows = self.rows_due(&[T::NAME], which.ids(), sql, &with).await?;
        let row = rows.first().ok_or_else(Refusal::not_found)?;
        Ok(row.try_get(0)?)
    }

    /// A query of one's own over the tables of [`Resource`]s, one kind or several, each with `{visible:<its name>}` in the WHERE
    /// beside it for what he may see of it:
    /// `db.all_visible::<Sales>("SELECT … FROM shop.orders WHERE {visible:order} GROUP BY …", &[])`. Where the table goes by
    /// another name there, that is said too: `FROM shop.orders o JOIN shop.customers c … WHERE {visible:order o} AND
    /// {visible:customer c}`. It may join tables that are no `Resource`'s; one of a kind it does not say this of is an error.
    pub async fn all_visible<R: Record>(&self, sql: &str, with: Asking<'_>) -> Result<Vec<R>> {
        self.all_ruled(sql, &[], with).await
    }

    /// The same with `{rule:<name>}` where one of these rules is to stand. A rule may look at the tables of other kinds, as what says who
    /// sees one may; the statement around it may not.
    #[doc(hidden)]
    pub async fn all_ruled<R: Record>(
        &self,
        sql: &str,
        rules: &[(&str, &Ruled)],
        with: Asking<'_>,
    ) -> Result<Vec<R>> {
        let mut params = Params::behind(with.len());
        let (said, kinds) = self.filled(sql, rules, &mut params)?;
        let all: Vec<_> = with.iter().copied().chain(params.refs()).collect();
        self.all_filled(&said, &kinds, &all).await
    }

    pub(crate) fn filled(
        &self,
        sql: &str,
        rules: &[(&str, &Ruled)],
        params: &mut Params,
    ) -> Result<(String, Vec<Kind>)> {
        const VISIBLE: &str = "{visible:";
        const RULE: &str = "{rule:";
        let first = |rest: &str| {
            let each = [VISIBLE, RULE].into_iter();
            each.filter_map(|mark| Some((rest.find(mark)?, mark))).min()
        };
        let (mut said, mut rest, mut kinds) = (String::new(), sql, Vec::new());
        while let Some((at, mark)) = first(rest) {
            let (before, after) = (&rest[..at], &rest[at + mark.len()..]);
            let (of, after) = after
                .split_once('}')
                .ok_or_else(|| anyhow!("{mark} without an end: {sql}"))?;
            if mark == RULE {
                let rule = rules.iter().find(|(name, _)| *name == of);
                let (_, rule) = rule
                    .ok_or_else(|| anyhow!("{{rule:{of}}} is of no rule given with it: {sql}"))?;
                said.extend([before, "(", &rule.0, ")"]);
                rest = after;
                continue;
            }
            let (name, alias) = of.split_once(' ').unwrap_or((of, ""));
            let kind = self.context().kinds.get(name).ok_or_else(|| {
                anyhow!("{{visible:{of}}} is of no kind of record a module has: {sql}")
            })?;
            let prefix = match alias.trim() {
                "" => format!("{}.", kind.table),
                alias => format!("{alias}."),
            };
            let visible = (kind.visible)(self, &prefix, params);
            said.extend([before, "(", &visible, ")"]);
            kinds.push(kind);
            rest = after;
        }
        if kinds.is_empty() {
            return Err(anyhow!("a query without {{visible:…}}: {sql}").into());
        }
        let tables: Vec<_> = kinds.iter().map(|kind| kind.table).collect();
        self.over_none(sql, &tables)?;
        said.push_str(rest);
        Ok((said, kinds))
    }
    pub(crate) async fn all_filled<R: Record>(
        &self,
        said: &str,
        kinds: &[Kind],
        all: Asking<'_>,
    ) -> Result<Vec<R>> {
        let names: Vec<_> = kinds.iter().map(|kind| kind.name).collect();
        for name in &names {
            self.hears(Topic::new(*name));
        }
        let rows = self.rows_due(&names, None, said, all).await?;
        Ok(rows.iter().map(R::read).collect::<Result<_, _>>()?)
    }

    /// Which of these he sees: those that are there and his to see.
    #[doc(hidden)]
    pub async fn which_visible<T: Resource>(&self, ids: Vec<Uuid>) -> Result<Vec<Uuid>> {
        self.known::<T>()?;
        let mut params = Params::default();
        let at = params.add(ids.clone());
        let visible = self.rule(&T::visible(), &mut params);
        let sql = format!(
            "SELECT id FROM {} WHERE id = ANY ({at}) AND {visible}",
            T::TABLE
        );
        let with: Vec<_> = params.refs().collect();
        let rows = self.rows_about(T::TABLE, &ids, &sql, &with).await?;
        Ok(rows
            .iter()
            .map(|r| r.try_get(0))
            .collect::<Result<_, _>>()?)
    }

    pub(crate) async fn which_unseen<T: Resource>(&self, ids: Vec<Uuid>) -> Result<Vec<Uuid>> {
        let mut params = Params::default();
        let at = params.add(ids.clone());
        let among = match T::AMONG {
            Some((column, word)) => format!("{column} = {}", params.add(word)),
            None => "true".to_owned(),
        };
        let visible = self.aside(&T::visible(), &mut params);
        let sql = format!(
            "SELECT id FROM {} WHERE id = ANY ({at}) AND {among} AND ({visible}) IS NOT TRUE",
            T::TABLE
        );
        let with: Vec<_> = params.refs().collect();
        let rows = self.rows_about(T::TABLE, &ids, &sql, &with).await?;
        let ids = rows.iter().map(|row| row.try_get(0));
        Ok(ids.collect::<Result<_, _>>()?)
    }

    /// Which of these he would have seen as they were: `{"id": "…", "status": "paid", "store_id": "…"}`. The rule is asked of rows made of
    /// them, where what is missing is as it is now, and empty of one that is gone.
    #[doc(hidden)]
    pub async fn would_have_seen<T: Resource>(&self, mut were: Vec<Json>) -> Result<Vec<Uuid>> {
        self.known::<T>()?;
        let is_one = |name: &str| T::fields().iter().any(|(f, n)| *f == name && *n == 1);
        for was in &mut were {
            if let Json::Object(fields) = was {
                fields.retain(|name, _| is_one(name));
            }
        }
        self.fill_in(T::TABLE, &mut were).await?;
        let mut params = Params::default();
        let at = params.add(Json::Array(were));
        let visible = self.rule_at(&T::visible(), "gone.", &mut params);
        let sql = format!(
            "SELECT gone.id FROM jsonb_array_elements({at}::jsonb) AS was LEFT JOIN {} AS now ON now.id = (was->>'id')::uuid
             CROSS JOIN LATERAL jsonb_populate_record(now, was) AS gone WHERE {visible}",
            T::TABLE
        );
        let with: Vec<_> = params.refs().collect();
        let rows = self.rows_as_they_are(&sql, &with).await?;
        let ids = rows.iter().map(|row| row.try_get(0));
        Ok(ids.collect::<Result<_, _>>()?)
    }

    /// Whether a rule lets the caller do what it guards to one record.
    pub async fn lets<T: Resource>(&self, rule: &Rule<T>, id: crate::Id<T>) -> Result<bool> {
        self.known::<T>()?;
        let mut params = Params::default();
        let at = params.add(id);
        let lets = self.rule(rule, &mut params);
        let sql = format!(
            "SELECT EXISTS (SELECT FROM {} WHERE id = {at} AND {lets})",
            T::TABLE
        );
        let with: Vec<_> = params.refs().collect();
        let rows = self.rows_about(T::TABLE, &[id.into()], &sql, &with).await?;
        let row = rows.first().ok_or_else(Refusal::not_found)?;
        Ok(row.try_get(0)?)
    }

    /// Whether a rule lets each of these others do what it guards to one record, judged here: in this transaction, so what it
    /// made or changed counts, on its own connection. The answers in their order.
    pub async fn lets_each<T: Resource>(
        &self,
        rule: &Rule<T>,
        id: crate::Id<T>,
        callers: &[Caller],
    ) -> Result<Vec<bool>> {
        self.known::<T>()?;
        if callers.is_empty() {
            return Ok(Vec::new());
        }
        const AT_ONCE: usize = 64;
        self.undo(T::TABLE, &[id.into()]).await?;
        let prefix = its_own::<T>();
        let mut batch = roka_database::Batch::default();
        for some in callers.chunks(AT_ONCE) {
            let mut params = Params::default();
            let at = params.add(id);
            let each: Vec<String> = some
                .iter()
                .map(|caller| {
                    let lets = rule.said(
                        Here {
                            caller,
                            ..self.here()
                        },
                        &prefix,
                        &mut params,
                    );
                    format!(
                        "EXISTS (SELECT FROM {} WHERE id = {at} AND {lets})",
                        T::TABLE
                    )
                })
                .collect();
            let sql = format!("SELECT ARRAY[{}]::bool[]", each.join(", "));
            batch.read("whom a rule lets", sql, params.into_vec());
        }
        let mut out = Vec::with_capacity(callers.len());
        for got in self.send_batch(batch).await? {
            for row in got.rows() {
                out.extend(row.try_get::<_, Vec<bool>>(0)?);
            }
        }
        Ok(out)
    }

    pub(crate) fn known<T: Resource>(&self) -> Result<()> {
        if self.context().kinds.get(T::NAME).is_some() {
            return Ok(());
        }
        Err(anyhow!(
            "{} is no resource of any module: Module::resource::<{}>()",
            T::NAME,
            type_name::<T>()
        )
        .into())
    }
}

pub(super) fn only_one<T: Resource>(found: &[T]) -> Result<()> {
    if found.len() > 1 {
        return Err(anyhow!(
            "several {} are what one was asked for by: a field no two have, or an order that says which",
            T::NAME
        )
        .into());
    }
    Ok(())
}
