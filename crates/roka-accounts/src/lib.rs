//! Who somebody is and how he shows it: accounts with passwords, second factors and sessions for people, keys for programs. An
//! account says nothing else of him: not his name, not whether he is a customer or works here.

extern crate roka_core as roka;

pub mod beside;
mod elsewhere;
mod factor;
mod factors;
mod kept;
mod keys;
mod let_in;
mod links;
mod looking;
mod mailed;
mod manage;
mod message;
#[cfg(feature = "passkeys")]
mod passkeys;
mod password;
mod seeds;
mod sessions;
mod set_right;
mod signing_in;
mod texts;
#[cfg(feature = "passkeys")]
mod webauthn;

pub use elsewhere::{Elsewhere, Going, Vouches, Who, is_name};
pub use keys::{Ending, Kind, credentials_that_end};
pub use let_in::{
    ACCESS, Given, GivenSystem, InSystem, LONGEST, RENEW, ToSystem, asks_for, in_system,
    in_system_by, let_in_assistant, let_in_system, renew, signed_in_at,
};
pub use links::{invite_to, uninvite};
pub use looking::{LOOK_AS, Looks};
pub use manage::{
    NewAccount, State, ZONE_OF_BROWSER, account_at, address_of_account, bounced,
    first_administrator,
};
pub use message::{Deliver, Message, What};
#[cfg(feature = "passkeys")]
pub use passkeys::MOST as MOST_PASSKEYS;
pub use password::{Cost, cost};
pub use roka_core::{Departure, Leaves, Returns, Verified};
#[cfg(feature = "oidc")]
pub use roka_oidc::{Oidc, Settings as OidcSettings};
#[doc(hidden)]
pub use seeds::{is_made_up, make_up, stand_in, stood_in};
pub use sessions::{BEHIND, Session, digest, end_session, sign_out};
pub use set_right::{LoginKind, SetRight};
pub use texts::{Reach, Texts, number_of_account};

use std::{collections::HashMap, sync::Arc};

use jiff::SignedDuration;
use roka_core::{Account, Choice, Id, Permission, Result, Role, Tx};
use roka_web::{Module, PUBLIC, SIGNED_IN, delete, get, post, put};
use tokio::sync::OwnedMutexGuard;

/// To add accounts, to disable them, and to give programs their keys.
pub const MANAGE_ACCOUNTS: Permission = Permission::new(
    "accounts.manage",
    "Add and disable accounts, put right what people sign in by, and give out keys for programs",
);
/// To invite people who then sign up themselves.
pub const INVITE: Permission = Permission::new("accounts.invite", "Invite somebody to sign up");

/// How people come by an account.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Choice)]
pub enum Registration {
    /// Anybody signs up, once he has shown that the address is his.
    Open,
    /// Whoever was invited.
    Invited,
    /// Only somebody who may add accounts adds them.
    #[default]
    Closed,
}

/// What the system that uses this says of it.
#[derive(Clone, Debug)]
pub struct Settings {
    /// What it is called, for the letters and the telephone.
    pub name: String,
    pub registration: Registration,
    /// Where people open it: `https://shop.example.com`.
    pub public_url: String,
    /// How long a session lasts without being used, and at most.
    pub session_idle: SignedDuration,
    pub session_longest: SignedDuration,
    /// Who signs in by his password has to show a second factor too: one who has none sets one up before anything else.
    pub second_factor: bool,
    /// People may have passkeys, and sign in by them.
    pub passkeys: bool,
    /// People may sign in by a link that goes to their address.
    pub mail_sign_in: bool,
    /// Each may give out keys for scripts of his own.
    pub own_keys: bool,
}

