use std::sync::Arc;

use roka_core::{Account, Id, Refusal, Result, Secret, Tx};

use crate::{Accounts, links::address_of};

/// What an account is told, at the address it is about: a link that is good once, or that something has changed.
#[derive(Clone, Debug)]
pub struct Message {
    pub what: What,
    /// An address of mail; other kinds of address come with the ways that reach them.
    pub to: String,
    /// Where he goes on, good once: whoever has it is let in, so it stays sealed until it goes out
    /// ([`roka_core::Context::reveal`]). None where there is nothing to go on with.
    pub link: Option<Secret>,
    /// Whom he comes in for, where he was invited for somebody: a supplier, a club.
    pub on_behalf_of: Option<String>,
    /// What he will sign in by, where an account was made for him: his username, else his address.
    pub login: Option<String>,
    /// Who did it, where it was not he.
    pub by: Option<String>,
    /// What he calls the passkey it is about.
    pub passkey: Option<String>,
    /// How many passkeys open his account, where that is to be said: a password that was changed shuts none of them out.
    pub passkeys: Option<i64>,
    /// Where he signs in.
    pub at: String,
    /// The languages of whoever asked for it, best first: for an address that is no account's yet. Where it is an account's, the
    /// language that account chose counts.
    pub languages: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// He wants to sign up: the link leads to where he sets a password.
    Register,
    /// He was invited to.
    Invited,
    /// Somebody wants to sign up with an address that has an account already.
    RegisteredAlready,
    /// He has forgotten his password.
    Recover,
    /// He wants to come in by a link, without a password.
    SignIn,
    /// An account was made for him.
    Welcome,
    /// The address is to become that of his account.
    ChangeEmail,
    /// Whoever manages accounts has put this address down as his: the link shows that it is.
    AddressGiven,
    /// The password is another now.
    PasswordChanged,
    /// The address of the account is another now; this went to the one before.
    EmailChanged,
    /// The code of a telephone is asked of him from now on.
    FactorAdded,
    /// It is asked no more.
    FactorRemoved,
    /// Another passkey signs him in.
    PasskeyAdded,
    /// One signs him in no more.
    PasskeyRemoved,
    /// One signed as only it can, and its counter went back: there may be a second one, and that one may have come in.
    PasskeyCopied,
    /// One is not what it was: whether it can be copied to other devices has changed, and it is taken no more.
    PasskeyChanged,
    /// He gave out a key for a script of his own.
    KeyAdded,
    /// Somebody else who vouches for him lets him in too.
    LoginTied,
    /// One lets him in no more.
    LoginUntied,
    /// A code sent to his telephone number signs him in too.
    NumberAdded,
    /// The number signs him in no more: he took it off, or somebody else has it now.
    NumberRemoved,
}

impl What {
    /// Its words are those of `roka.letter.<this>.subject` and `.text`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Register => "register",
            Self::Invited => "invited",
            Self::RegisteredAlready => "registered_already",
            Self::Recover => "recover",
            Self::SignIn => "sign_in",
            Self::Welcome => "welcome",
            Self::ChangeEmail => "change_email",
            Self::AddressGiven => "address_given",
            Self::PasswordChanged => "password_changed",
            Self::EmailChanged => "email_changed",
            Self::FactorAdded => "factor_added",
            Self::FactorRemoved => "factor_removed",
            Self::PasskeyAdded => "passkey_added",
            Self::PasskeyRemoved => "passkey_removed",
            Self::PasskeyCopied => "passkey_copied",
            Self::PasskeyChanged => "passkey_changed",
            Self::KeyAdded => "key_added",
            Self::LoginTied => "login_tied",
            Self::LoginUntied => "login_untied",
            Self::NumberAdded => "number_added",
            Self::NumberRemoved => "number_removed",
        }
    }
}

/// Gets messages to people: by mail, which Roka has, or any other way a system brings. It sends once the transaction is committed.
pub trait Deliver: Send + Sync {
    fn deliver(&self, tx: &Tx, message: Message) -> Result<()>;
}

impl Accounts {
    /// Has a message go out with what is committed; where the system has no way to send one, nobody can be reached.
    pub(crate) fn tell(&self, tx: &Tx, what: What, to: &str, link: Option<&str>) -> Result<()> {
        self.send(tx, Message::new(tx, what, to, link)?)
    }

    /// As [`Self::tell`], where more is said in it than a link.
    pub(crate) fn send(&self, tx: &Tx, message: Message) -> Result<()> {
        let deliver: &Arc<dyn Deliver> = self.deliver.as_ref().ok_or_else(unreachable)?;
        deliver.deliver(tx, message)
    }
}

impl Message {
    pub(crate) fn new(tx: &Tx, what: What, to: &str, link: Option<&str>) -> Result<Self> {
        let caller = tx.caller();
        let languages = caller
            .language
            .iter()
            .chain(&caller.origin.languages)
            .cloned()
            .collect();
        Ok(Self {
            what,
            to: to.to_owned(),
            link: link.map(|link| tx.context().secret(link)).transpose()?,
            on_behalf_of: None,
            login: None,
            by: None,
            passkey: None,
            passkeys: None,
            at: tx.shared::<Accounts>()?.settings().public_url.clone(),
            languages,
        })
    }
}

/// Tells him by mail that how he shows who he is has become another: if it was not he, he learns of it. Where he has no address, or
/// the system no way to send, there is nobody to tell.
pub(crate) async fn told(tx: &Tx, account: Id<Account>, what: What) -> Result<()> {
    told_of(tx, account, what, None).await
}

/// As [`told`], of this passkey of his.
pub(crate) async fn told_of(
    tx: &Tx,
    account: Id<Account>,
    what: What,
    passkey: Option<String>,
) -> Result<()> {
    let accounts = tx.shared::<Accounts>()?;
    if accounts.deliver.is_some()
        && let Some(address) = address_of(tx, account).await?
    {
        let passkeys: Option<i64> = if what == What::PasswordChanged {
            let sql = "SELECT count(*) FROM roka_accounts.passkey WHERE account_id = $1";
            Some(tx.scalar(sql, &[&account]).await?)
        } else {
            None
        };
        let message = Message {
            passkey,
            passkeys: passkeys.filter(|many| *many > 0),
            ..Message::new(tx, what, &address, None)?
        };
        accounts.send(tx, message)?;
    }
    Ok(())
}

/// The system was given no way to send a message.
pub(crate) fn unreachable() -> Refusal {
    Refusal::new(501, "no_way_to_send")
}
