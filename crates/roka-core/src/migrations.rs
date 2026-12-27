use roka_database::Set;

/// The migrations of a system, as `migrations!("migrations")` has them.
#[derive(Clone, Copy, Debug)]
pub struct Migrations {
    pub set: Set,
    /// Where they were read from, in the workspace; only known to a program built for development.
    pub folder: Option<&'static str>,
}

impl Migrations {
    /// Cargo does not see that a file was added to the folder, and the program would go without it: says which those are.
    pub fn missed(&self) -> Vec<String> {
        let Some(entries) = self.folder.and_then(|at| {
            let from = std::env::current_dir().ok()?;
            from.ancestors()
                .find_map(|one| std::fs::read_dir(one.join(at)).ok())
        }) else {
            return Vec::new();
        };
        let mut missed: Vec<String> = entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| {
                name.ends_with(".sql") && !self.set.files.iter().any(|f| f.name == *name)
            })
            .collect();
        missed.sort();
        missed
    }
}
