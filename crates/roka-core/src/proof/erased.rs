use serde_json::{Value as Json, json};
use uuid::Uuid;

use super::{
    check::Known,
    key_in_use, keys,
    marks::{COLUMNS, Erased, Line},
};
use crate::{Result, Tx, cold::His};

fn these(fields: &[String]) -> String {
    let each: Vec<String> = fields
        .iter()
        .map(|field| format!("'{}'", field.replace('\'', "''")))
        .collect();
    format!("ARRAY[{}]::text[]", each.join(", "))
}

fn without(these: &str) -> [(&'static str, String); 4] {
    [
        ("changes", format!("changes - {these}")),
        (
            "personal",
            format!(
                "CASE WHEN personal IS NOT NULL THEN ARRAY(SELECT u FROM unnest(personal) u WHERE u <> ALL ({these})) END"
            ),
        ),
        ("salt_rest", "NULL".to_owned()),
        ("salt_changes", "NULL".to_owned()),
    ]
}

impl Tx {
    pub(crate) async fn erases_in_audit(
        &self,
        kind: &'static str,
        id: Uuid,
        fields: &[String],
    ) -> Result<()> {
        self.undo_rows("audit", id).await?;
        let sql = format!(
            "SELECT {COLUMNS} FROM roka.audit a WHERE a.kind = $1 AND a.record_id = $2 AND a.changes ?| $3 AND a.mark IS NOT NULL"
        );
        let lines: Vec<Line> = self.all_of(&sql, &[&kind, &id, &fields]).await?;
        let mut notes = Vec::new();
        if !lines.is_empty() {
            let key = key_in_use(self).await?;
            let keys = keys(self).await?;
            let known = Known::of(self, &lines).await?;
            for mut line in lines {
                if !known.is_right(&line, &keys) {
                    continue;
                }
                let before = known.erased(line.id);
                let mut gone: Vec<String> = before.map(|b| b.fields.clone()).unwrap_or_default();
                gone.extend(fields.iter().cloned());
                gone.sort();
                gone.dedup();
                if let Some(all) = line.changes.as_mut().and_then(Json::as_object_mut) {
                    all.retain(|field, _| !fields.contains(field));
                }
                if let Some(personal) = &mut line.personal {
                    personal.retain(|field| !fields.contains(field));
                }
                let left = line.said().of_changes(&key);
                let left = left.ok_or_else(|| anyhow::anyhow!("no chance is to be had"))?;
                let mut note = Erased {
                    id: line.id,
                    at: self.now(),
                    action: self.action().to_owned(),
                    account_id: self.caller().account.map(crate::Id::uuid),
                    fields: gone,
                    prints: left.prints,
                    salt_rest: left.salt_rest,
                    salt_own: left.salt_own,
                    signed: Vec::new(),
                };
                note.sign(&key, line.mark.as_deref().unwrap_or_default());
                notes.push(said(&note, line.personal_of));
            }
        }
        let sql = "SELECT roka.erase_in_audit($1, $2, $3, $4, $5, $6)";
        let with: crate::tx::Asking<'_> = &[
            &kind,
            &id,
            &fields,
            &self.now(),
            &self.action(),
            &Json::from(notes),
        ];
        self.rows_as_they_are(sql, with).await?;
        let these = these(fields);
        let sets = without(&these).map(|(column, is)| (column.to_owned(), is));
        let his = His {
            table: "roka.audit".to_owned(),
            is: format!("record_id = $1 AND kind = '{kind}' AND changes ?| {these}"),
            sets: Some(sets.into()),
            of_record: true,
            ..His::default()
        };
        self.forgets_in_blocks(&his, id).await
    }
}

fn said(note: &Erased, own_of: Option<Uuid>) -> Json {
    let bytes = |it: &[u8]| format!("\\x{}", hex::encode(it));
    json!({
        "id": note.id, "at": note.at, "action": note.action, "account_id": note.account_id, "fields": note.fields,
        "prints": bytes(&note.prints), "salt_rest": bytes(&note.salt_rest), "salt_own": note.salt_own.as_deref().map(bytes),
        "own_of": own_of, "signed": bytes(&note.signed),
    })
}
