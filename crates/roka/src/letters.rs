//! Messages about accounts as mail: Roka's own way to deliver them, in the words of `roka.letter.<what>.subject` and `.text`, which a
//! system puts its own in the place of ([`crate::App::words`]), as text and as HTML made of it.

use futures_util::future::BoxFuture;
use roka_accounts::{Deliver, Message, What};
use roka_core::{Account, Context, Id, Reader, Result, Tx};
use roka_mail::{Mail, SendMail};
use roka_words::Text;
use serde_json::json;

/// Delivers messages about accounts by mail.
pub(crate) struct ByMail;

impl Deliver for ByMail {
    fn deliver(&self, tx: &Tx, message: Message) -> Result<()> {
        let key = if message.what == What::Invited && message.on_behalf_of.is_some() {
            "invited_for"
        } else if message.what == What::EmailChanged && message.by.is_some() {
            "email_changed_by"
        } else if message.passkeys.is_some() {
            "password_changed_passkeys"
        } else {
            message.what.key()
        };
        let with = json!({
            "link": message.link,
            "on_behalf_of": message.on_behalf_of,
            "login": message.login,
            "by": message.by,
            "passkey": message.passkey,
            "passkeys": message.passkeys,
            "at": message.at,
        });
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
    fn service(&self) -> Option<&'static str> {
        Some(roka_mail::SERVICE)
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

/// Where mail goes: where a test keeps it, else as the settings say.
pub(crate) fn mailer(
    given: Option<roka_mail::Mailer>,
    settings: &crate::Settings,
) -> anyhow::Result<roka_mail::Mailer> {
    Ok(match (given, &settings.mail, settings.environment) {
        (Some(mailer), _, _) => mailer,
        (None, Some((url, from)), _) => roka_mail::Mailer::smtp(url, from)?,
        (None, None, crate::Environment::Development) => roka_mail::Mailer::log(),
        (None, None, crate::Environment::Production) => roka_mail::Mailer::none(),
    })
}

/// Where an account gets its mail.
pub(crate) struct AccountMail;

impl roka_mail::Addresses for AccountMail {
    fn mail_of<'a>(
        &'a self,
        db: &'a Reader,
        account: Id<Account>,
    ) -> BoxFuture<'a, Result<Option<(String, Option<String>)>>> {
        Box::pin(roka_accounts::address_of_account(db, account))
    }
    fn whose<'a>(
        &'a self,
        db: &'a Reader,
        address: &'a str,
    ) -> BoxFuture<'a, Result<Option<(Id<Account>, Option<String>)>>> {
        Box::pin(roka_accounts::account_at(db, address))
    }
    fn bounced<'a>(
        &'a self,
        cx: &'a Context,
        account: Id<Account>,
        address: &'a str,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let caller = roka_core::Caller::system("mail");
            let action = roka_core::Action::new("mail.bounced");
            cx.transaction(&caller, &action, |tx| async move {
                // Only where it is still his: he may have given another since.
                let his = roka_accounts::address_of_account(&tx, account).await?;
                if his.is_some_and(|(at, _)| at.eq_ignore_ascii_case(address)) {
                    address_bounced(&tx, address).await?;
                }
                Ok(())
            })
            .await
        })
    }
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
