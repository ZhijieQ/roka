use roka_database::Param;
use tokio_postgres::types::ToSql;

/// What a statement is given, put together as the statement is: nothing anybody sent ever becomes part of the SQL itself.
#[derive(Default)]
pub struct Params {
    all: Vec<Param>,
    given: usize,
    once: Vec<(String, String)>,
}

impl Params {
    /// For a statement that has `given` parameters of its own.
    pub fn behind(given: usize) -> Self {
        Self {
            given,
            ..Self::default()
        }
    }
    /// Adds one and gives how it is written in the SQL: `$3`.
    pub fn add(&mut self, value: impl ToSql + Sync + Send + 'static) -> String {
        self.push(Box::new(value))
    }
    pub fn push(&mut self, value: Param) -> String {
        self.all.push(value);
        format!("${}", self.given + self.all.len())
    }
    /// Parameters that were added after these: their marks have to be counted on from here.
    pub fn behind_these(&self) -> Self {
        Self {
            once: self.once.clone(),
            ..Self::behind(self.given + self.all.len())
        }
    }
    /// Takes those of one made by [`Params::behind_these`], with the marks they have.
    pub fn append(&mut self, other: Self) {
        self.all.extend(other.all);
        self.once = other.once;
    }
    pub(crate) fn once(&mut self, name: String, says: impl FnOnce(&mut Self) -> String) -> usize {
        let there = self.once.iter().position(|(one, _)| *one == name);
        there.unwrap_or_else(|| {
            let says = says(self);
            self.once.push((name, says));
            self.once.len() - 1
        })
    }
    pub(crate) fn takes_once(&mut self) -> impl Iterator<Item = String> + use<> {
        std::mem::take(&mut self.once)
            .into_iter()
            .map(|(_, says)| says)
    }
    pub fn into_vec(self) -> Vec<Param> {
        self.all
    }
    pub fn refs(&self) -> impl Iterator<Item = &(dyn ToSql + Sync)> {
        self.all.iter().map(|p| &**p as &(dyn ToSql + Sync))
    }
}
