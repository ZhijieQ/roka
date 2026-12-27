//! Which of two a deployment is.

/// One for trying, whose data is made up and may be emptied at any time, or the real one. It is the same program in both; its database
/// remembers which it is of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum System {
    #[default]
    Main,
    Develop,
}

impl System {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Develop => "develop",
        }
    }
    /// `main` or `develop`.
    pub fn of(said: &str) -> Option<Self> {
        [Self::Main, Self::Develop]
            .into_iter()
            .find(|one| one.as_str() == said)
    }
    pub fn is_develop(self) -> bool {
        self == Self::Develop
    }
}

impl std::fmt::Display for System {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How the database refuses what somebody does in the seat of another to what stays when the system is reset.
pub const SEATED: &str = "RK403";
