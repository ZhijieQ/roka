use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
    io::Write as _,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::{
    Router,
    extract::{MatchedPath, Request},
    middleware::{Next, from_fn},
};
use roka::Program;

const ROKA_TESTS_DID: &str = "ROKA_TESTS_DID";
static WRITES_NOTHING: AtomicBool = AtomicBool::new(false);
static WRITTEN: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn write(folder: &PathBuf, lines: impl IntoIterator<Item = String>) {
    let mut written = WRITTEN.lock().unwrap();
    let written = written.get_or_insert_default();
    let mut new = String::new();
    for line in lines {
        if !written.contains(&line) {
            let _ = writeln!(new, "{line}");
            written.insert(line);
        }
    }
    if new.is_empty() {
        return;
    }
    std::fs::create_dir_all(folder).unwrap();
    let at = folder.join(std::process::id().to_string());
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(at);
    file.unwrap().write_all(new.as_bytes()).unwrap();
}

/// From here on this process writes down nothing of what is done: for a test that counts what a request costs, which would count this too.
/// To be called before its system is started.
pub fn writes_nothing_down() {
    WRITES_NOTHING.store(true, Ordering::Relaxed);
}
fn folder() -> Option<PathBuf> {
    let to = std::env::var_os(ROKA_TESTS_DID).filter(|_| !WRITES_NOTHING.load(Ordering::Relaxed));
    to.map(PathBuf::from)
}
pub(crate) fn is_kept() -> bool {
    folder().is_some()
}
pub(crate) fn so_far() -> Vec<String> {
    let written = WRITTEN.lock().unwrap();
    written.iter().flatten().cloned().collect()
}
pub(crate) fn again(lines: Vec<String>) {
    if let Some(folder) = folder() {
        write(&folder, lines);
    }
}

pub(crate) fn told(program: &Program, router: Router) -> Router {
    let Some(folder) = folder() else {
        return router;
    };
    let own = |name: &str| {
        let module = name.split_once('.').map_or(name, |(module, _)| module);
        program.server.own().contains(&module)
    };
    let operations = program.server.operations().zip(program.server.shared());
    let operations = operations.filter(|((_, _, action), _)| own(&action.name));
    let (mut names, mut there) = (HashMap::new(), Vec::new());
    for ((method, path, action), once) in operations {
        let once = once.unwrap_or_default();
        there.push(format!("there {} {method} {path} {once}", action.name));
        let at = (method.to_owned(), path.to_owned());
        names.insert(at, action.name.to_string());
    }
    write(&folder, there);
    let (names, folder) = (Arc::new(names), Arc::new(folder));
    router.layer(from_fn(move |request: Request, next: Next| {
        let path = request.extensions().get::<MatchedPath>();
        let at = path.map(|path| (request.method().to_string(), path.as_str().to_owned()));
        let name = at.and_then(|at| names.get(&at).cloned());
        let folder = folder.clone();
        async move {
            let answer = next.run(request).await;
            if let Some(name) = name.filter(|_| answer.status().is_success()) {
                write(&folder, [format!("did {name}")]);
            }
            answer
        }
    }))
}
