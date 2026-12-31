use std::collections::{BTreeMap, BTreeSet};

use anyhow::ensure;
use roka_core::{HeldIn, Permission, Places, Round};
use roka_permissions::{ADMINISTRATOR, Offered};
use roka_tasks::{Deadlines, Queue};
use roka_web::{Brought, Shareable};
use serde_json::Value as Json;

use crate::{
    adjust::{MANAGE_SETTINGS, Registered},
    indexes::Wanted,
};

#[derive(Default)]
pub(crate) struct Gathered {
    pub places: Places,
    pub kinds: roka_core::Kinds,
    /// What the lists need an index for.
    pub indexes: Vec<Wanted>,
    pub glances: Vec<roka_web::Glance>,
    pub settings: Vec<Registered>,
    pub checks: Vec<(&'static str, roka_web::Check)>,
    /// Each with its module.
    pub lookouts: Vec<(&'static str, roka_web::Lookout)>,
    pub personal: Vec<roka_web::Personal>,
    pub meetings: roka_core::Meetings,
    /// SQL that gives the zone of the place an account belongs to.
    pub zone_by: Option<&'static str>,
    pub seats_by: Option<&'static str>,
    pub clocks: roka_core::Clocks,
    pub queue: Queue,
    pub deadlines: Deadlines,
    pub permissions: Vec<Permission>,
    pub roles: Vec<Offered>,
    pub shareable: Vec<Shareable>,
    pub rounds: Vec<Round>,
    pub notices: roka_notices::Kinds,
    pub reminders: roka_notices::Reminders,
    pub topics: roka_core::Topics,
}

fn told(one: &roka_core::Permission) -> String {
    match one.places {
        roka_core::HeldIn::None => one.title.to_owned(),
        roka_core::HeldIn::Any => format!("{} (in any place)", one.title),
        roka_core::HeldIn::These(kinds) => {
            let kinds: Vec<_> = kinds.iter().map(|kind| kind.name).collect();
            format!("{} (in a {})", one.title, kinds.join(", "))
        }
    }
}

#[derive(Default)]
struct Names(BTreeMap<(&'static str, &'static str), (String, &'static str)>);

impl Names {
    fn take(
        &mut self,
        sort: &'static str,
        name: &'static str,
        what: &str,
        module: &'static str,
    ) -> Option<String> {
        let (there, whose) = self
            .0
            .entry((sort, name))
            .or_insert_with(|| (what.to_owned(), module));
        (there != what).then(|| {
            format!("the {sort} {name} is there twice: {there} in the module {whose}, and {what} in the module {module}")
        })
    }
}

impl Gathered {
    /// Takes out of the modules all but their routes. `defaults` and `usual` are what the system says of notices and settings where
    /// nobody chose: they have to be of ones there are.
    pub fn of(
        modules: &mut [Brought],
        defaults: &roka_notices::Defaults,
        usual: &[(&'static str, Json, bool)],
    ) -> anyhow::Result<Self> {
        let mut all = Self::default();
        let mut wrong = Vec::new();
        all.kinds.add_along(roka_permissions::GO_ALONG);
        all.kinds.add_along(roka_tasks::GO_ALONG);
        for waits in roka_tasks::KEEPS_HOT
            .into_iter()
            .chain([roka_notices::KEEPS_HOT])
        {
            all.kinds.add_keeps_hot(waits);
        }
        #[cfg(feature = "files")]
        {
            all.kinds.add_along(roka_files::GO_ALONG);
            all.kinds.set_belonging(roka_files::belonging());
        }
        #[cfg(feature = "mail")]
        wrong.extend(all.queue.add::<roka_mail::Mail>().err());
        #[cfg(feature = "streams")]
        wrong.extend(roka_streams::tasks(&mut all.queue).err());
        let mut names = Names::default();
        let mut whose_role = BTreeMap::from([(ADMINISTRATOR.name, "permissions")]);
        for module in modules.iter_mut() {
            all.take(module, &mut names, &mut whose_role, &mut wrong);
        }
        for module in modules.iter_mut() {
            all.put_into_roles(module, &mut wrong);
        }
        let in_roles = all.roles.iter().flat_map(|r| &r.permissions);
        for one in all.permissions.iter().chain(in_roles) {
            let HeldIn::These(kinds) = one.places else {
                continue;
            };
            for kind in kinds.iter().filter(|kind| !all.places.knows(kind.name)) {
                wrong.push(format!(
                    "{} can be held in a {}, which is no kind of place here",
                    one.name, kind.name
                ));
            }
        }
        for kind in all.clocks.0.keys().filter(|kind| !all.places.knows(kind)) {
            wrong.push(format!(
                "it is said by which clock a {kind} goes, which is no kind of place here"
            ));
        }
        wrong.extend(all.meetings.wrong());
        for one in all.kinds.whenever() {
            let said = one.wrong(&all.kinds);
            wrong.extend(said.map(|said| format!("whenever {}: {said}", one.name())));
        }
        for (name, kind) in all.deadlines.kinds() {
            if all.kinds.get(kind).is_none() {
                wrong.push(format!(
                    "the deadline {name} is over a {kind}, which is no kind of record known here (Module::resource)"
                ));
            }
        }
        wrong.extend(all.kinds.wrong_with());
        for one in all.kinds.warm() {
            if !all
                .settings
                .iter()
                .any(|s| s.setting.name() == one.days.name)
            {
                wrong.push(format!(
                    "{} is put aside by the setting {}, which no module has: Module::setting",
                    one.kind, one.days.name
                ));
            }
            if let Some(with) = all.kinds.all_with().find(|with| with.kind == one.kind) {
                wrong.push(format!(
                    "{} is put aside with {}, and not by itself",
                    one.kind, with.of
                ));
            }
        }
        for one in all.kinds.cold() {
            let its = |s: &&Registered| s.setting.name() == one.days.name;
            if !all.settings.iter().any(|s| its(&s)) {
                wrong.push(format!(
                    "{} is pressed by the setting {}, which no module has: Module::setting",
                    one.kind, one.days.name
                ));
            }
        }
        wrong.extend(all.kinds.wrong_cold());
        for field in all.kinds.no_files() {
            wrong.push(format!(
                "{field}: `types` and `elsewhere` are said of the id of a file, which this is not"
            ));
        }
        for one in &all.reminders.0 {
            let unknown = all.kinds.get(one.kind).is_none().then(|| {
                format!(
                    "it is about a {}, which is no kind of record known here (Module::resource)",
                    one.kind
                )
            });
            let set = one.settings.iter();
            let unset = set
                .clone()
                .find(|name| !all.settings.iter().any(|s| s.setting.name() == **name));
            let unset = unset.map(|name| {
                format!("it goes by the setting {name}, which no module has: Module::setting")
            });
            let said = one.wrong.clone().or(unknown).or(unset);
            wrong.extend(said.map(|said| format!("the reminder {}: {said}", one.name)));
            if !all.notices.0.insert(one.name) {
                wrong.push(format!(
                    "{} is there twice, as a reminder and as a sort of notice or another reminder",
                    one.name
                ));
            }
        }
        let told: BTreeSet<_> = defaults.ways.keys().chain(defaults.quiet.keys()).collect();
        for kind in told
            .into_iter()
            .filter(|kind| !all.notices.0.contains(*kind))
        {
            wrong.push(format!(
                "notices of {kind} have something by default, and no module sends them: Module::notices"
            ));
        }
        for (kind, _) in defaults.quiet.iter().filter(|(_, (from, to))| from == to) {
            wrong.push(format!(
                "the quiet hours of notices of {kind} begin where they end"
            ));
        }
        for (name, value, fits) in usual {
            if !all.settings.iter().any(|s| s.setting.name() == *name) {
                wrong.push(format!(
                    "the system says what {name} is where nobody set it, and no module has such a setting"
                ));
            } else if !fits {
                wrong.push(format!(
                    "the system says {name} is {value} where nobody set it, which it may not be"
                ));
            }
        }
        ensure!(wrong.is_empty(), "{}", wrong.join("\n"));
        Ok(all)
    }

    fn put_into_roles(&mut self, module: &mut Brought, wrong: &mut Vec<String>) {
        for (name, its) in module.in_roles.drain(..) {
            let Some(role) = self.roles.iter_mut().find(|role| role.name == name) else {
                wrong.push(format!(
                    "the module {} puts something into the role {name}, which no module brings: Module::role",
                    module.name
                ));
                continue;
            };
            for one in its {
                if !role.permissions.iter().any(|there| there.name == one.name) {
                    role.permissions.push(*one);
                }
            }
        }
    }

    fn take(
        &mut self,
        module: &mut Brought,
        names: &mut Names,
        whose_role: &mut BTreeMap<&'static str, &'static str>,
        wrong: &mut Vec<String>,
    ) {
        let at_routes = module.routes.iter().filter_map(roka_web::Route::permission);
        let of_glances = module.glances.iter().filter_map(|one| match one.access() {
            roka_core::Access::Needs(permission) => Some(permission),
            roka_core::Access::Public | roka_core::Access::SignedIn => None,
        });
        let all = module.permissions.drain(..).chain(at_routes);
        let permissions: Vec<_> = all.chain(of_glances).collect();
        let in_roles = module.roles.iter().map(|r| r.permissions);
        let in_roles = in_roles.chain(module.in_roles.iter().map(|(_, all)| *all));
        for one in permissions.iter().chain(in_roles.flatten()) {
            wrong.extend(names.take("permission", one.name, &told(one), module.name));
        }
        self.permissions.extend(permissions);
        for role in &module.roles {
            if let Some(whose) = whose_role.insert(role.name, module.name) {
                wrong.push(format!(
                    "the role {} is there twice: in the module {whose} and in the module {}",
                    role.name, module.name
                ));
            }
        }
        self.roles.extend(module.roles.drain(..).map(Offered::from));
        for route in &module.routes {
            let needs = route.needs().iter().map(|(table, needs)| Wanted {
                table,
                needs: needs.clone(),
                whose: route.at(),
            });
            self.indexes.extend(needs);
        }
        for glance in module.glances.drain(..) {
            if self.glances.iter().any(|one| one.name() == glance.name()) {
                wrong.push(format!("the glance {} is there twice", glance.name()));
            }
            let needs = glance.needs().iter().map(|(table, needs)| Wanted {
                table,
                needs: needs.clone(),
                whose: format!("the glance {}", glance.name()),
            });
            self.indexes.extend(needs);
            self.glances.push(glance);
        }
        for kind in module.kinds.drain(..) {
            wrong.extend(names.take("resource", kind.name, kind.type_name, module.name));
            self.kinds.add(kind);
        }
        for one in module.called_as.drain(..) {
            if let Some(first) = self.kinds.add_called_as(one) {
                wrong.push(format!(
                    "a {} is called what a {first} is, and by {} what a {} is: say one of them (Module::called_as)",
                    one.one, module.name, one.other
                ));
            }
        }
        for one in module.with.drain(..) {
            self.kinds.add_with(one);
        }
        for one in module.along.drain(..) {
            self.kinds.add_along(one);
        }
        for part in module.parts.drain(..) {
            if !part.personal.is_empty() && !part.about {
                wrong.push(format!(
                    "{} has personal fields, and {} says of nobody whom it is about (Resource::subject)",
                    part.table, part.of
                ));
            }
            self.kinds.add_part(part);
        }
        for (place, tree) in module.places.drain(..) {
            wrong.extend(self.places.add(place, tree).err());
        }
        for add in module.tasks.drain(..) {
            wrong.extend(add(&mut self.queue).err());
        }
        for add in module.deadlines.drain(..) {
            wrong.extend(add(&mut self.deadlines, &mut self.queue).err());
        }
        for one in module.whenever.drain(..) {
            if self
                .kinds
                .whenever()
                .iter()
                .any(|it| it.name() == one.name())
            {
                wrong.push(format!("whenever {} is there twice", one.name()));
            }
            let searched = one.searched().iter().map(|(table, column)| Wanted {
                table,
                needs: roka_core::Needs::Column((*column).to_owned()),
                whose: format!("whenever {}", one.name()),
            });
            self.indexes.extend(searched);
            self.kinds.add_whenever(one);
        }
        for one in module.reminders.drain(..) {
            let needs = one.needs.iter().map(|(table, needs)| Wanted {
                table,
                needs: needs.clone(),
                whose: format!("the reminder {}", one.name),
            });
            self.indexes.extend(needs);
            self.reminders.0.push(one);
        }
        for setting in module.settings.drain(..) {
            if self
                .settings
                .iter()
                .any(|s| s.setting.name() == setting.name())
            {
                wrong.push(format!("the setting {} is there twice", setting.name()));
            }
            if let Some(group) = setting.group() {
                wrong.extend(names.take("group of settings", group.name, group.title, module.name));
            }
            self.settings.push(Registered {
                setting,
                module: module.name,
                by: setting
                    .changed_by()
                    .or(module.settings_by)
                    .unwrap_or(MANAGE_SETTINGS),
            });
        }
        for one in module.warm.drain(..) {
            if self.kinds.warm().any(|other| other.kind == one.kind) {
                wrong.push(format!("it is said twice when {} is put aside", one.kind));
            }
            if !one.days.for_all {
                wrong.push(format!(
                    "the setting {} says when records are put aside, everywhere the same: .for_all()",
                    one.days.name
                ));
            }
            if !one.only_added {
                self.indexes.push(Wanted {
                    table: one.table,
                    needs: roka_core::Needs::Column(one.moment.to_owned()),
                    whose: format!("when {} is put aside", one.kind),
                });
            }
            self.kinds.add_warm(one);
        }
        for one in module.cold.drain(..) {
            if !one.days.for_all {
                wrong.push(format!(
                    "the setting {} says when records are pressed, everywhere the same: .for_all()",
                    one.days.name
                ));
            }
            self.kinds.add_cold(one);
        }
        for one in module.pressed.drain(..) {
            self.kinds.add_pressed(one);
        }
        if let Some(sql) = module.zone_by
            && self.zone_by.replace(sql).is_some()
        {
            wrong.push("two modules say by which clock people are told moments".to_owned());
        }
        if let Some(sql) = module.seats_by
            && self.seats_by.replace(sql).is_some()
        {
            wrong.push("two modules say what those are called who are made up".to_owned());
        }
        for (place, sql) in module.place_zones.drain(..) {
            if self.clocks.0.insert(place.name, sql).is_some() {
                wrong.push(format!(
                    "it is said twice by which clock a {} goes",
                    place.name
                ));
            }
        }
        self.kinds.add_heard(module.heard_refuses.drain(..));
        let meets = std::mem::take(&mut module.meets);
        self.meetings.add(module.name, meets);
        self.shareable.append(&mut module.shareable);
        self.rounds.append(&mut module.rounds);
        self.checks.append(&mut module.checks);
        self.permissions
            .extend(module.lookouts.iter().filter_map(|one| one.told_to));
        let name = module.name;
        let lookouts = module.lookouts.drain(..);
        self.lookouts.extend(lookouts.map(|one| (name, one)));
        self.personal.append(&mut module.personal);
        self.notices.0.extend(module.notices.drain(..));
        self.topics.0.extend(module.topics.drain(..));
    }
}