/// What code does with accounts where its own rules have decided it, whatever the caller holds: a system that keeps its staff adds
/// an account for each who joins, and shuts it when he leaves.
pub trait Manage {
    /// An account without a password: he sets it by a link, which goes to his address; where he has none, it is given back.
    fn add_account(
        &self,
        new: &NewAccount,
    ) -> impl Future<Output = Result<(Id<Account>, Option<String>)>> + Send;
    /// The link just given for this account opens though whoever is calling holds none of these roles, which the code has given it: else
    /// he has to hold, when it is used, all that the account holds.
    fn link_opens_to(
        &self,
        account: Id<Account>,
        roles: &[&Role],
    ) -> impl Future<Output = Result<()>> + Send;
    /// Nobody comes in by it any more, until it is let in again; whoever hears [`Leaves`] is asked first.
    fn shut_account(&self, account: Id<Account>) -> impl Future<Output = Result<()>> + Send;
    fn let_in_account(&self, account: Id<Account>) -> impl Future<Output = Result<()>> + Send;
    /// For good: what is known of him goes, by whoever hears [`Leaves`] and after the commit.
    fn close_account(&self, account: Id<Account>) -> impl Future<Output = Result<()>> + Send;
    /// Refuses who has not shown anew, for this alone, that it is he: for what is to be meant each time, as money that goes out. That he
    /// signed in is not enough; what he showed is good for two minutes and for one thing, and used up by this once it is committed.
    /// The pages ask him for it as for `.confirmed()` (401 `confirmation_required`), which lets him do for ten minutes whatever asks
    /// for that. What he showed for one of those within the two minutes is good for this too, once. When he showed it stands in the audit beside what was done (`roka.confirmed_for_this`).
    fn confirmed_for_this(&self) -> impl Future<Output = Result<()>> + Send;
}

impl Manage for Tx {
    async fn add_account(&self, new: &NewAccount) -> Result<(Id<Account>, Option<String>)> {
        manage::adding(self, new).await
    }
    async fn link_opens_to(&self, account: Id<Account>, roles: &[&Role]) -> Result<()> {
        let names: Vec<&str> = roles.iter().map(|role| role.name).collect();
        links::opens_to(self, account, &names).await
    }
    async fn shut_account(&self, account: Id<Account>) -> Result<()> {
        manage::shutting(self, account).await
    }
    async fn let_in_account(&self, account: Id<Account>) -> Result<()> {
        manage::letting_in(self, account).await
    }
    async fn close_account(&self, account: Id<Account>) -> Result<()> {
        manage::closing(self, account).await
    }
    async fn confirmed_for_this(&self) -> Result<()> {
        sessions::shown_for_this(self).await
    }
}

/// The accounts of a system.
pub struct Accounts {
    settings: Settings,
    deliver: Option<Arc<dyn Deliver>>,
    /// Codes to sign in by go to telephone numbers: how far, and by what.
    texts: Option<(Reach, Arc<dyn Texts>)>,
    /// The party passkeys are made for; none where they are off, or the address people open cannot have them (an address by number).
    #[cfg(feature = "passkeys")]
    passkeys: Option<webauthn::Site>,
    /// Those elsewhere who vouch for people here, as the page where one comes in lists them.
    elsewhere: Vec<Elsewhere>,
    /// The hash compared with when there is no such login.
    nobody: String,
    turns: Turns,
}

impl Accounts {
    /// Without a way to deliver messages nobody can sign up by himself or get back in by himself: only those who manage accounts
    /// give out links.
    pub async fn new(settings: Settings, deliver: Option<Arc<dyn Deliver>>) -> Result<Self> {
        if deliver.is_none() && settings.registration != Registration::Closed {
            return Err(anyhow::anyhow!("people cannot sign up by themselves when no message reaches them: give the system a way to deliver them, or keep APP_REGISTRATION closed").into());
        }
        if deliver.is_none() && settings.mail_sign_in {
            return Err(anyhow::anyhow!("APP_MAIL_SIGN_IN is on, and no message reaches anybody: give the system a way to deliver them").into());
        }
        #[cfg(feature = "passkeys")]
        let passkeys = if settings.passkeys {
            webauthn::Site::new(&settings.public_url, &settings.name)
                .inspect_err(|error| tracing::warn!(%error, "no passkeys: the address people open cannot have them"))
                .ok()
        } else {
            None
        };
        Ok(Self {
            #[cfg(feature = "passkeys")]
            passkeys,
            settings,
            deliver,
            texts: None,
            elsewhere: Vec::new(),
            nobody: cost(None).hash(sessions::random()).await?,
            turns: Turns::default(),
        })
    }
    pub fn settings(&self) -> &Settings {
        &self.settings
    }
    /// Whether anybody can come in by a passkey here: those he added before they were turned off count for nothing.
    pub(crate) fn by_passkey(&self) -> bool {
        #[cfg(feature = "passkeys")]
        return self.passkeys.is_some();
        #[cfg(not(feature = "passkeys"))]
        return false;
    }
    /// With codes to sign in by that go to telephone numbers.
    pub fn with_texts(mut self, reach: Reach, by: Arc<dyn Texts>) -> Self {
        self.texts = Some((reach, by));
        self
    }
    /// With those elsewhere who vouch for people here.
    pub fn with_elsewhere(mut self, all: Vec<Elsewhere>) -> anyhow::Result<Self> {
        elsewhere::apart(&all)?;
        self.elsewhere = all;
        Ok(self)
    }
}

