//! Which of two a deployment is ([`System`]), and which its database is of: that is written there as it is made, and never after. A
//! program for trying goes nowhere near what is real, and the real one takes nothing for real that is emptied at any time.

use anyhow::{Context as _, bail, ensure};
use jiff::Timestamp;
use roka_core::{
    Reader, Result, Schema, System, Topic,
    outside::{OUTSIDE_CHANGED, Outside, Why},
};
use roka_web::{Json, Module, PUBLIC, get};
use serde::Serialize;
use tokio_postgres::Client;

/// What is told as the data of a system for trying is put in anew.
pub(crate) const PUT_IN: &str = "roka.system";

pub(crate) fn module(system: System) -> Module {
    let module =
        Module::new("system")
            .topics(&[PUT_IN])
            .routes([get("/api/system", PUBLIC, asked).for_guests()]);
    match system {
        System::Main => module,
        System::Develop => module
            .permissions(&[crate::reset::RESET])
            .routes(crate::reset::routes()),
    }
}

/// Which system this is, for whoever is about to do something in it.
#[derive(Serialize, Schema)]
#[schema(name = "WhichSystem")]
struct Which {
    /// `main`, the real one, or `develop`, one for trying: all in it is made up, and may be emptied at any time.
    system: String,
    /// When what is made up was last put in: its dates go by that week.
    #[serde(skip_serializing_if = "Option::is_none")]
    data_since: Option<Timestamp>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    simulated: Vec<Simulated>,
}

#[derive(Serialize, Schema)]
#[schema(name = "SimulatedOutside")]
struct Simulated {
    name: String,
    why: Why,
}

async fn asked(db: Reader) -> Result<Json<Which>> {
    let system = db.context().system;
    let data_since = match system {
        System::Main => None,
        System::Develop => data_since(&db).await?,
    };
    db.watch(Topic::new(OUTSIDE_CHANGED));
    let outside = db.shared::<Outside>()?.all_in(&db).await?;
    let guest = db.caller().account.is_none();
    let simulated = outside
        .into_iter()
        .filter(|one| one.before_sign_in || !guest)
        .filter_map(|one| {
            let why = one.simulated?;
            Some(Simulated {
                name: one.name.to_owned(),
                why,
            })
        });
    Ok(Json(Which {
        system: system.to_string(),
        data_since,
        simulated: simulated.collect(),
    }))
}

/// When what is made up was last put in.
pub(crate) async fn data_since(db: &Reader) -> Result<Option<Timestamp>> {
    db.scalar("SELECT max(done_at) FROM roka.seed", &[]).await
}

/// Of which system a database is, as it says itself; `None` where nothing was ever made in it. One that says nothing is from before
/// there were two, and real.
pub(crate) async fn of(db: &Client) -> anyhow::Result<Option<System>> {
    let sql = "SELECT to_regclass('roka_system.mark') IS NOT NULL, to_regclass('roka_migrations.ran') IS NOT NULL";
    let row = db.query_one(sql, &[]).await?;
    let (marked, made): (bool, bool) = (row.try_get(0)?, row.try_get(1)?);
    if !marked {
        if !made {
            return Ok(None);
        }
        let sql = "SELECT EXISTS (SELECT FROM roka_migrations.ran)";
        let any: bool = db.query_one(sql, &[]).await?.try_get(0)?;
        return Ok(any.then_some(System::Main));
    }
    let row = db
        .query_opt("SELECT system FROM roka_system.mark", &[])
        .await?
        .context(
            "the database does not say any more which system it is of: roka_system.mark is empty",
        )?;
    let said: String = row.try_get(0)?;
    let system = System::of(&said);
    Ok(Some(system.with_context(|| {
        format!("the database says it is of the system {said:?}, which there is not")
    })?))
}

/// Refuses a database of the other system. One in which nothing was made yet is of none.
pub(crate) async fn fits(db: &Client, system: System) -> anyhow::Result<Option<System>> {
    let its = of(db).await?;
    match (system, its) {
        (System::Develop, Some(System::Main)) => bail!(
            "APP_SYSTEM is develop, and this database is of the real system (main): a program for trying does not touch it"
        ),
        (System::Main, Some(System::Develop)) => bail!(
            "this database is of a system for trying (develop) and is emptied at any time, and APP_SYSTEM is main: nothing real is done in it"
        ),
        _ => Ok(its),
    }
}

