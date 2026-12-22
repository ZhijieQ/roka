//! Messages about accounts as mail: Roka's own way to deliver them, in the words of `roka.letter.<what>.subject` and `.text`, which a
//! system puts its own in the place of ([`crate::App::words`]), as text and as HTML made of it.

use futures_util::future::BoxFuture;
use roka_accounts::{Deliver, Message, What};
use roka_core::{Account, Id, Reader, Result, Text, Tx};
use roka_mail::{Mail, SendMail};
use serde_json::json;

/// Delivers messages about accounts by mail.
pub(crate) struct ByMail;

impl Deliver for ByMail {
    fn deliver(&self, tx: &Tx, message: Message) -> Result<()> {
        let for_somebody = message.what == What::Invited && message.on_behalf_of.is_some();
        let key = if for_somebody {
            "invited_for"
        } else {
            message.what.key()
        };
        let with = json!({"link": message.link, "on_behalf_of": message.on_behalf_of, "login": message.login});
        let mail = Mail::to_address(
            message.to,
            Text::words(format!("roka.letter.{key}.subject"), with.clone()),
            Text::words(format!("roka.letter.{key}.text"), with),
        )
        .html_of_text()
        .asked(message.languages);
        tx.mail(mail)
    }
}

/// Notices by mail, to the address of the account, in his language already.
pub(crate) struct MailChannel;

impl roka_notices::Channel for MailChannel {
    fn name(&self) -> &'static str {
        "mail"
    }
    fn reaches<'a>(&'a self, db: &'a Reader, to: Id<Account>) -> BoxFuture<'a, Result<bool>> {
        Box::pin(async move { Ok(roka_accounts::address_of_account(db, to).await?.is_some()) })
    }
    fn send(&self, tx: &Tx, to: Id<Account>, text: &str, link: Option<&str>) -> Result<()> {
        let body = match link {
            Some(link) => format!("{text}\n\n{link}"),
            None => text.to_owned(),
        };
        let subject = subject_of(text.lines().next().unwrap_or_default());
        tx.mail(Mail::to_account(to, subject, body).html_of_text())
    }
}

/// As much of the first line as a list of letters shows, never half a word or half a number: where it is long, up to where it
/// pauses, if that is not near its beginning.
fn subject_of(line: &str) -> String {
    const MOST: usize = 80;
    let Some((most, _)) = line.char_indices().nth(MOST) else {
        return line.to_owned();
    };
    let end = line
        .char_indices()
        .take_while(|(at, _)| *at <= most)
        .filter(|(_, c)| c.is_whitespace() || "，。；：、！？".contains(*c))
        .last()
        .map_or(most, |(at, _)| at);
    let end = if end * 2 < most { most } else { end };
    format!("{}…", line[..end].trim_end())
}

/// Mail to an address comes back for good, as the mail server or a report of it says: none goes there any more, and whose address
/// it is is told in his inbox to give another. A report that comes in by a webhook calls this.
pub async fn address_bounced(tx: &Tx, address: &str) -> Result<()> {
    use roka_notices::Notify as _;
    if let Some(account) = roka_accounts::bounced(tx, address).await? {
        tx.notify(
            account,
            roka_notices::Notice::words(
                "roka.notices.address_bounced",
                json!({"address": address}),
            ),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::subject_of;

    #[test]
    fn a_long_subject_ends_where_it_pauses() {
        assert_eq!(subject_of("Your order is paid"), "Your order is paid");
        let to = "Send it to Rua do Armazem 10, 1950-001 Lisboa, and write on the parcel the number RT-2026-00001";
        assert_eq!(
            subject_of(to),
            "Send it to Rua do Armazem 10, 1950-001 Lisboa, and write on the parcel the…"
        );
        // Nowhere to pause: as much as there is room for.
        assert_eq!(subject_of(&"x".repeat(90)), format!("{}…", "x".repeat(80)));
        // Only right after the greeting: that says nothing.
        let greeting = format!("您好，{}", "订".repeat(90));
        assert_eq!(subject_of(&greeting), format!("您好，{}…", "订".repeat(77)));
    }
}
