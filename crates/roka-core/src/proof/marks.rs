use std::{fmt::Write as _, net::IpAddr};

use jiff::Timestamp;
use roka_guard::{ProofKey, chance};
use serde_json::{Map, Value as Json};
use uuid::Uuid;

use crate::Record;

const SALT: usize = 16;
const PRINT: usize = 32;

pub(crate) const COLUMNS: &str = "id, at, action, outcome, codes, account_id, way, key_id, cause, kind, record_id, op, changes, detail, address, agent, trace, acting_id, credential, grants, personal_of, personal, mark, prints, salt_whence, salt_changes";

#[derive(Clone, Debug, Record)]
pub(crate) struct Line {
    pub id: Uuid,
    pub at: Timestamp,
    pub action: String,
    pub outcome: String,
    pub codes: Vec<String>,
    pub account_id: Option<Uuid>,
    pub way: String,
    pub key_id: Option<Uuid>,
    pub cause: String,
    pub kind: Option<String>,
    pub record_id: Option<Uuid>,
    pub op: Option<String>,
    pub changes: Option<Json>,
    pub detail: Option<Json>,
    pub address: Option<IpAddr>,
    pub agent: String,
    pub trace: Option<Uuid>,
    pub acting_id: Option<Uuid>,
    pub credential: Option<String>,
    pub grants: Vec<Uuid>,
    pub personal_of: Option<Uuid>,
    pub personal: Option<Vec<String>>,
    pub mark: Option<Vec<u8>>,
    pub prints: Option<Vec<u8>>,
    pub salt_whence: Option<Vec<u8>>,
    pub salt_changes: Option<Vec<u8>>,
}

pub(crate) struct Said<'a> {
    pub id: Uuid,
    pub at: Timestamp,
    pub action: &'a str,
    pub outcome: &'a str,
    pub codes: &'a [String],
    pub account_id: Option<Uuid>,
    pub way: &'a str,
    pub key_id: Option<Uuid>,
    pub cause: &'a str,
    pub kind: Option<&'a str>,
    pub record_id: Option<Uuid>,
    pub op: Option<&'a str>,
    pub changes: Option<&'a Json>,
    pub detail: Option<&'a Json>,
    pub address: Option<IpAddr>,
    pub agent: &'a str,
    pub trace: Option<Uuid>,
    pub acting_id: Option<Uuid>,
    pub credential: Option<&'a str>,
    pub grants: &'a [Uuid],
    pub personal_of: Option<Uuid>,
    pub personal: Option<&'a [String]>,
}

#[derive(Debug)]
pub(crate) struct Marked {
    pub mark: Vec<u8>,
    pub prints: Vec<u8>,
    pub salt_whence: Vec<u8>,
    pub salt_changes: Option<Vec<u8>>,
}

pub(crate) struct ChainKey {
    pub nth: i32,
    pub key: ProofKey,
}

impl ChainKey {
    pub(crate) fn sign(&self, what: &str, said: &[u8]) -> Vec<u8> {
        let signed = self.key.sign([what.as_bytes(), b"|", said]);
        [self.nth.to_be_bytes().as_slice(), &signed].concat()
    }
}

pub(crate) fn key_of(mark: &[u8]) -> Option<i32> {
    let (nth, rest) = mark.split_first_chunk::<4>()?;
    (rest.len() == PRINT).then(|| i32::from_be_bytes(*nth))
}

#[derive(Default)]
struct Parts(Vec<u8>);

impl Parts {
    fn part(&mut self, bytes: Option<&[u8]>) -> &mut Self {
        match bytes {
            None => self.0.push(0),
            Some(bytes) => {
                self.0.push(1);
                self.0.extend((bytes.len() as u64).to_be_bytes());
                self.0.extend(bytes);
            }
        }
        self
    }
    fn text(&mut self, text: &str) -> &mut Self {
        self.part(Some(text.as_bytes()))
    }
    fn id(&mut self, id: Option<Uuid>) -> &mut Self {
        self.part(id.as_ref().map(|id| id.as_bytes().as_slice()))
    }
    fn count(&mut self, n: usize) -> &mut Self {
        self.0.extend((n as u64).to_be_bytes());
        self
    }
    fn json(&mut self, json: Option<&Json>) -> &mut Self {
        let json = json.map(|json| {
            let mut out = String::new();
            canonical(json, &mut out);
            out
        });
        self.part(json.as_deref().map(str::as_bytes))
    }
}

