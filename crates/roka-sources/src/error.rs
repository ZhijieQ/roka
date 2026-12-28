use roka_core::{Error, Refusal};

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Failure {
    #[error("{0}")]
    Away(String),
    #[error("{0}")]
    Unfit(String),
    #[error("{0}")]
    Unknown(String),
    #[error("{0}")]
    Again(String),
    #[error("{0}")]
    Refused(Box<Refusal>),
    #[error("{0}")]
    Wrong(String),
}

impl Failure {
    pub(crate) fn refused(refusal: Refusal) -> Self {
        Self::Refused(Box::new(refusal))
    }
    pub(crate) fn at_the_end(self) -> Self {
        if let Self::Away(said) = self {
            return Self::Unknown(said);
        }
        self
    }
}

impl From<Refusal> for Failure {
    fn from(refusal: Refusal) -> Self {
        Self::refused(refusal)
    }
}

pub(crate) enum Ended {
    There(Failure),
    Here(Error),
}

impl From<Failure> for Ended {
    fn from(failure: Failure) -> Self {
        Self::There(failure)
    }
}

impl From<Error> for Ended {
    fn from(error: Error) -> Self {
        match error {
            Error::Refused(no) => Self::Here(Error::Refused(no)),
            Error::Failed(error) => match error.downcast::<Failure>() {
                Ok(failure) => Self::There(failure),
                Err(error) => Self::Here(Error::Failed(error)),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Unfit(pub String);

impl From<Unfit> for Failure {
    fn from(unfit: Unfit) -> Self {
        Self::Unfit(unfit.0)
    }
}
