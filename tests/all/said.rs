//! What Roka refuses with stands in the guide: whoever calls it finds every code there.

use std::{collections::BTreeSet, fs, path::Path};

/// How a refusal is made, and which of its words is the code.
const REFUSALS: [(&str, usize); 6] = [
    ("refuse(", 0),
    ("check(", 1),
    ("Refusal::new(", 1),
    ("Refusal::not_allowed(", 0),
    ("Fault::new(", 1),
    ("not_yet(", 0),
];

/// The arguments of a call, from behind its opening bracket: split where a comma stands in none of theirs.
fn arguments(from: &str) -> Vec<String> {
    let (mut all, mut deep, mut quoted, mut last) = (vec![String::new()], 0, false, ' ');
    for c in from.chars() {
        match c {
            '"' if last != '\\' => quoted = !quoted,
            '(' | '[' | '{' if !quoted => deep += 1,
            ')' | ']' | '}' if !quoted && deep == 0 => break,
            ')' | ']' | '}' if !quoted => deep -= 1,
            ',' if !quoted && deep == 0 => {
                all.push(String::new());
                last = c;
                continue;
            }
            _ => {}
        }
        last = c;
        all.last_mut().unwrap().push(c);
    }
    all
}

fn sources(under: &Path, into: &mut Vec<String>) {
    for entry in fs::read_dir(under).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, into);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let text = fs::read_to_string(&path).unwrap();
            let own = text.split("#[cfg(test)]\nmod ").next().unwrap();
            into.push(own.to_owned());
        }
    }
}

/// Every call by which something is refused, with the word that is its code; or what a route says of itself.
fn codes_of(text: &str, call: &str, at: usize) -> Vec<String> {
    let found = text.match_indices(call).filter(|(found, _)| {
        // Not the end of another name, nor a comment.
        let before = &text[..*found];
        let line = before.rsplit('\n').next().unwrap();
        let named = before.ends_with(|c: char| c.is_alphanumeric() || c == '_');
        !named && !line.trim_start().starts_with("//")
    });
    let word = |(found, _): (usize, &str)| {
        let said = arguments(&text[found + call.len()..]);
        let code = said.get(at)?.trim();
        Some(code.strip_prefix('"')?.strip_suffix('"')?.to_owned())
    };
    found.filter_map(word).filter(|c| !c.is_empty()).collect()
}

/// The sources of Roka, and which codes they refuse with by these calls.
fn refused(by: &[(&str, usize)]) -> (Vec<String>, BTreeSet<String>) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut all = Vec::new();
    for one in fs::read_dir(root.join("crates")).unwrap() {
        sources(&one.unwrap().path().join("src"), &mut all);
    }
    let each = all.iter().flat_map(|text| {
        by.iter()
            .flat_map(move |(call, at)| codes_of(text, call, *at))
    });
    let codes = each.collect();
    (all, codes)
}

#[test]
fn every_code_is_in_the_guide() {
    let (_, mut codes) = refused(&REFUSALS);
    assert!(codes.len() > 100, "{codes:?}");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let guide = fs::read_to_string(root.join("guide/calling.md")).unwrap();
    codes.retain(|code| !guide.contains(&format!("`{code}`")));
    assert!(codes.is_empty(), "not in guide/calling.md: {codes:?}");
}

/// Refused with where there is no route that could say it.
const ELSEWHERE: [&str; 16] = [
    // tasks: what waits for a person says it
    "body_invalid",
    "event_unknown",
    "key_not_words",
    "mail_file_gone",
    "mail_invalid",
    "scratch_full",
    "source_unknown",
    // plain axum: signing in elsewhere sends the browser on with it, what others send is answered with it
    "login_over",
    "not_from_there",
    "not_known_here",
    "shows_nothing_anew",
    "sign_in_here_first",
    "tied_already",
    // before any route, or after its answer
    "method_not_allowed",
    "not_ready",
    "too_many_live",
];

/// A route that refuses with a code it does not say is found only where a test comes to it: at least one route says each.
#[test]
fn every_code_is_said_by_a_route() {
    let whole: Vec<_> = REFUSALS
        .into_iter()
        .filter(|(c, _)| *c != "Fault::new(" && *c != "Refusal::not_allowed(")
        .collect();
    let (all, mut codes) = refused(&whole);
    let mut said = BTreeSet::new();
    for text in &all {
        for begins in [".refuses(", "const GENERAL: &[&str] = ", "ING: &[&str] = "] {
            for (at, _) in text.match_indices(begins) {
                let list = text[at + begins.len()..].split(']').next().unwrap();
                let words = list.split('"').skip(1).step_by(2);
                said.extend(words.map(str::to_owned));
            }
        }
    }
    codes.retain(|code| !said.contains(code) && !ELSEWHERE.contains(&code.as_str()));
    assert!(codes.is_empty(), "said by no route: {codes:?}");
}