pub(crate) fn canonical(json: &Json, out: &mut String) {
    match json {
        Json::Null | Json::Bool(_) | Json::String(_) => _ = write!(out, "{json}"),
        Json::Number(n) => match (n.as_i64(), n.as_u64(), n.as_f64()) {
            (Some(n), _, _) => _ = write!(out, "{n}"),
            (_, Some(n), _) => _ = write!(out, "{n}"),
            (_, _, Some(0.0)) => out.push('0'),
            (_, _, n) => _ = write!(out, "{}", n.unwrap_or_default()),
        },
        Json::Array(all) => {
            out.push('[');
            for one in all {
                canonical(one, out);
                out.push(',');
            }
            out.push(']');
        }
        Json::Object(all) => object(all.iter().collect(), out),
    }
}

fn object(mut all: Vec<(&String, &Json)>, out: &mut String) {
    all.sort_by_key(|(name, _)| *name);
    out.push('{');
    for (name, one) in all {
        _ = write!(out, "{}:", Json::String(name.clone()));
        canonical(one, out);
        out.push(',');
    }
    out.push('}');
}

impl Said<'_> {
    fn whence(&self, key: &ChainKey, salt: &[u8]) -> [u8; PRINT] {
        let address = self.address.map(|ip| ip.to_canonical().to_string());
        let mut parts = Parts::default();
        parts
            .text("whence")
            .part(Some(salt))
            .part(address.as_deref().map(str::as_bytes))
            .text(self.agent)
            .json(self.detail);
        key.key.sign([parts.0.as_slice()])
    }

    fn is_personal(&self, name: &str) -> bool {
        self.personal
            .is_some_and(|all| all.iter().any(|one| one == name))
    }

    fn changes_of(&self, personal: bool) -> Option<Json> {
        let Some(Json::Object(all)) = self.changes else {
            return self.changes.filter(|_| !personal).cloned();
        };
        let mine = all
            .iter()
            .filter(|(name, _)| self.is_personal(name) == personal);
        let mine: Map<_, _> = mine.map(|(k, v)| (k.clone(), v.clone())).collect();
        Some(Json::Object(mine))
    }

    fn own(&self, key: &ChainKey, salt: &[u8]) -> [u8; PRINT] {
        let mut parts = Parts::default();
        parts
            .text("changes")
            .part(Some(salt))
            .id(self.personal_of)
            .json(self.changes_of(true).as_ref());
        for name in self.personal.unwrap_or_default() {
            parts.text(name);
        }
        key.key.sign([parts.0.as_slice()])
    }

    fn mark(&self, key: &ChainKey, prints: &[u8]) -> Vec<u8> {
        let mut parts = Parts::default();
        parts
            .id(Some(self.id))
            .count(usize::try_from(self.at.as_microsecond()).unwrap_or_default())
            .text(self.action)
            .text(self.outcome)
            .count(self.codes.len());
        for code in self.codes {
            parts.text(code);
        }
        let rest = match self.personal {
            Some(_) => self.changes_of(false),
            None => self.changes.cloned(),
        };
        parts
            .id(self.account_id)
            .text(self.way)
            .id(self.key_id)
            .text(self.cause)
            .part(self.kind.map(str::as_bytes))
            .id(self.record_id)
            .part(self.op.map(str::as_bytes))
            .json(rest.as_ref())
            .id(self.trace)
            .id(self.acting_id)
            .part(self.credential.map(str::as_bytes))
            .count(self.grants.len());
        for grant in self.grants {
            parts.id(Some(*grant));
        }
        parts.part(Some(prints));
        key.sign("row", &parts.0)
    }

    pub(crate) fn marked(&self, key: &ChainKey) -> Option<Marked> {
        let salt_whence = chance::<SALT>()?.to_vec();
        let mut prints = self.whence(key, &salt_whence).to_vec();
        let salt_changes = match self.personal_of {
            None => None,
            Some(_) => {
                let salt = chance::<SALT>()?.to_vec();
                prints.extend(self.own(key, &salt));
                Some(salt)
            }
        };
        Some(Marked {
            mark: self.mark(key, &prints),
            prints,
            salt_whence,
            salt_changes,
        })
    }
}

