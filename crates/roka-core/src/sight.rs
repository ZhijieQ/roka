use std::collections::{BTreeMap, HashMap};

use crate::{Caller, Context, Held, Reach, Scope};

const LONG: usize = 16;
const ALL: &str = "*";

impl Caller {
    /// The mark of what he may do and over what at this moment: how far each permission goes for him, what was shared with him by
    /// itself, and the same of each he stands in for. It becomes another when that does, whatever the reason; it does not when he is
    /// given what he has already, or when something of somebody else changes. It is made with the key of the system and with his
    /// account in it, and says nothing, not even whether two may do the same. No question to the database: all of it came with who
    /// he is.
    pub fn sight(&self, cx: &Context) -> String {
        let mut said = Vec::new();
        if let Some(account) = self.account {
            said.extend(account.uuid().as_bytes());
        }
        said.push(self.second_factor_missing.into());
        self.held.say(&mut said);
        let signed = cx.keys.sign("sight", &said);
        let mark = signed.rsplit('.').next().unwrap_or_default();
        mark.chars().take(LONG).collect()
    }
}

impl Held {
    /// Whether what he holds hangs on which places are within which: when they are moved, it is another.
    pub fn hangs_on_places(&self) -> bool {
        let below = |scope: &Scope| matches!(scope, Scope::Place { below: true, .. });
        let mut others = self.stands_for.iter();
        self.grants.iter().any(|grant| below(&grant.scope))
            || others.any(|one| one.held.hangs_on_places())
    }

    fn say(&self, into: &mut Vec<u8>) {
        let (reaches, each) = self.by_permission();
        let whole = reaches.get(ALL).copied();
        for (permission, nth) in reaches {
            if permission == ALL || Some(nth) != whole {
                text(into, permission);
                count(into, nth);
            }
        }
        text(into, "");
        each.iter().for_each(|reach| into.extend(reach));
        for (permission, which) in &self.shared {
            if self.lets(permission) {
                text(into, permission);
                text(into, which);
            }
        }
        text(into, "");
        for one in self.stands_for.iter() {
            into.extend(one.account.uuid().as_bytes());
            one.held.say(into);
        }
    }

    fn by_permission(&self) -> (BTreeMap<&str, usize>, Vec<Vec<u8>>) {
        let mut by: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (nth, grant) in self.grants.iter().enumerate() {
            let role = &grant.role;
            let mut gives = |name| by.entry(name).or_default().push(nth);
            match &self.only {
                None if role.all => gives(ALL),
                None => role.permissions.iter().for_each(|one| gives(one)),
                Some(only) => only
                    .iter()
                    .filter(|one| role.all || role.permissions.contains(*one))
                    .for_each(|one| gives(one)),
            }
        }
        let (mut found, mut each) = (HashMap::new(), Vec::<Vec<u8>>::new());
        let mut reaches = BTreeMap::new();
        for (name, grants) in by {
            let nth = *found.entry(grants).or_insert_with(|| {
                let reach = written(&self.reach(name));
                each.iter()
                    .position(|one| *one == reach)
                    .unwrap_or_else(|| {
                        each.push(reach);
                        each.len() - 1
                    })
            });
            reaches.insert(name, nth);
        }
        (reaches, each)
    }
}

fn written(reach: &Reach) -> Vec<u8> {
    let mut said = vec![reach.everything.into()];
    if !reach.everything {
        said.push(reach.own.into());
        let kinds: BTreeMap<_, _> = reach.places.iter().collect();
        count(&mut said, kinds.len());
        for (kind, ids) in kinds {
            text(&mut said, kind);
            count(&mut said, ids.len());
            ids.iter().for_each(|id| said.extend(id.as_bytes()));
        }
    }
    said
}

fn count(into: &mut Vec<u8>, many: usize) {
    into.extend(many.to_be_bytes());
}
fn text(into: &mut Vec<u8>, said: &str) {
    count(into, said.len());
    into.extend(said.as_bytes());
}
