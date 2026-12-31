use roka_core::{Access, When};
use roka_tasks::Queue;
use serde_json::{Value, json};

use crate::{Program, adjust, partners::Partners};

impl Program {
    /// All that its modules and Roka's put in, as JSON: `operations` (name, method, path, and `access`: `public`, `signed_in` or
    /// the name of a permission), `glances`, `permissions`, `roles`, `records` with their fields, `settings`, `notices`, `rounds`, `tasks`,
    /// `partners` and `meets` (what modules tell each other and who hears it, what they ask and who answers). The interface in full, with what is sent and answered, is what `openapi` writes.
    pub fn parts(&self) -> anyhow::Result<Value> {
        let shared = |wrong: roka_core::Error| wrong.into_anyhow();
        let who = |access: Access| match access {
            Access::Public => "public",
            Access::SignedIn => "signed_in",
            Access::Needs(permission) => permission.name,
        };
        let glances = self.glances.iter();
        let glances = glances.map(|(name, access)| json!({"name": name, "access": who(*access)}));
        let operations: Vec<_> = self
            .server
            .operations()
            .map(|(method, path, action)| {
                let access = who(action.access);
                json!({"name": action.name, "method": method, "path": path, "access": access})
            })
            .collect();
        let permissions: Vec<_> = self
            .permissions
            .known()
            .filter_map(|name| self.permissions.find(name))
            .map(|p| json!({"name": p.name, "title": p.title}))
            .collect();
        let roles: Vec<_> = self
            .permissions
            .offered()
            .map(|role| {
                let all: Vec<_> = role.permissions.iter().map(|p| p.name).collect();
                json!({"name": role.name, "title": role.title, "permissions": all, "everything": role.name == roka_permissions::ADMINISTRATOR.name})
            })
            .collect();
        let records: Vec<_> = self
            .cx
            .kinds
            .all()
            .map(|kind| json!({"name": kind.name, "table": kind.table, "fields": (kind.fields)(), "personal": kind.personal, "seen_by": (kind.seen_by)(), "history_by": (kind.history_by)()}))
            .collect();
        let notices = self
            .cx
            .shared::<roka_notices::Kinds>()
            .map_err(shared)?
            .0
            .clone();
        let rounds: Vec<_> = self
            .rounds
            .all
            .iter()
            .map(|r| json!({"name": r.name, "when": when(r.when)}))
            .collect();
        let queue = self.cx.shared::<Queue>().map_err(shared)?;
        let partners = self.cx.shared::<Partners>().map_err(shared)?;
        Ok(json!({
            "name": self.name,
            "version": self.version,
            "operations": operations,
            "glances": glances.collect::<Vec<_>>(),
            "permissions": permissions,
            "roles": roles,
            "records": records,
            "settings": self.settings_there()?,
            "notices": notices,
            "rounds": rounds,
            "tasks": queue.names(),
            "partners": partners.names().collect::<Vec<_>>(),
            "meets": self.cx.shared::<roka_core::Meetings>().map_err(shared)?.described(),
        }))
    }

    /// Which technique each reminder is worked by and by what of its rules it was chosen, as JSON: `asks`, how it is found whose it is
    /// (`reminders.together`, `reminders.alone`), `again`, what is looked at again once something has changed (`reminders.changed`,
    /// `reminders.turned`, `reminders.whole`; none where each looks for himself), and what they were chosen by. It asks the database,
    /// which [`Program::parts`] does not.
    pub async fn chosen(&self) -> anyhow::Result<Value> {
        let shared = |wrong: roka_core::Error| wrong.into_anyhow();
        let all = self.cx.shared::<roka_notices::Reminders>();
        all.map_err(shared)?.chosen(&self.cx).await.map_err(shared)
    }

    pub(crate) fn settings_there(&self) -> anyhow::Result<Value> {
        let shared = |wrong: roka_core::Error| wrong.into_anyhow();
        let known = self.cx.shared::<adjust::Known>().map_err(shared)?;
        let ours = self.cx.shared::<roka_core::Usual>().map_err(shared)?;
        let mut all = Vec::new();
        for one in &known.0 {
            let mut told = serde_json::to_value(one.told(&ours))?;
            told.as_object_mut().map(|fields| fields.remove("set"));
            all.push(told);
        }
        Ok(Value::Array(all))
    }
}

fn when(when: When) -> String {
    match when {
        When::Every(time) => format!("every {time:?}"),
        When::Daily(time) => format!("every day at {time}"),
        When::WorkingDays(time) => format!("every working day at {time}"),
        When::Weekly(day, time) => format!("every {day:?} at {time}"),
        When::Monthly(day, time) => format!("on day {day} of each month at {time}"),
    }
}
