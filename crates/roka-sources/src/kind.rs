use crate::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Postgres,
    #[cfg(feature = "mysql")]
    Mysql,
}

impl Kind {
    pub(crate) fn quoted(self, name: &str) -> String {
        let mark = match self {
            Self::Postgres => '"',
            #[cfg(feature = "mysql")]
            Self::Mysql => '`',
        };
        let twice = format!("{mark}{mark}");
        let each = name.split('.');
        let each = each.map(|part| format!("{mark}{}{mark}", part.replace(mark, &twice)));
        each.collect::<Vec<_>>().join(".")
    }

    pub(crate) fn mark(self, nth: usize) -> String {
        match self {
            Self::Postgres => format!("${nth}"),
            #[cfg(feature = "mysql")]
            Self::Mysql => "?".to_owned(),
        }
    }

    pub(crate) fn compared(self, nth: usize, value: &Cell) -> String {
        match (self, value) {
            #[cfg(feature = "mysql")]
            (Self::Mysql, Cell::Decimal(_)) => "CAST(? AS DECIMAL(65,30))".to_owned(),
            _ => self.mark(nth),
        }
    }

    pub(crate) fn takes_many(self) -> bool {
        self == Self::Postgres
    }

    pub(crate) fn empty_comes_last(self, down: bool) -> bool {
        match self {
            Self::Postgres => !down,
            #[cfg(feature = "mysql")]
            Self::Mysql => down,
        }
    }
}
