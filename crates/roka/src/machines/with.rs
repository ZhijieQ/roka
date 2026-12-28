use std::collections::{BTreeMap, BTreeSet};

use roka_core::{Context, Record as _, Result};
use serde::Serialize;

use super::{
    Does, Orders,
    world::{RUNS, Row, Run},
};
use crate::settings::Part;

#[derive(Debug, Serialize)]
pub(crate) struct With {
    /// Those named that are there now.
    here: BTreeSet<String>,
    /// What somebody altered of those named: it counts over what they begin with.
    altered: BTreeMap<String, String>,
    /// What nobody would do any more, though one of them begins with it: somebody took it away.
    taken: Vec<&'static str>,
}

const DUTIES: [(&str, fn(&Does) -> bool); 2] = [
    ("requests", |does| does.requests),
    ("rounds", |does| does.rounds),
];

pub(crate) async fn with(
    cx: &Context,
    with: &BTreeMap<String, Part>,
    without: &BTreeSet<String>,
) -> Result<With> {
    let is_named = |name: &String| with.contains_key(name) || without.contains(name);
    let db = cx.write.get().await?;
    let runs = roka_database::rows(&db, RUNS, &[]).await?;
    let runs = runs.iter().map(|row| Ok(Run::of(Row::read(row)?)));
    let runs: Vec<Run> = runs.collect::<Result<_>>()?;
    let mut orders = BTreeMap::new();
    for row in roka_database::rows(&db, "SELECT name, does FROM roka.machine", &[]).await? {
        let name: String = row.try_get(0)?;
        if is_named(&name) {
            let of: Orders = serde_json::from_value(row.try_get(1)?).unwrap_or_default();
            orders.insert(name, of);
        }
    }
    let here = runs
        .iter()
        .filter(|one| one.row.here && is_named(&one.row.name));
    let others = runs
        .iter()
        .filter(|one| one.stays() && !is_named(&one.row.name));
    let others: Vec<&Does> = others.map(|one| &one.does).collect();
    Ok(With {
        here: here.map(|one| one.row.name.clone()).collect(),
        taken: taken(&others, &orders, with),
        altered: orders
            .into_iter()
            .map(|(name, of)| (name, of.words()))
            .collect(),
    })
}

fn taken(
    others: &[&Does],
    orders: &BTreeMap<String, Orders>,
    with: &BTreeMap<String, Part>,
) -> Vec<&'static str> {
    let begin = with.iter().map(|(name, part)| {
        let begins = Does {
            requests: part.requests,
            rounds: part.rounds,
            ..Does::default()
        };
        let now = orders
            .get(name)
            .map_or_else(|| begins.clone(), |of| of.over(&begins));
        (begins, now)
    });
    let begin: Vec<_> = begin.collect();
    let is_taken = |does: fn(&Does) -> bool| {
        let still = begin
            .iter()
            .map(|(_, now)| now)
            .chain(others.iter().copied());
        begin.iter().any(|(begins, _)| does(begins)) && !still.into_iter().any(does)
    };
    let all = DUTIES.iter().filter(|(_, does)| is_taken(*does));
    all.map(|(name, _)| *name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_somebody_took_from_the_only_one_left_to_do_it_is_missed() {
        let part = |said: &str| Part::read(said).unwrap();
        let named = |all: &[(&str, &str)]| {
            let all = all
                .iter()
                .map(|(name, said)| ((*name).to_owned(), part(said)));
            all.collect::<BTreeMap<_, _>>()
        };
        let off = Orders {
            rounds: Some(false),
            ..Orders::default()
        };
        let orders = BTreeMap::from([("one".to_owned(), off)]);
        let two = named(&[("one", "requests rounds"), ("two", "rounds")]);
        assert!(taken(&[], &orders, &two).is_empty());
        let one = named(&[("one", "requests rounds")]);
        assert_eq!(taken(&[], &orders, &one), ["rounds"]);
        let other = Does {
            rounds: true,
            ..Does::default()
        };
        assert!(taken(&[&other], &orders, &one).is_empty());
        assert!(taken(&[], &orders, &named(&[("one", "requests")])).is_empty());
    }
}
