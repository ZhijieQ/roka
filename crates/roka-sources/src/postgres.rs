use anyhow::Context as _;
use roka_core::Refusal;
use roka_database::{Batch, Elsewhere, Error, Got, Mode, OpenedElsewhere, Param, Pool, Tx};

use crate::{Cell, Rows, Values, error::Failure, source::About};

pub(crate) fn open(about: &About, url: &str) -> anyhow::Result<OpenedElsewhere> {
    let how = Elsewhere {
        name: about.name,
        most: about.most,
        within: about.within,
        may_write: about.may_write,
    };
    roka_database::open_elsewhere(url, how).with_context(|| about.setting)
}

pub(crate) struct Trip {
    tx: Tx,
}

fn given(with: Values) -> Vec<Param> {
    with.into_iter().map(|one| Box::new(one) as Param).collect()
}

impl Trip {
    pub(crate) async fn begin(pool: &Pool, writes: bool) -> Result<Self, Failure> {
        let mode = if writes { Mode::Write } else { Mode::Look };
        let tx = Tx::begin(pool, mode).await.map_err(failure)?;
        Ok(Self { tx })
    }

    pub(crate) async fn read(&self, all: Vec<(String, Values)>) -> Result<Vec<Rows>, Failure> {
        let mut batch = Batch::default();
        for (sql, with) in all {
            batch.read("", sql, given(with));
        }
        let got = self.tx.send(batch).await.map_err(failure)?;
        got.into_iter().map(|one| rows(&one.rows())).collect()
    }

    pub(crate) async fn change(&self, sql: String, with: Values) -> Result<u64, Failure> {
        let mut batch = Batch::default();
        batch.change("", None, sql, given(with));
        let got = self.tx.send(batch).await.map_err(failure)?;
        Ok(got
            .iter()
            .map(|one| match one {
                Got::Changed(n) => *n,
                Got::Rows(rows) => rows.len() as u64,
            })
            .sum())
    }

    pub(crate) async fn commit(&self) -> Result<(), Failure> {
        match self.tx.commit(Batch::default()).await {
            Ok(_) => Ok(()),
            Err(error) => Err(failure(error).at_the_end()),
        }
    }
}

fn rows(all: &[tokio_postgres::Row]) -> Result<Rows, Failure> {
    let Some(first) = all.first() else {
        return Ok(Rows::default());
    };
    let columns = first.columns().iter().map(|one| one.name().to_owned());
    let columns = columns.collect();
    let each = all.iter().map(|row| {
        let cells = (0..row.len()).map(|nth| row.try_get::<_, Cell>(nth));
        cells.collect::<Result<Vec<_>, _>>()
    });
    let rows = each.collect::<Result<_, _>>();
    let rows = rows.map_err(|error| Failure::Unfit(in_words(&error)))?;
    Ok(Rows { columns, rows })
}

fn in_words(error: &tokio_postgres::Error) -> String {
    use std::error::Error as _;
    match error.source() {
        Some(source) => format!("{error}: {source}"),
        None => error.to_string(),
    }
}

fn failure(error: Error) -> Failure {
    let said = error.to_string();
    if error.is_well_again() {
        return Failure::Again(said);
    }
    let Some(code) = error.code() else {
        if error.is_away() {
            return Failure::Away(said);
        }
        let Error::Database { source, doing } = &error else {
            return Failure::Wrong(said);
        };
        return Failure::Unfit(format!("{doing}: {}", in_words(source)));
    };
    match code.code() {
        "23505" | "23P01" => Refusal::conflict("already_exists").into(),
        "23503" => Refusal::new(422, "reference_unknown").into(),
        "22001" | "22003" | "23514" | "22021" | "22P05" => {
            Refusal::new(422, "input_invalid").as_said(said).into()
        }
        "42P01" | "42703" | "42501" | "42704" | "42804" | "42883" | "3F000" | "22P02" | "23502" => {
            Failure::Unfit(said)
        }
        "57014" | "55P03" | "53300" | "25P03" => Failure::Away(said),
        _ if error.is_away() => Failure::Away(said),
        _ => Failure::Wrong(said),
    }
}
