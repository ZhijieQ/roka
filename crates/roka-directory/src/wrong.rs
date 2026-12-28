use roka_core::{Error, Refusal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Filter,
    TooMany,
    Uniqueness,
    Syntax,
    Path,
    NoTarget,
    Value,
}

const KINDS: [Kind; 7] = [
    Kind::Filter,
    Kind::TooMany,
    Kind::Uniqueness,
    Kind::Syntax,
    Kind::Path,
    Kind::NoTarget,
    Kind::Value,
];

impl Kind {
    const fn answered(self) -> (u16, &'static str, &'static str) {
        match self {
            Self::Filter => (400, "scim_filter", "invalidFilter"),
            Self::TooMany => (413, "scim_too_many", "tooMany"),
            Self::Uniqueness => (409, "scim_not_unique", "uniqueness"),
            Self::Syntax => (400, "scim_syntax", "invalidSyntax"),
            Self::Path => (400, "scim_path", "invalidPath"),
            Self::NoTarget => (400, "scim_no_target", "noTarget"),
            Self::Value => (400, "scim_value", "invalidValue"),
        }
    }
}

#[derive(Debug)]
pub(crate) struct Wrong {
    pub kind: Kind,
    pub detail: String,
}

pub(crate) type Read<T> = std::result::Result<T, Wrong>;

pub(crate) fn wrong(kind: Kind, detail: impl Into<String>) -> Wrong {
    Wrong {
        kind,
        detail: detail.into(),
    }
}

impl From<Wrong> for Error {
    fn from(it: Wrong) -> Self {
        let (status, code, _) = it.kind.answered();
        Refusal::new(status, code).as_said(it.detail).into()
    }
}

pub(crate) fn scim_type(code: &str) -> Option<&'static str> {
    KINDS
        .iter()
        .map(|kind| kind.answered())
        .find(|(_, own, _)| *own == code)
        .map(|(.., its)| its)
}
