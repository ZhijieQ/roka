//! What is in a block: table by table the rows of some hundred records, column by column as JSON, pressed with zstd. First stand the ids of
//! the records, or `null` where their own rows are in it; then a header before each table, `[table, link, under, via, rows, columns]`,
//! and behind it so many `["column", [each row's value]]`.

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fmt,
    io::Write,
};

use anyhow::{Context as _, ensure};
use roka_guard::{Keys, MARK, Place};
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};
use serde_json::value::RawValue;
use uuid::Uuid;

use crate::WarmLink;

const LEVEL: i32 = 19;

/// Which rows of a block, by the place of their section.
type Picked = Vec<Vec<usize>>;

#[derive(Clone)]
pub(crate) struct Block {
    /// Whose rows are in it, where their own are not.
    records: Option<Vec<Uuid>>,
    sections: Vec<Section>,
    /// How many bytes it is before it is pressed.
    pub size: usize,
}

#[derive(Clone)]
struct Section {
    table: String,
    nth: i32,
    under: Option<i32>,
    via: Option<String>,
    rows: usize,
    columns: Vec<(String, Vec<Box<RawValue>>)>,
}

/// A block as it is kept.
pub(crate) struct Pressed {
    pub body: Vec<u8>,
    pub sum: [u8; 32],
    pub size: usize,
}

/// The fields of a row in their order.
struct Fields(Vec<(String, Box<RawValue>)>);

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Each;
        impl<'de> Visitor<'de> for Each {
            type Value = Fields;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a row")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Fields, M::Error> {
                let mut all = Vec::with_capacity(map.size_hint().unwrap_or(16));
                while let Some(one) = map.next_entry()? {
                    all.push(one);
                }
                Ok(Fields(all))
            }
        }
        from.deserialize_map(Each)
    }
}

/// The id a value is, where it is one.
fn id_of(value: &RawValue) -> Option<Uuid> {
    let said = value.get().strip_prefix('"')?.strip_suffix('"')?;
    Uuid::try_parse(said).ok()
}