/// What [`Manage::add_account`] refuses with, for a route that calls it.
pub const ADDING: &[&str] = &[
    "letter_just_sent",
    "login_missing",
    "login_taken",
    "no_way_to_send",
    "username_invalid",
];
/// The same where a username and a password are given: of a guest, and of a person in a system for trying.
pub const ADDING_WITH_A_PASSWORD: &[&str] = &[
    "login_taken",
    "password_known",
    "password_too_easy",
    "password_too_long",
    "password_too_short",
    "username_invalid",
];
/// What [`invite_to`] refuses with.
pub const INVITING: &[&str] = &[
    "address_taken",
    "email_invalid",
    "letter_just_sent",
    "no_way_to_send",
    "registration_closed",
];

/// The tables of this crate.
pub const MIGRATIONS: roka_core::Set = roka_core::migrations!("migrations", "accounts");

/// The columns that hold something sealed, for when the keys are changed.
pub const SEALED: [roka_guard::Place; 3] = [factor::SECRET, factor::PENDING, factor::RECOVERY];

/// What a passkey answers is no more than this: anybody may send it.
#[cfg(feature = "passkeys")]
const PASSKEY_LIMIT: usize = 128 << 10;

/// The routes of accounts.
pub fn module() -> Module {
    let module = Module::new("accounts")
        .tells::<Leaves>()
        .tells::<Returns>()
        .tells::<Verified>()
        .tells::<Looks>()
        .tells::<SetRight>()
        .hears(keys::given)
        .hears(keys::vouched)
        .permissions(&[MANAGE_ACCOUNTS, INVITE, LOOK_AS])
        .task::<manage::Forget>()
        .task::<texts::SendCode>()
        .axum(PUBLIC, elsewhere::router())
        .describes(
            "GET /api/auth/with/{name}/start",
            elsewhere::described(true),
        )
        .describes(
            "GET /api/auth/with/{name}/callback",
            elsewhere::described(false),
        )
        .routes([
            get("/api/auth/ways", PUBLIC, elsewhere::ways).before_second_factor(),
            get("/api/me/logins", SIGNED_IN, elsewhere::mine),
            post("/api/me/logins/{name}", SIGNED_IN, elsewhere::tie)
                .always("people come in and go out at any time")
                .confirmed()
                .repeatable("it only says where to go for it"),
            delete("/api/me/logins/{name}", SIGNED_IN, elsewhere::untie)
                .always("people come in and go out at any time")
                .refuses(&["last_way_in"])
                .confirmed(),
        ]);
    #[cfg(feature = "passkeys")]
    let module = module.setting(&MOST_PASSKEYS).routes([
        get("/api/me/passkeys", SIGNED_IN, passkeys::list).for_guests(),
        post("/api/me/passkeys/begin", SIGNED_IN, passkeys::begin)
            .always("people come in and go out at any time")
            .for_guests()
            .refuses(&["passkeys_unavailable", "too_many_passkeys"])
            .confirmed()
            .before_second_factor(),
        post("/api/me/passkeys", SIGNED_IN, passkeys::finish)
            .always("people come in and go out at any time")
            .for_guests()
            .refuses(&[
                "passkey_invalid",
                "passkey_not_asked",
                "passkey_there_already",
                "passkeys_unavailable",
                "too_many_passkeys",
            ])
            .body_limit(PASSKEY_LIMIT)
            .confirmed()
            .before_second_factor(),
        delete("/api/me/passkeys/{id}", SIGNED_IN, passkeys::remove)
            .always("people come in and go out at any time")
            .for_guests()
            .refuses(&["last_second_factor", "last_way_in"])
            .confirmed(),
        post("/api/auth/passkey/begin", PUBLIC, passkeys::sign_in_begin)
            .always("people come in and go out at any time")
            .refuses(&["passkeys_unavailable"])
            .repeatable("asks a passkey anew")
            .unaudited("nothing is done yet, and nobody is there")
            .before_second_factor(),
        post("/api/auth/passkey", PUBLIC, passkeys::sign_in_finish)
            .always("people come in and go out at any time")
            .refuses(&["login_failed", "passkey_not_asked", "passkeys_unavailable"])
            .body_limit(PASSKEY_LIMIT)
            .repeatable("what was asked is answered once")
            .before_second_factor(),
        post(
            "/api/auth/confirm/passkey/begin",
            SIGNED_IN,
            passkeys::confirm_begin,
        )
        .always("people come in and go out at any time")
        .for_guests()
        .as_himself()
        .refuses(&["no_passkey", "passkeys_unavailable"])
        .repeatable("asks a passkey anew")
        .before_second_factor(),
        post(
            "/api/auth/confirm/passkey",
            SIGNED_IN,
            passkeys::confirm_finish,
        )
        .always("people come in and go out at any time")
        .for_guests()
        .as_himself()
        .refuses(&[
            "login_failed",
            "passkey_not_asked",
            "passkeys_unavailable",
            "somebody_else",
        ])
        .body_limit(PASSKEY_LIMIT)
        .repeatable("what was asked is answered once")
        .before_second_factor(),
    ]);
    module.routes([
        post("/api/auth/login", PUBLIC, signing_in::login)
            .always("people come in and go out at any time")
            .refuses(&["code_required", "code_wrong", "login_failed"])
            .before_second_factor()
            .repeatable("he is signed in once more, and sees each time where he is")
            .shown_once(),
        post("/api/auth/text", PUBLIC, texts::begin)
            .always("people come in and go out at any time")
            .refuses(&["number_invalid", "number_not_reached", "text_sign_in_off"])
            .before_second_factor()
            .repeatable("another code goes out, as often as a number gets one"),
        post("/api/auth/text/login", PUBLIC, texts::login)
            .always("people come in and go out at any time")
            .refuses(&["code_required", "code_wrong", "text_sign_in_off"])
            .before_second_factor()
            .repeatable("the code is good once")
            .named("text_login")
            .shown_once(),
        post("/api/auth/mail", PUBLIC, mailed::begin)
            .always("people come in and go out at any time")
            .refuses(&["letter_just_sent", "mail_sign_in_off", "no_way_to_send"])
            .before_second_factor()
            .repeatable("another letter goes out, as often as an address gets one"),
        post("/api/auth/mail/login", PUBLIC, mailed::login)
            .always("people come in and go out at any time")
            .refuses(&[
                "code_required",
                "code_wrong",
                "link_void",
                "mail_sign_in_off",
            ])
            .before_second_factor()
            .repeatable("the link is good once")
            .named("mail_login")
            .shown_once(),
        post("/api/auth/logout", PUBLIC, sessions::logout)
            .always("people come in and go out at any time")
            .for_guests()
            .while_looking()
            .before_second_factor()
            .repeatable("a session that is over stays over"),
        post("/api/auth/confirm", SIGNED_IN, signing_in::confirm)
            .always("people come in and go out at any time")
            .for_guests()
            .as_himself()
            .refuses(&["code_required", "code_wrong", "login_failed"])
            .before_second_factor()
            .repeatable("he shows once more that it is he"),
        post("/api/auth/register", PUBLIC, links::register)
            .refuses(&["letter_just_sent", "no_way_to_send", "registration_closed"])
            .before_second_factor()
            .repeatable("another letter goes out, as often as an address gets one"),
        post(
            "/api/auth/register/complete",
            PUBLIC,
            links::complete_registration,
        )
        .refuses(&[
            "link_void",
            "password_known",
            "password_too_easy",
            "password_too_long",
            "password_too_short",
        ])
        .before_second_factor()
        .repeatable("the link is good once"),
        post("/api/auth/link", PUBLIC, links::whose)
            .always("people come in and go out at any time")
            .refuses(&["link_outgrown", "link_void"])
            .before_second_factor()
            .repeatable("it only looks"),
        post("/api/auth/recover", PUBLIC, links::recover)
            .always("people come in and go out at any time")
            .refuses(&["letter_just_sent", "no_way_to_send"])
            .before_second_factor()
            .repeatable("another letter goes out, as often as an address gets one"),
        post(
            "/api/auth/recover/complete",
            PUBLIC,
            links::complete_recovery,
        )
        .always("people come in and go out at any time")
        .refuses(&[
            "link_outgrown",
            "link_void",
            "password_known",
            "password_too_easy",
            "password_too_long",
            "password_too_short",
        ])
        .before_second_factor()
        .repeatable("the link is good once"),
        post("/api/auth/email/complete", PUBLIC, links::complete_email)
            .always("people come in and go out at any time")
            .refuses(&["link_outgrown", "link_void"])
            .before_second_factor()
            .repeatable("the link is good once"),
        get("/api/me", SIGNED_IN, manage::me)
            .for_guests()
            .before_second_factor(),
        put("/api/me/language", SIGNED_IN, manage::choose_language)
            .always("how it looks to him is his own")
            .for_guests()
            .refuses(&["language_unknown"]),
        get("/api/me/time-zone", SIGNED_IN, manage::zone).for_guests(),
        put("/api/me/time-zone", SIGNED_IN, manage::in_zone)
            .always("how it looks to him is his own")
            .for_guests()
            .refuses(&["zone_unknown"]),
        get("/api/me/kept", SIGNED_IN, kept::all)
            .for_guests()
            .as_himself(),
        put("/api/me/kept", SIGNED_IN, kept::keep)
            .always("how it looks to him is his own")
            .for_guests()
            .while_looking()
            .as_himself()
            .refuses(&["kept_of_another", "kept_too_large"])
            .unaudited("how his pages look to him is nobody's business")
            .repeatable("the same is kept again"),
        get("/api/me/sessions", SIGNED_IN, keys::sessions_of_mine).for_guests(),
        delete("/api/me/sessions", SIGNED_IN, keys::end_others)
            .always("people come in and go out at any time")
            .for_guests()
            .confirmed()
            .named("end_other_sessions"),
        delete("/api/me/sessions/{id}", SIGNED_IN, keys::end_mine)
            .always("people come in and go out at any time")
            .for_guests()
            .confirmed(),
        get("/api/me/keys", SIGNED_IN, keys::mine),
        post("/api/me/keys", SIGNED_IN, keys::add_mine)
            .refuses(&[
                "own_keys_off",
                "too_many_keys",
                "until_has_passed",
                "until_too_late",
            ])
            .confirmed()
            .shown_once(),
        delete("/api/me/keys/{id}", SIGNED_IN, keys::revoke_mine)
            .always("people come in and go out at any time")
            .confirmed(),
        put("/api/me/password", SIGNED_IN, manage::change_password)
            .always("people come in and go out at any time")
            .for_guests()
            .refuses(&[
                "link_void",
                "password_known",
                "password_too_easy",
                "password_too_long",
                "password_too_short",
            ])
            .confirmed(),
        put("/api/me/email", SIGNED_IN, links::change_email)
            .always("people come in and go out at any time")
            .refuses(&["letter_just_sent", "no_way_to_send"])
            .confirmed(),
        put("/api/me/number", SIGNED_IN, texts::change)
            .always("people come in and go out at any time")
            .refuses(&["number_invalid", "number_not_reached", "text_sign_in_off"])
            .confirmed(),
        post("/api/me/number/verify", SIGNED_IN, texts::verify)
            .always("people come in and go out at any time")
            .refuses(&["account_shut", "code_wrong", "text_sign_in_off"])
            .repeatable("the code is good once")
            .confirmed()
            .named("verify_number"),
        delete("/api/me/number", SIGNED_IN, texts::remove)
            .always("people come in and go out at any time")
            .refuses(&["last_way_in", "no_number"])
            .confirmed(),
        post("/api/me/close", SIGNED_IN, manage::close)
            .refuses(&["last_administrator"])
            .confirmed(),
        post("/api/me/factor", SIGNED_IN, factors::begin)
            .always("people come in and go out at any time")
            .for_guests()
            .before_second_factor()
            .confirmed()
            .shown_once(),
        post("/api/me/factor/verify", SIGNED_IN, factors::verify)
            .always("people come in and go out at any time")
            .for_guests()
            .refuses(&["code_wrong", "factor_not_begun"])
            .before_second_factor()
            .confirmed()
            .shown_once(),
        delete("/api/me/factor", SIGNED_IN, factors::remove)
            .always("people come in and go out at any time")
            .for_guests()
            .refuses(&["last_second_factor"])
            .confirmed(),
        put(
            "/api/accounts/{id}/password",
            MANAGE_ACCOUNTS,
            manage::give_password,
        )
        .always("who may come in is looked after at any time")
        .refuses(&[
            "account_shut",
            "not_a_guest",
            "password_known",
            "password_too_easy",
            "password_too_long",
            "password_too_short",
        ])
        .confirmed()
        .named("give_password"),
        get("/api/accounts", MANAGE_ACCOUNTS, manage::accounts),
        get("/api/accounts/{id}", MANAGE_ACCOUNTS, manage::account),
        post("/api/accounts", MANAGE_ACCOUNTS, manage::add)
            .refuses(&[
                "guest_by_username",
                "letter_just_sent",
                "login_missing",
                "password_of_guest",
            ])
            .refuses(ADDING_WITH_A_PASSWORD)
            .confirmed()
            .shown_once(),
        post(
            "/api/accounts/{id}/link",
            MANAGE_ACCOUNTS,
            manage::give_link,
        )
        .always("who may come in is looked after at any time")
        .refuses(&["account_shut", "letter_just_sent", "no_way_to_send"])
        .confirmed()
        .shown_once(),
        put(
            "/api/accounts/{id}/username",
            MANAGE_ACCOUNTS,
            set_right::username,
        )
        .always("who may come in is looked after at any time")
        .refuses(&["account_shut", "login_taken", "username_invalid"])
        .confirmed(),
        put(
            "/api/accounts/{id}/email",
            MANAGE_ACCOUNTS,
            set_right::email,
        )
        .always("who may come in is looked after at any time")
        .refuses(&[
            "account_shut",
            "letter_just_sent",
            "login_taken",
            "no_way_to_send",
        ])
        .confirmed(),
        put(
            "/api/accounts/{id}/number",
            MANAGE_ACCOUNTS,
            set_right::number,
        )
        .always("who may come in is looked after at any time")
        .refuses(&[
            "account_shut",
            "login_taken",
            "number_invalid",
            "number_not_reached",
            "text_sign_in_off",
        ])
        .confirmed(),
        post(
            "/api/accounts/{id}/disable",
            MANAGE_ACCOUNTS,
            manage::disable,
        )
        .always("who may come in is looked after at any time")
        .refuses(&["last_administrator"])
        .confirmed()
        .repeatable("who is shut out stays out"),
        post("/api/accounts/{id}/enable", MANAGE_ACCOUNTS, manage::enable)
            .always("who may come in is looked after at any time")
            .confirmed()
            .repeatable("who is let in again is in"),
        post("/api/accounts/{id}/look", LOOK_AS, looking::begin)
            .always("he only looks")
            .refuses(&["account_shut", "is_himself", "not_a_person"])
            .confirmed()
            .repeatable("he looks as him for an hour from the last time on"),
        get("/api/auth/look", SIGNED_IN, looking::now),
        post("/api/auth/look/end", SIGNED_IN, looking::end)
            .always("he only looks")
            .refuses(&["not_looking"])
            .repeatable("he is himself already")
            .while_looking(),
        post("/api/accounts/{id}/unlock", MANAGE_ACCOUNTS, manage::unlock)
            .always("who may come in is looked after at any time")
            .confirmed(),
        post(
            "/api/accounts/{id}/email/takes",
            MANAGE_ACCOUNTS,
            manage::email_takes,
        )
        .always("who may come in is looked after at any time")
        .refuses(&["no_email"])
        .confirmed()
        .repeatable("an address that takes mail again takes it"),
        post("/api/invitations", INVITE, links::invite).refuses(INVITING),
        get("/api/accounts/{id}/keys", MANAGE_ACCOUNTS, keys::keys),
        post("/api/accounts/{id}/keys", MANAGE_ACCOUNTS, keys::add_key)
            .refuses(&["not_a_program", "until_has_passed", "until_too_late"])
            .confirmed()
            .shown_once(),
        delete("/api/keys/{id}", MANAGE_ACCOUNTS, keys::revoke_key)
            .always("who may come in is looked after at any time")
            .confirmed(),
    ])
}

/// How a login is kept: capitals and blanks around it do not count.
pub fn normal(login: &str) -> String {
    login.trim().to_lowercase()
}

/// Lets those who want the same thing go one after the other, without holding anything else meanwhile.
#[derive(Default)]
struct Turns(std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>);

impl Turns {
    async fn wait(&self, name: &str) -> OwnedMutexGuard<()> {
        let turn = {
            let mut all = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // Those nobody uses any more are let go now and then.
            if all.len() > 1000 {
                all.retain(|_, turn| Arc::strong_count(turn) > 1);
            }
            all.entry(name.to_owned()).or_default().clone()
        };
        turn.lock_owned().await
    }
}