impl Line {
    fn said(&self) -> Said<'_> {
        Said {
            id: self.id,
            at: self.at,
            action: &self.action,
            outcome: &self.outcome,
            codes: &self.codes,
            account_id: self.account_id,
            way: &self.way,
            key_id: self.key_id,
            cause: &self.cause,
            kind: self.kind.as_deref(),
            record_id: self.record_id,
            op: self.op.as_deref(),
            changes: self.changes.as_ref(),
            detail: self.detail.as_ref(),
            address: self.address,
            agent: &self.agent,
            trace: self.trace,
            acting_id: self.acting_id,
            credential: self.credential.as_deref(),
            grants: &self.grants,
            personal_of: self.personal_of,
            personal: self.personal.as_deref(),
        }
    }

    pub(crate) fn is_as_written(&self, key: &ChainKey, erased: impl Fn(Uuid) -> bool) -> bool {
        let (said, Some(mark), Some(prints)) = (self.said(), &self.mark, &self.prints) else {
            return false;
        };
        let whence = match &self.salt_whence {
            Some(salt) => prints.starts_with(&said.whence(key, salt)),
            None => {
                self.address.is_none()
                    && self.agent.is_empty()
                    && self.detail.is_none()
                    && self.account_id.is_some_and(erased)
            }
        };
        let own = prints.get(PRINT..).unwrap_or_default();
        let own = match (&self.salt_changes, own.is_empty()) {
            (Some(salt), false) => own == said.own(key, salt),
            (None, _) => self.personal_of.is_none() && self.personal.is_none(),
            (Some(_), true) => false,
        };
        whence && own && *mark == said.mark(key, prints)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line() -> Line {
        Line {
            id: Uuid::from_u128(1),
            at: Timestamp::from_microsecond(1_798_000_000_123_456).unwrap(),
            action: "orders.edit".to_owned(),
            outcome: "done".to_owned(),
            codes: Vec::new(),
            account_id: Some(Uuid::from_u128(2)),
            way: "person".to_owned(),
            key_id: None,
            cause: String::new(),
            kind: Some("order".to_owned()),
            record_id: Some(Uuid::from_u128(3)),
            op: Some("update".to_owned()),
            changes: Some(serde_json::json!({"phone": ["1", "2"], "total": [1.0, 2.5]})),
            detail: Some(serde_json::json!({"why": "asked"})),
            address: Some(IpAddr::from([10, 0, 0, 1])),
            agent: "a browser".to_owned(),
            trace: None,
            acting_id: None,
            credential: Some("session".to_owned()),
            grants: vec![Uuid::from_u128(4)],
            personal_of: Some(Uuid::from_u128(5)),
            personal: Some(vec!["phone".to_owned()]),
            mark: None,
            prints: None,
            salt_whence: None,
            salt_changes: None,
        }
    }

    fn proved(key: &ChainKey) -> Line {
        let mut it = line();
        let marked = it.said().marked(key).unwrap();
        it.mark = Some(marked.mark);
        it.prints = Some(marked.prints);
        it.salt_whence = Some(marked.salt_whence);
        it.salt_changes = marked.salt_changes;
        it
    }

    #[test]
    fn a_line_agrees_until_it_is_altered_and_also_once_what_is_personal_is_gone() {
        let key = ChainKey {
            nth: 1,
            key: ProofKey::of(&[7; 32]),
        };
        let nobody = |_| false;
        let it = proved(&key);
        assert!(it.is_as_written(&key, nobody));

        let alters: [fn(&mut Line); 5] = [
            |l| l.outcome = "refused".to_owned(),
            |l| l.agent = "another".to_owned(),
            |l| l.changes = Some(serde_json::json!({"phone": ["1", "3"], "total": [1.0, 2.5]})),
            |l| l.changes = Some(serde_json::json!({"phone": ["1", "2"], "total": [1.0, 3]})),
            |l| l.personal_of = Some(Uuid::from_u128(6)),
        ];
        for alter in alters {
            let mut it = it.clone();
            alter(&mut it);
            assert!(!it.is_as_written(&key, nobody), "{it:?}");
        }

        let mut gone = it;
        gone.changes = Some(serde_json::json!({"total": [1, 2.5]}));
        (gone.personal, gone.personal_of, gone.salt_changes) = (None, None, None);
        assert!(gone.is_as_written(&key, nobody));
        (gone.address, gone.detail, gone.salt_whence) = (None, None, None);
        gone.agent.clear();
        assert!(!gone.is_as_written(&key, nobody));
        assert!(gone.is_as_written(&key, |id| id == Uuid::from_u128(2)));
    }
}