/// Bytes as the database writes them in JSON.
fn bytes_of(value: &RawValue) -> Option<Vec<u8>> {
    of_hex(value.get().strip_prefix(r#""\\x"#)?.strip_suffix('"')?)
}
fn as_bytes(bytes: &[u8]) -> anyhow::Result<Box<RawValue>> {
    let said = format!(r#""\\x{}""#, hex(bytes));
    Ok(RawValue::from_string(said)?)
}
pub(super) fn of_hex(hex: &str) -> Option<Vec<u8>> {
    let digit = |byte: u8| {
        char::from(byte)
            .to_digit(16)
            .and_then(|n| u8::try_from(n).ok())
    };
    let (pairs, rest) = hex.as_bytes().as_chunks::<2>();
    let bytes = pairs
        .iter()
        .map(|[a, b]| Some(digit(*a)? << 4 | digit(*b)?));
    bytes.collect::<Option<_>>().filter(|_| rest.is_empty())
}
pub(super) fn hex(bytes: &[u8]) -> String {
    let digits = bytes.iter().flat_map(|byte| [byte >> 4, byte & 15]);
    let digits = digits.filter_map(|digit| char::from_digit(u32::from(digit), 16));
    digits.collect()
}

/// What became of what is sealed in a block.
#[derive(Debug, Default)]
pub struct Resealed {
    /// How many values of each place.
    pub done: Vec<(Place, u64)>,
    /// Those that no key there is opens: they are left as they are.
    pub shut: Vec<(Place, Uuid)>,
}

impl Section {
    /// One more row.
    fn push(&mut self, fields: Vec<(String, Box<RawValue>)>) -> anyhow::Result<()> {
        ensure!(
            self.columns.len() == fields.len(),
            "rows of {} have not all the same columns",
            self.table
        );
        for ((_, values), (_, value)) in self.columns.iter_mut().zip(fields) {
            values.push(value);
        }
        self.rows += 1;
        Ok(())
    }
    fn column(&self, name: &str) -> Option<&[Box<RawValue>]> {
        let its = self.columns.iter().find(|(its, _)| its == name);
        its.map(|(_, values)| values.as_slice())
    }
    fn ids(&self, column: &str) -> impl Iterator<Item = (usize, Uuid)> {
        let values = self.column(column).unwrap_or_default().iter();
        let ids = values
            .enumerate()
            .map(|(at, value)| Some((at, id_of(value)?)));
        ids.flatten()
    }
    fn json(&self, rows: &[usize]) -> String {
        let mut out = String::new();
        for at in rows {
            out.push_str(if out.is_empty() { "{" } else { ",{" });
            for (nth, (name, values)) in self.columns.iter().enumerate() {
                if nth > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::Value::from(name.as_str()).to_string());
                out.push(':');
                out.push_str(values.get(*at).map_or("null", |value| value.get()));
            }
            out.push('}');
        }
        out
    }
}

impl Block {
    /// Of rows as the database gives them, each with the number of its link, in the order of the links.
    pub fn of(
        links: &[WarmLink],
        records: &[Uuid],
        rows: Vec<(i32, String)>,
    ) -> anyhow::Result<Self> {
        let whole = links.iter().any(|link| link.nth == 0);
        let size = rows.iter().map(|(_, row)| row.len()).sum();
        let mut sections: Vec<Section> = Vec::new();
        for (nth, row) in rows {
            let Fields(fields) = serde_json::from_str(&row)?;
            let begins = sections.last().is_none_or(|last| last.nth != nth);
            if begins {
                let link = links.iter().find(|link| link.nth == nth);
                let link = link.with_context(|| format!("rows of no link there is: {nth}"))?;
                sections.push(Section {
                    table: link.table.clone(),
                    nth,
                    under: link.under,
                    via: link.via.clone(),
                    rows: 0,
                    columns: fields
                        .iter()
                        .map(|(name, _)| (name.clone(), Vec::new()))
                        .collect(),
                });
            }
            if let Some(section) = sections.last_mut() {
                section.push(fields)?;
            }
        }
        Ok(Self {
            records: (!whole).then(|| records.to_vec()),
            sections,
            size,
        })
    }

    fn written(&self) -> anyhow::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(self.size);
        serde_json::to_writer(&mut out, &self.records)?;
        out.write_all(b"\n")?;
        for one in &self.sections {
            let (rows, columns) = (one.rows, one.columns.len());
            let head = (&one.table, one.nth, one.under, &one.via, rows, columns);
            serde_json::to_writer(&mut out, &head)?;
            out.write_all(b"\n")?;
            for column in &one.columns {
                serde_json::to_writer(&mut out, column)?;
                out.write_all(b"\n")?;
            }
        }
        Ok(out)
    }

    pub fn press(&self) -> anyhow::Result<Pressed> {
        let plain = self.written()?;
        let body = zstd::bulk::compress(&plain, LEVEL)?;
        Ok(Pressed {
            sum: roka_guard::print_of([body.as_slice()]),
            size: plain.len(),
            body,
        })
    }

    /// Reads one as it is kept: only what is whole.
    pub fn undo(body: &[u8], sum: &[u8], size: usize) -> anyhow::Result<Self> {
        ensure!(
            roka_guard::print_of([body]) == sum,
            "it is not what was written"
        );
        let plain = zstd::bulk::decompress(body, size)?;
        ensure!(plain.len() == size, "it is not as long as it was");
        let mut from = serde_json::Deserializer::from_slice(&plain);
        let records = Deserialize::deserialize(&mut from)?;
        let mut sections = Vec::new();
        while !matches!(from.end(), Ok(())) {
            type Head = (String, i32, Option<i32>, Option<String>, usize, usize);
            let (table, nth, under, via, rows, many) = Head::deserialize(&mut from)?;
            let mut columns = Vec::with_capacity(many);
            for _ in 0..many {
                let column: (String, Vec<Box<RawValue>>) = Deserialize::deserialize(&mut from)?;
                ensure!(column.1.len() == rows, "a column of {table} is not whole");
                columns.push(column);
            }
            sections.push(Section {
                table,
                nth,
                under,
                via,
                rows,
                columns,
            });
        }
        Ok(Self {
            records,
            sections,
            size,
        })
    }

    /// Its tables in their order, each with the how manieth of its name it is.
    pub fn places_of_tables(&self) -> Vec<(String, usize)> {
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let each = self.sections.iter().map(|one| {
            let next = seen.entry(&one.table).or_default();
            let nth = *next;
            *next += 1;
            (one.table.clone(), nth)
        });
        each.collect()
    }
    /// The rows of a table at such a place, as JSON behind each other.
    pub fn rows_at(&self, table: &str, nth: usize) -> String {
        let mut its = self.sections.iter().filter(|one| one.table == table);
        let its = its.nth(nth);
        its.map(|one| one.json(&(0..one.rows).collect::<Vec<_>>()))
            .unwrap_or_default()
    }
    /// All its rows by their table.
    pub fn all(&self) -> Vec<(String, String)> {
        let all = self.sections.iter().filter(|one| one.rows > 0);
        all.map(|one| {
            (
                one.table.clone(),
                one.json(&(0..one.rows).collect::<Vec<_>>()),
            )
        })
        .collect()
    }
    /// The rows of a table at such a place are these from here on, each an object.
    pub fn becomes(&mut self, table: &str, nth: usize, rows: Vec<String>) -> anyhow::Result<()> {
        let mut its = self.sections.iter_mut().filter(|one| one.table == table);
        let section = its.nth(nth).context("a table that is not in the block")?;
        section.rows = 0;
        section
            .columns
            .iter_mut()
            .for_each(|(_, values)| values.clear());
        for row in rows {
            let Fields(fields) = serde_json::from_str(&row)?;
            if section.rows == 0 {
                let names = fields.iter().map(|(name, _)| (name.clone(), Vec::new()));
                section.columns = names.collect();
            }
            section.push(fields)?;
        }
        Ok(())
    }
    /// Without what lies in it of others than these.
    pub fn only(&self, ids: &HashSet<Uuid>) -> Self {
        let sections = self
            .sections
            .iter()
            .zip(self.picked(ids))
            .map(|(one, rows)| {
                let some = |values: &Vec<Box<RawValue>>| {
                    rows.iter()
                        .filter_map(|at| values.get(*at).cloned())
                        .collect()
                };
                let columns = one.columns.iter();
                Section {
                    table: one.table.clone(),
                    nth: one.nth,
                    under: one.under,
                    via: one.via.clone(),
                    rows: rows.len(),
                    columns: columns
                        .map(|(name, values)| (name.clone(), some(values)))
                        .collect(),
                }
            });
        let records = self.records.as_ref();
        Self {
            sections: sections.filter(|one| one.rows > 0).collect(),
            records: records.map(|all| all.iter().filter(|id| ids.contains(id)).copied().collect()),
            size: self.size,
        }
    }
    /// The rows that lie in it by themselves, as JSON behind each other.
    pub fn of_heads(&self) -> String {
        let mut heads = self.sections.iter().filter(|one| one.nth == 0);
        let first = heads.next();
        first
            .map(|one| one.json(&(0..one.rows).collect::<Vec<_>>()))
            .unwrap_or_default()
    }
    /// Whether the records whose rows are in it lie beside it themselves.
    pub fn is_of_others(&self) -> bool {
        self.records.is_some()
    }

    /// The names of the keys by which what is sealed in it is.
    pub fn keys(&self, places: &[Place]) -> Vec<String> {
        let mut all = BTreeSet::new();
        for one in &self.sections {
            for place in places.iter().filter(|place| place.table == one.table) {
                let sealed = one.column(place.column).unwrap_or_default().iter();
                let sealed = sealed.filter_map(|value| bytes_of(value));
                all.extend(sealed.filter_map(|it| Keys::sealed_by(&it).map(str::to_owned)));
            }
        }
        all.into_iter().collect()
    }
    /// Seals anew by the first key what others sealed.
    pub fn seal_anew(&mut self, keys: &Keys) -> anyhow::Result<Resealed> {
        let (first, places) = (keys.begins(), keys.places());
        let mut done = Resealed::default();
        for one in &mut self.sections {
            for place in places.iter().filter(|place| place.table == one.table) {
                let mut anew = Vec::new();
                for (at, id) in one.ids(place.id) {
                    let sealed = one
                        .column(place.column)
                        .and_then(|its| bytes_of(its.get(at)?));
                    let Some(sealed) = sealed.filter(|sealed| !sealed.starts_with(&first)) else {
                        continue;
                    };
                    let Ok(plain) = keys.open(place, id, &sealed) else {
                        done.shut.push((*place, id));
                        continue;
                    };
                    let mark = place
                        .marked
                        .then(|| keys.mark(place, &String::from_utf8_lossy(&plain)));
                    anew.push((at, keys.seal(place, id, &plain)?, mark));
                }
                if !anew.is_empty() {
                    done.done.push((*place, anew.len() as u64));
                }
                let marked = format!("{}{MARK}", place.column);
                for (at, sealed, mark) in anew {
                    for (name, values) in &mut one.columns {
                        let is = match name == place.column {
                            true => Some(&sealed),
                            false => mark.as_ref().filter(|_| *name == marked),
                        };
                        if let (Some(is), Some(value)) = (is, values.get_mut(at)) {
                            *value = as_bytes(is)?;
                        }
                    }
                }
            }
        }
        Ok(done)
    }

    pub fn rows(&self) -> usize {
        self.sections.iter().map(|one| one.rows).sum()
    }
    /// The ids of the records in it, or of its rows where they are no record's.
    pub fn ids(&self) -> impl Iterator<Item = Uuid> {
        let records = self.records.iter().flatten().copied();
        records.chain(self.heads("id"))
    }
    /// What stands in a column of what lies in it by itself.
    pub fn heads(&self, column: &str) -> impl Iterator<Item = Uuid> {
        self.sections
            .iter()
            .filter(|one| one.nth == 0)
            .flat_map(move |one| one.ids(column).map(|(_, id)| id).collect::<Vec<_>>())
    }

    /// Where what lies in it by itself stands: by the transaction that wrote it, where that counts, and its id.
    pub fn places(&self, written: bool) -> impl Iterator<Item = (u64, Uuid)> {
        let heads = self.sections.iter().filter(|one| one.nth == 0);
        heads.flat_map(move |one| {
            let xids = one.column("xid").filter(|_| written).unwrap_or_default();
            let xid = |at: usize| xids.get(at)?.get().trim_matches('"').parse().ok();
            let all = one.ids("id").map(|(at, id)| (xid(at).unwrap_or(0), id));
            all.collect::<Vec<_>>()
        })
    }
    /// The transactions that wrote it are of another count, and before all of this one.
    pub fn comes_before_all(&mut self) {
        let columns = self.sections.iter_mut().flat_map(|one| &mut one.columns);
        for (_, values) in columns.filter(|(name, _)| name == "xid") {
            for value in values.iter_mut() {
                if let Ok(first) = RawValue::from_string("\"0\"".to_owned()) {
                    *value = first;
                }
            }
        }
    }

    /// The rows of these records, and of all that is theirs.
    fn picked(&self, ids: &HashSet<Uuid>) -> Picked {
        let mut owners: HashMap<i32, HashSet<Uuid>> = HashMap::from([(0, ids.clone())]);
        let mut all = Vec::with_capacity(self.sections.len());
        for one in &self.sections {
            let by = one.via.as_deref().unwrap_or("id");
            let of = owners.get(&one.under.unwrap_or(0));
            let rows = one
                .ids(by)
                .filter(|(_, id)| of.is_some_and(|of| of.contains(id)));
            let rows: Vec<usize> = rows.map(|(at, _)| at).collect();
            if one.nth > 0 && self.sections.iter().any(|o| o.under == Some(one.nth)) {
                let mine: HashSet<usize> = rows.iter().copied().collect();
                let its = one.ids("id").filter(|(at, _)| mine.contains(at));
                owners.insert(one.nth, its.map(|(_, id)| id).collect());
            }
            all.push(rows);
        }
        all
    }
    fn told(&self, picked: &Picked) -> impl Iterator<Item = (&Section, String)> {
        let each = self.sections.iter().zip(picked);
        each.filter(|(_, rows)| !rows.is_empty())
            .map(|(one, rows)| (one, one.json(rows)))
    }

    /// The rows of these records by their table, as JSON behind each other.
    pub fn of_these(&self, ids: &HashSet<Uuid>) -> Vec<(String, String)> {
        let picked = self.picked(ids);
        let all = self.told(&picked);
        all.map(|(one, json)| (one.table.clone(), json)).collect()
    }
    /// The same as an array for each link of the kind as it is now, by its number.
    pub fn by_link(&self, links: &[WarmLink], ids: &HashSet<Uuid>) -> anyhow::Result<Vec<String>> {
        let most = links.iter().map(|link| link.nth).max().unwrap_or_default();
        let mut all = vec!["[]".to_owned(); usize::try_from(most)? + 1];
        let picked = self.picked(ids);
        for (one, json) in self.told(&picked) {
            let link = links
                .iter()
                .find(|link| link.table == one.table && link.via == one.via);
            let link = link.with_context(|| {
                format!("the rows of {} have no place to go back to", one.table)
            })?;
            if let Some(its) = all.get_mut(usize::try_from(link.nth)?) {
                *its = format!("[{json}]");
            }
        }
        Ok(all)
    }
    /// The rows that lie in it by themselves of which this column is this.
    pub fn found_by(&self, column: &str, is: Uuid) -> HashSet<Uuid> {
        let mut found = HashSet::new();
        for one in self.sections.iter().filter(|one| one.nth == 0) {
            let at = one.ids(column).filter(|(_, id)| *id == is);
            let at: HashSet<usize> = at.map(|(at, _)| at).collect();
            found.extend(
                one.ids("id")
                    .filter(|(n, _)| at.contains(n))
                    .map(|(_, id)| id),
            );
        }
        found
    }

    /// The ids of the rows of each link.
    pub fn ids_by_link(&self) -> Vec<(i32, Vec<Uuid>)> {
        let each = self.sections.iter();
        each.map(|one| (one.nth, one.ids("id").map(|(_, id)| id).collect()))
            .collect()
    }
    /// What these rows of a table name in a column.
    pub fn named_by(&self, table: &str, ids: &HashSet<Uuid>, column: &str) -> HashSet<Uuid> {
        let mut named = HashSet::new();
        for one in self.sections.iter().filter(|one| one.table == table) {
            let these = one.ids("id").filter(|(_, id)| ids.contains(id));
            let these: HashSet<usize> = these.map(|(at, _)| at).collect();
            let its = one.ids(column).filter(|(at, _)| these.contains(at));
            named.extend(its.map(|(_, id)| id));
        }
        named
    }

    /// A filter of all ids that are named in it, but for those of its own rows.
    pub fn names(&self) -> Vec<u8> {
        let mut own: HashSet<Uuid> = self.ids().collect();
        for one in &self.sections {
            own.extend(one.ids("id").map(|(_, id)| id));
        }
        let mut named = HashSet::new();
        for (_, values) in self.sections.iter().flat_map(|one| &one.columns) {
            for value in values {
                ids_in(value.get(), &mut named);
            }
        }
        named.retain(|id| !own.contains(id));
        Names::of(&named)
    }
}

/// All ids that stand in a text.
fn ids_in(text: &str, into: &mut HashSet<Uuid>) {
    const LONG: usize = 36;
    let bytes = text.as_bytes();
    let mut at = 0;
    while let Some(some) = bytes.get(at..at + LONG) {
        let dashed = [8, 13, 18, 23].iter().all(|n| some.get(*n) == Some(&b'-'));
        match dashed.then(|| Uuid::try_parse_ascii(some)) {
            Some(Ok(id)) => {
                into.insert(id);
                at += LONG;
            }
            _ => at += 1,
        }
    }
}

/// Whether an id certainly is not among some, or may be: ten bits for each.
pub(crate) struct Names;

impl Names {
    const BITS: usize = 10;
    const TIMES: u64 = 7;

    fn bits(id: Uuid, many: u64) -> impl Iterator<Item = usize> {
        let mix = |x: u64| {
            let x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            x ^ (x >> 31)
        };
        let (high, low) = id.as_u64_pair();
        let (first, step) = (mix(high ^ low.rotate_left(32)), mix(low) | 1);
        (0..Self::TIMES).map(move |n| {
            let bit = first.wrapping_add(step.wrapping_mul(n)) % many.max(1);
            usize::try_from(bit).unwrap_or_default()
        })
    }
    fn of(ids: &HashSet<Uuid>) -> Vec<u8> {
        let mut all = vec![0_u8; (ids.len() * Self::BITS).div_ceil(8).max(1)];
        let many = all.len() as u64 * 8;
        for bit in ids.iter().flat_map(|id| Self::bits(*id, many)) {
            if let Some(byte) = all.get_mut(bit / 8) {
                *byte |= 1 << (bit % 8);
            }
        }
        all
    }
    pub fn may_have(all: &[u8], id: Uuid) -> bool {
        let is_set = |bit: usize| {
            all.get(bit / 8)
                .is_some_and(|byte| byte & (1 << (bit % 8)) > 0)
        };
        Self::bits(id, all.len() as u64 * 8).all(is_set)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(nth: i32, table: &str, under: Option<i32>, via: Option<&str>) -> WarmLink {
        WarmLink {
            kind: "order".to_owned(),
            nth,
            table: table.to_owned(),
            under,
            via: via.map(str::to_owned),
            among: None,
            moment: None,
            cold: true,
            usual: None,
            by: None,
        }
    }

    #[test]
    fn bytes_are_read_and_written_as_the_database_does() {
        let said = r#""\\x00ff10""#;
        let raw = RawValue::from_string(said.to_owned()).unwrap();
        let bytes = bytes_of(&raw).unwrap();
        assert_eq!(bytes, [0, 255, 16]);
        assert_eq!(as_bytes(&bytes).unwrap().get(), said);
        let other = RawValue::from_string(r#""x""#.to_owned()).unwrap();
        assert!(bytes_of(&other).is_none());
    }

    #[test]
    fn only_some_are_left_and_a_table_has_other_rows() {
        let (one, other) = (Uuid::from_u128(1), Uuid::from_u128(2));
        let links = [
            link(0, "shop.orders", None, None),
            link(1, "shop.lines", Some(0), Some("order_id")),
        ];
        let line = |of: Uuid| (1, format!(r#"{{"order_id":"{of}","said":"x"}}"#));
        let rows = vec![line(one), line(other), line(one)];
        let made = Block::of(&links[1..], &[one, other], rows).unwrap();
        let mut left = made.only(&HashSet::from([one]));
        assert_eq!((left.rows(), left.ids().count()), (2, 1));
        assert!(left.is_of_others());
        let anew = vec![format!(r#"{{"order_id":"{one}","said":"","more":1}}"#)];
        left.becomes("shop.lines", 0, anew.clone()).unwrap();
        assert_eq!(left.all(), [("shop.lines".to_owned(), anew[0].clone())]);
    }

    #[test]
    fn what_is_pressed_comes_out_as_it_went_in() {
        let (one, other, person) = (Uuid::from_u128(1), Uuid::from_u128(2), Uuid::from_u128(9));
        let (line, unlike) = (Uuid::from_u128(3), Uuid::from_u128(4));
        let links = [
            link(0, "shop.orders", None, None),
            link(1, "shop.lines", Some(0), Some("order_id")),
            link(2, "shop.marks", Some(1), Some("line_id")),
        ];
        let rows = vec![
            (0, format!(r#"{{"id":"{one}","by":"{person}","sum":1.10}}"#)),
            (0, format!(r#"{{"id":"{other}","by":null,"sum":2.0}}"#)),
            (
                1,
                format!(r#"{{"id":"{line}","order_id":"{one}","said":{{"a": [1, null]}}}}"#),
            ),
            (
                1,
                format!(r#"{{"id":"{unlike}","order_id":"{other}","said":null}}"#),
            ),
            (2, format!(r#"{{"line_id":"{line}","mark":"\u4e00\n"}}"#)),
        ];
        let made = Block::of(&links, &[one, other], rows.clone()).unwrap();
        let kept = made.press().unwrap();
        let back = Block::undo(&kept.body, &kept.sum, kept.size).unwrap();
        assert_eq!(back.rows(), 5);
        let his = back.of_these(&HashSet::from([one]));
        let his: Vec<_> = his.iter().map(|(t, r)| (t.as_str(), r.as_str())).collect();
        assert_eq!(
            his,
            [
                ("shop.orders", rows[0].1.as_str()),
                ("shop.lines", rows[2].1.as_str()),
                ("shop.marks", rows[4].1.as_str())
            ]
        );
        let names = back.names();
        assert!(Names::may_have(&names, person));
        assert!(!Names::may_have(&names, Uuid::from_u128(77)));
        assert!(Block::undo(&kept.body, &[0; 32], kept.size).is_err());
    }
}