/// Before the tables are made: has a database that does not say it yet say which system it is of, and refuses one of the other. `runs` is the login of the
/// running program, quoted, where that is another than the one that owns the tables.
pub(crate) async fn mark(db: &Client, system: System, runs: Option<&str>) -> anyhow::Result<()> {
    fits(db, system).await?;
    if !marked(db).await? {
        // Two that begin at once: the second finds it said.
        db.batch_execute(&format!(
            "BEGIN;
             SET LOCAL client_min_messages = warning;
             SELECT pg_advisory_xact_lock(hashtextextended('roka.system', 0));
             CREATE SCHEMA IF NOT EXISTS roka_system;
             CREATE TABLE IF NOT EXISTS roka_system.mark (
               one    boolean PRIMARY KEY DEFAULT true CHECK (one),
               system text NOT NULL CHECK (system IN ('main', 'develop'))
             );
             INSERT INTO roka_system.mark (system) VALUES ('{system}') ON CONFLICT DO NOTHING;
             COMMIT"
        ))
        .await
        .context("write down which system the database is of")?;
        fits(db, system).await?;
        if system.is_develop() {
            db.batch_execute(EMPTIES).await?;
        }
    } else if system.is_develop() {
        // It came with the database or not at all: one that only says it is for trying is not emptied.
        ensure!(
            may_be_emptied(db).await?,
            "the database says it is of a system for trying (develop), and was not made as one: nothing is done in it"
        );
        db.batch_execute(EMPTIES).await?;
    }
    if let Some(runs) = runs {
        db.batch_execute(&format!(
            "GRANT USAGE ON SCHEMA roka_system TO {runs};
             REVOKE ALL ON roka_system.mark FROM {runs};
             GRANT SELECT ON roka_system.mark TO {runs}"
        ))
        .await?;
        if system.is_develop() {
            db.batch_execute(&format!(
                "GRANT EXECUTE ON FUNCTION {EMPTY}, {GOES_ON} TO {runs}"
            ))
            .await?;
        }
    }
    Ok(())
}

/// A copy with nothing in it is of the system the database is of that it was made from.
pub(crate) async fn marked_as_in(from: &Client, copy: &Client) -> anyhow::Result<()> {
    if marked(from).await? {
        let sql = "SELECT system FROM roka_system.mark";
        let system: String = from.query_one(sql, &[]).await?.try_get(0)?;
        let sql = "INSERT INTO roka_system.mark (system) VALUES ($1) ON CONFLICT DO NOTHING";
        copy.execute(sql, &[&system]).await?;
    }
    Ok(())
}

async fn marked(db: &Client) -> anyhow::Result<bool> {
    let sql = "SELECT to_regclass('roka_system.mark') IS NOT NULL";
    Ok(db.query_one(sql, &[]).await?.try_get(0)?)
}

const EMPTY: &str = "roka_system.empty(text[], text[], text[], timestamptz)";
const GOES_ON: &str = "roka_system.goes_on(text, bigint)";

/// Whether what empties it is there: put in only as a database for trying is made.
pub(crate) async fn may_be_emptied(db: &Client) -> anyhow::Result<bool> {
    let sql = "SELECT to_regprocedure($1::text) IS NOT NULL";
    Ok(db.query_one(sql, &[&EMPTY]).await?.try_get(0)?)
}

/// What only the database of a system for trying has: what empties it, what has a sequence go on after a number that was written, and what
/// keeps whoever sits in the seat of another from what stays.
pub(crate) const EMPTIES: &str = r#"
CREATE OR REPLACE FUNCTION roka_system.empty(p_tables text[], p_sequences text[], p_kinds text[], p_at timestamptz) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  these text;
  refuses text[];
  one   text;
  n     bigint;
BEGIN
  IF (SELECT system FROM roka_system.mark) IS DISTINCT FROM 'develop' THEN
    RAISE EXCEPTION 'this database is of the real system: it is not emptied';
  END IF;
  -- In one order each time, with what is old of them, and with what is left of those that were pressed.
  SELECT string_agg(name, ', ' ORDER BY name COLLATE "C") INTO these FROM (
    SELECT DISTINCT to_regclass(side)::text AS name FROM unnest(p_tables) AS t, unnest(ARRAY[t, roka.warm_of(t), roka.cold_of(t)]) AS side
    WHERE to_regclass(side) IS NOT NULL) AS all_of;
  PERFORM set_config('roka.old', 'moves', true);
  PERFORM set_config('roka.removing', 'yes', true);
  EXECUTE 'LOCK TABLE ' || these || ' IN ACCESS EXCLUSIVE MODE';
  -- A module may have a table refuse to be emptied, as one that is only added to does: here all of it goes, and it refuses again afterwards.
  SELECT coalesce(array_agg(format('ALTER TABLE %s %%s TRIGGER %I', g.tgrelid::regclass, g.tgname)), '{}') INTO refuses
    FROM pg_trigger g WHERE g.tgtype & 32 <> 0 AND g.tgenabled = 'O' AND g.tgrelid = ANY (string_to_array(these, ', ')::regclass[]);
  FOREACH one IN ARRAY refuses LOOP
    EXECUTE format(one, 'DISABLE');
  END LOOP;
  EXECUTE 'TRUNCATE ' || these || ' RESTART IDENTITY';
  FOREACH one IN ARRAY refuses LOOP
    EXECUTE format(one, 'ENABLE');
  END LOOP;
  FOREACH one IN ARRAY p_sequences LOOP
    EXECUTE 'ALTER SEQUENCE ' || one::regclass || ' RESTART';
  END LOOP;
  DELETE FROM roka.share WHERE kind = ANY (p_kinds);
  DELETE FROM roka.bin WHERE kind = ANY (p_kinds);
  DELETE FROM roka_tasks.deadline WHERE kind = ANY (p_kinds);
  DELETE FROM roka_cold.forget WHERE kind = ANY (p_kinds);
  DELETE FROM roka_cold.stays WHERE kind = ANY (p_kinds);
  DELETE FROM roka_cold.block WHERE kind = ANY (p_kinds);
  -- The next round takes their files away.
  UPDATE roka_cold.pack SET unwanted_at = p_at, clears = true WHERE kind = ANY (p_kinds) AND unwanted_at IS NULL;
  DELETE FROM roka_cold.point p WHERE p."table" = ANY (p_tables)
    OR NOT EXISTS (SELECT FROM roka_cold.block b JOIN roka.warm_link l ON l.kind = b.kind AND l.nth = 0 WHERE l."table" <> 'roka.audit');
  -- What is put in again has the numbers it had: what was done to it before would be taken for its own.
  DELETE FROM roka.audit WHERE kind = ANY (p_kinds);
  GET DIAGNOSTICS n = ROW_COUNT;
  IF n > 0 THEN
    INSERT INTO roka.removal (at, what, rows) VALUES (p_at, 'audit', n);
  END IF;
  PERFORM set_config('roka.removing', '', true);
  PERFORM set_config('roka.old', '', true);
END $$;

CREATE OR REPLACE FUNCTION roka_system.goes_on(p_sequence text, p_last bigint) RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $$
DECLARE
  last bigint;
BEGIN
  IF (SELECT system FROM roka_system.mark) IS DISTINCT FROM 'develop' THEN
    RAISE EXCEPTION 'this database is of the real system: its numbers go on by themselves';
  END IF;
  EXECUTE 'SELECT last_value FROM ' || p_sequence::regclass INTO last;
  IF p_last >= last THEN
    PERFORM setval(p_sequence::regclass, p_last);
  END IF;
END $$;

CREATE OR REPLACE FUNCTION roka_system.not_seated() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF current_setting('roka.seated', true) = 'yes' THEN
    RAISE EXCEPTION '% stays when the system is reset: whoever sits in the seat of another does not change it', TG_TABLE_NAME USING ERRCODE = 'RK403';
  END IF;
  RETURN CASE TG_OP WHEN 'DELETE' THEN OLD ELSE NEW END;
END $$;

REVOKE ALL ON FUNCTION roka_system.empty(text[], text[], text[], timestamptz), roka_system.goes_on(text, bigint) FROM PUBLIC;
"#;

/// Has these tables, and no others, refuse whoever sits in the seat of another: those that stay when a system for trying is reset.
pub(crate) async fn guard(db: &Client, tables: &[&str]) -> anyhow::Result<()> {
    let sql = "SELECT (SELECT array_agg(t) FROM unnest($1::text[]) AS t WHERE to_regclass(t) IS NOT NULL AND NOT EXISTS (SELECT FROM pg_trigger g WHERE g.tgrelid = to_regclass(t) AND g.tgname = 'roka_seated')),
        (SELECT array_agg(g.tgrelid::regclass::text) FROM pg_trigger g WHERE g.tgname = 'roka_seated' AND g.tgparentid = 0 AND g.tgrelid <> ALL (SELECT to_regclass(t) FROM unnest($1::text[]) AS t WHERE to_regclass(t) IS NOT NULL))";
    let row = db.query_one(sql, &[&tables]).await?;
    let (new, old): (Option<Vec<String>>, Option<Vec<String>>) = (row.try_get(0)?, row.try_get(1)?);
    let mut all = String::new();
    for table in new.unwrap_or_default() {
        all += &format!(
            "CREATE TRIGGER roka_seated BEFORE INSERT OR UPDATE OR DELETE ON {table} FOR EACH ROW EXECUTE FUNCTION roka_system.not_seated();\n"
        );
    }
    for table in old.unwrap_or_default() {
        all += &format!("DROP TRIGGER roka_seated ON {table};\n");
    }
    db.batch_execute(&all).await?;
    Ok(())
}
