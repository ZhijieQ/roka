//! What Roka says itself, in the two languages it brings. A system puts its own words in their place under the same keys, and
//! adds other languages ([`crate::Words::add`]). `{system}` is what the system is called, `{link}` where one goes on.

/// What every letter looks like that has HTML: `{body}` is where its own goes, `{subject}` and `{system}` may stand in it too.
const LETTER: &str = "<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head><body style=\"margin:0;padding:24px;font:16px/1.6 sans-serif;color:#1f2328\"><div style=\"max-width:560px\">{body}</div></body></html>";

pub(crate) const ENGLISH: &[(&str, &str)] = &[
    ("roka.nameless", "somebody"),
    ("roka.letter.html", LETTER),
    ("roka.letter.register.subject", "{system}: your account"),
    (
        "roka.letter.register.text",
        "To sign up at {system}, set a password here:\n\n{link}\n\nThe link is good for one hour. If you did not ask for it, do nothing.",
    ),
    ("roka.letter.invited.subject", "{system}: you are invited"),
    (
        "roka.letter.invited.text",
        "You are invited to {system}. Set a password here:\n\n{link}\n\nThe link is good for seven days.",
    ),
    (
        "roka.letter.invited_for.subject",
        "{system}: you are invited for {on_behalf_of}",
    ),
    (
        "roka.letter.invited_for.text",
        "You are invited to {system}, to act there for {on_behalf_of}. Set a password here:\n\n{link}\n\nThe link is good for seven days.",
    ),
    (
        "roka.letter.registered_already.subject",
        "{system}: you have an account already",
    ),
    (
        "roka.letter.registered_already.text",
        "Somebody, probably you, wants to sign up at {system} with this address. It has an account already: sign in, or ask for a new password if you have forgotten yours. If it was not you, do nothing.",
    ),
    ("roka.letter.sign_in.subject", "{system}: sign in"),
    (
        "roka.letter.sign_in.text",
        "To sign in at {system}, go here:\n\n{link}\n\nThe link is good once, for fifteen minutes. If you did not ask for it, do nothing, and give it to nobody: whoever has it can sign in as you.",
    ),
    ("roka.letter.recover.subject", "{system}: a new password"),
    (
        "roka.letter.recover.text",
        "To set a new password at {system}, go here:\n\n{link}\n\nThe link is good for one hour. If you did not ask for it, do nothing: your password stays as it is.",
    ),
    ("roka.letter.welcome.subject", "{system}: your account"),
    (
        "roka.letter.welcome.text",
        "There is an account for you at {system}; you sign in as {login}. Set a password here:\n\n{link}\n\nThe link is good for seven days.",
    ),
    (
        "roka.letter.change_email.subject",
        "{system}: your new address",
    ),
    (
        "roka.letter.change_email.text",
        "To have this address for your account at {system}, go here:\n\n{link}\n\nThe link is good for one hour. If you did not ask for it, do nothing.",
    ),
    (
        "roka.letter.password_changed.subject",
        "{system}: your password was changed",
    ),
    (
        "roka.letter.password_changed.text",
        "The password of your account at {system} was changed. If it was not you, ask for a new one at once.",
    ),
    (
        "roka.letter.password_changed_passkeys.subject",
        "{system}: your password was changed",
    ),
    (
        "roka.letter.password_changed_passkeys.text",
        "The password of your account at {system} was changed. If it was not you, ask for a new one at once.\n\nPasskeys that still open your account without it: {passkeys}. Look at them once: sign in at {at}, open the page of your account, and remove any you do not know.",
    ),
    (
        "roka.letter.address_given.subject",
        "{system}: is this address yours?",
    ),
    (
        "roka.letter.address_given.text",
        "Whoever looks after the accounts at {system} has put this address down for yours. To show that it is, go here:\n\n{link}\n\nBefore that you cannot get back into your account by it. The link is good for seven days. If you have no account there, do nothing.",
    ),
    (
        "roka.letter.email_changed_by.subject",
        "{system}: your address was changed",
    ),
    (
        "roka.letter.email_changed_by.text",
        "{by} has put down another address for your account at {system}, and this one is of it no more. If that is not right, write to whoever runs {system}.",
    ),
    (
        "roka.letter.email_changed.subject",
        "{system}: your address was changed",
    ),
    (
        "roka.letter.email_changed.text",
        "Your account at {system} has another address now and this one no more. If it was not you, write to whoever runs {system}.",
    ),
    (
        "roka.letter.factor_added.subject",
        "{system}: a code is asked when you sign in",
    ),
    (
        "roka.letter.factor_added.text",
        "From now on your account at {system} is opened with a code of a telephone as well. If it was not you, change your password at once and write to whoever runs {system}.",
    ),
    (
        "roka.letter.factor_removed.subject",
        "{system}: no code is asked any more",
    ),
    (
        "roka.letter.factor_removed.text",
        "Your account at {system} is opened without the code of a telephone from now on. If it was not you, change your password at once and set the code up again.",
    ),
    (
        "roka.letter.passkey_added.subject",
        "{system}: a passkey was added",
    ),
    (
        "roka.letter.passkey_added.text",
        "Another passkey opens your account at {system}. If it was not you, change your password at once and remove that passkey.",
    ),
    (
        "roka.letter.passkey_removed.subject",
        "{system}: a passkey was removed",
    ),
    (
        "roka.letter.passkey_removed.text",
        "A passkey opens your account at {system} no more. If it was not you, change your password at once.",
    ),
    (
        "roka.letter.passkey_copied.subject",
        "{system}: there may be a copy of your passkey {passkey}",
    ),
    (
        "roka.letter.passkey_copied.text",
        "Your passkey {passkey} was refused at {system}: it counts how often it is used, and this time it had counted less than before. Somebody else may have a copy of it, and may have come in by it.\n\nSign in at {at} by another way, open the page of your account, remove that passkey, end the sign-ins you do not know, and add your device anew.",
    ),
    (
        "roka.letter.passkey_changed.subject",
        "{system}: your passkey {passkey} is not taken any more",
    ),
    (
        "roka.letter.passkey_changed.text",
        "Your passkey {passkey} was refused at {system}: it says otherwise than when you added it whether it can be copied to other devices. An update of your device may have done that; it is also what a forged one would look like.\n\nSign in at {at} by another way, open the page of your account, remove that passkey and add it anew.",
    ),
    (
        "roka.letter.key_added.subject",
        "{system}: a key to your account was given out",
    ),
    (
        "roka.letter.key_added.text",
        "A key for a script was given out in your account at {system}: whoever has it can do there what you may. If it was not you, sign in at {at}, open the page of your account and take the key back, and change your password at once.",
    ),
    (
        "roka.letter.login_tied.subject",
        "{system}: another login opens your account",
    ),
    (
        "roka.letter.login_tied.text",
        "Your account at {system} is opened by a login elsewhere as well from now on. If it was not you, change your password at once and untie that login.",
    ),
    (
        "roka.letter.login_untied.subject",
        "{system}: a login elsewhere was untied",
    ),
    (
        "roka.letter.login_untied.text",
        "A login elsewhere opens your account at {system} no more. If it was not you, change your password at once.",
    ),
    (
        "roka.letter.number_added.subject",
        "{system}: your telephone number signs you in",
    ),
    (
        "roka.letter.number_added.text",
        "From now on a code sent to a telephone number opens your account at {system} as well. If it was not you, change your password at once and take the number off.",
    ),
    (
        "roka.letter.number_removed.subject",
        "{system}: your telephone number signs you in no more",
    ),
    (
        "roka.letter.number_removed.text",
        "The telephone number of your account at {system} was taken off, or somebody else has shown that it is his now: it opens your account no more. If you did not expect this, change your password at once and ask your telephone company who has the number.",
    ),
    (
        "roka.text.sign_in_code",
        "{code} is your code to sign in at {system}. It is good for five minutes. Give it to nobody, whoever asks for it.",
    ),
    (
        "roka.text.number_code",
        "{code} is your code to use this number at {system}. It is good for five minutes. Give it to nobody, whoever asks for it.",
    ),
    (
        "roka.text.number_gone",
        "This number opens an account at {system} no more. If it was not you, sign in and change your password at once.",
    ),
    (
        "roka.notices.gathered",
        "{count} of the same kind came meanwhile:",
    ),
    (
        "roka.reminders.gathered",
        "{count} of the same kind wait for you:",
    ),
    ("roka.notices.more", "and {count} more, in your inbox"),
    ("roka.reminders.more", "and {count} more, in your list"),
    (
        "roka.notices.address_bounced",
        "Mail to {address} comes back, so no more is sent there. Give your account another address.",
    ),
    (
        "roka.accounts.username_set",
        "{by} changed your username: you sign in with {now} from now on",
    ),
    (
        "roka.accounts.email_set",
        "{by} changed the address of your account to {now}. A letter went there: open its link to show that the address is yours",
    ),
    (
        "roka.accounts.number_set",
        "{by} changed the telephone number of your account. It signs you in once you have shown that it is yours",
    ),
    (
        "roka.accounts.looked_at",
        "{by} sees the system as you do until {until}, and changes nothing: {why}",
    ),
    (
        "roka.accounts.looks",
        "{by} sees the system as {as} does until {until}: {why}",
    ),
    (
        "roka.watch.wrong",
        "{what}\nSince {since}.\n\nWhat it means: {means}\nWhat to do first: {first}",
    ),
    (
        "roka.watch.over",
        "Well again: {what}\nIt had been so since {since}.",
    ),
    ("roka.watch.unseen", "It cannot be seen how this is: {what}"),
    ("roka.watch.simulated", "{what} (this is simulated)"),
    (
        "roka.watch.unseen.means",
        "Should something be wrong with it, nobody would be told.",
    ),
    (
        "roka.watch.unseen.first",
        "Look into the log of the program for why; that is there too with the state of the system.",
    ),
    ("roka.watch.disk", "Room on the disks"),
    (
        "roka.watch.disk.now",
        "{percent} % left ({left} GB), {holds}",
    ),
    (
        "roka.watch.disk.not_seen",
        "The disks cannot be seen from here: the files are in a bucket, and where the database lies is not said (APP_DATABASE_DISK)",
    ),
    ("roka.watch.disk.of_database", "the disk of the database"),
    ("roka.watch.disk.of_files", "the disk of the files"),
    ("roka.watch.disk.of_most", "what the database may grow to"),
    (
        "roka.watch.disk.low",
        "Little room is left: {holds}, {percent} % ({left} GB)",
    ),
    (
        "roka.watch.disk.low.means",
        "Once it is full nothing can be saved any more, by anybody.",
    ),
    (
        "roka.watch.disk.low.first",
        "Make room or give it a larger disk. Never delete anything in the folder of the database by hand.",
    ),
    ("roka.watch.fills", "When the disks are full"),
    (
        "roka.watch.fills.now",
        "Full in about {days} days, if it goes on as in the last week",
    ),
    (
        "roka.watch.fills.not_so",
        "It does not get less, or it has not been watched for three days yet",
    ),
    (
        "roka.watch.fills.soon",
        "Full in about {days} days: {holds}",
    ),
    (
        "roka.watch.fills.soon.means",
        "All goes on as ever now. Once it is full nothing can be saved any more.",
    ),
    (
        "roka.watch.fills.soon.first",
        "See what grows so fast, and give it a larger disk in time.",
    ),
    ("roka.watch.database", "The database"),
    (
        "roka.watch.database.now",
        "{used} of {most} connections are used",
    ),
    (
        "roka.watch.database.connections",
        "The database has nearly no connections left: {used} of {most}",
    ),
    (
        "roka.watch.database.connections.means",
        "Once they are used up, pages do not open, or only after a long wait.",
    ),
    (
        "roka.watch.database.connections.first",
        "See who else uses this database, and whether several copies of the program run.",
    ),
    (
        "roka.watch.database.transaction",
        "Something has been open in the database for more than {minutes} minutes",
    ),
    (
        "roka.watch.database.transaction.means",
        "Others may have to wait for it, and the database grows faster than it should.",
    ),
    (
        "roka.watch.database.transaction.first",
        "See whether somebody works in the database by hand. Otherwise start the program anew when few people are there.",
    ),
    ("roka.watch.replica", "The copy of the database"),
    ("roka.watch.replica.none", "There is none"),
    ("roka.watch.replica.now", "It is with the database"),
    (
        "roka.watch.replica.behind",
        "The copy of the database is {minutes} minutes behind",
    ),
    (
        "roka.watch.replica.behind.means",
        "Reports and exports read the database itself meanwhile, which makes it slower for all. Should the database fail now, what was done last is not in the copy.",
    ),
    (
        "roka.watch.replica.behind.first",
        "See whether the machine of the copy is busy, or its connection slow.",
    ),
    (
        "roka.watch.replica.away",
        "The copy of the database cannot be reached",
    ),
    (
        "roka.watch.replica.away.means",
        "Reports and exports read the database itself meanwhile, which makes it slower for all.",
    ),
    (
        "roka.watch.replica.away.first",
        "See whether the machine of the copy runs and can be reached.",
    ),
    ("roka.watch.waits", "Work in the background"),
    (
        "roka.watch.waits.long",
        "Work in the background is not being done: {n} waits",
    ),
    (
        "roka.watch.waits.long.means",
        "What goes on behind what people do comes late: letters, notices, exports.",
    ),
    (
        "roka.watch.waits.long.first",
        "See whether the program runs, and whether something long holds up the rest.",
    ),
    ("roka.watch.machines", "Work only some machines do"),
    (
        "roka.watch.machines.nobody",
        "No machine takes work of the kind {work}: {n} waits",
    ),
    (
        "roka.watch.machines.nobody.means",
        "It is not lost, and is begun as soon as a machine takes it.",
    ),
    (
        "roka.watch.machines.nobody.first",
        "Under Machines, have one take it that has what it needs.",
    ),
    ("roka.watch.programs", "Programs beside this one"),
    ("roka.watch.programs.none", "There are none."),
    ("roka.watch.programs.failing", "{program} does not start"),
    (
        "roka.watch.programs.failing.means",
        "It ended by itself three times on end or more, and is tried again after a while. What needs it waits.",
    ),
    (
        "roka.watch.programs.failing.first",
        "Under Machines, see why it does not start; once that is mended, press Open.",
    ),
    (
        "roka.watch.programs.memory",
        "There is not enough memory for {program}",
    ),
    (
        "roka.watch.programs.memory.means",
        "It is to run and cannot be begun. What needs it waits.",
    ),
    (
        "roka.watch.programs.memory.first",
        "Under Machines, close another program, or let the programs have more memory.",
    ),
    (
        "roka.watch.programs.nobody",
        "No machine can run {program}: {n} waits",
    ),
    (
        "roka.watch.programs.nobody.means",
        "It is not lost, and is begun as soon as a machine runs it.",
    ),
    (
        "roka.watch.programs.nobody.first",
        "See whether it is installed on a machine, and under Machines how many of it may run there.",
    ),
    ("roka.watch.stopped", "Work that was given up"),
    (
        "roka.watch.stopped.some",
        "Work in the background came to nothing and waits for somebody: {n}",
    ),
    (
        "roka.watch.stopped.some.means",
        "It is not tried again by itself. What was to follow from it does not.",
    ),
    (
        "roka.watch.stopped.some.first",
        "See why, put that right, then have it done again.",
    ),
    ("roka.watch.rounds", "What is done at its times"),
    (
        "roka.watch.rounds.failing",
        "Something that is done at its times goes wrong again and again",
    ),
    (
        "roka.watch.rounds.failing.means",
        "It is tried again by itself. Until then what it does is not done.",
    ),
    (
        "roka.watch.rounds.failing.first",
        "See which it is and why; what lies outside of the system is put right there.",
    ),
    ("roka.watch.mail", "Mail"),
    ("roka.watch.mail.none", "Mail is not set up here"),
    (
        "roka.watch.mail.simulated",
        "Mail is simulated: no letter reaches anybody",
    ),
    ("roka.watch.mail.stuck", "Letters do not get out: {n} wait"),
    (
        "roka.watch.mail.stuck.means",
        "Whoever waits for a letter does not get it: a link to set a password, a notice.",
    ),
    (
        "roka.watch.mail.stuck.first",
        "See whether the mail server can be reached, and whether the password for it is still right.",
    ),
    ("roka.watch.hooks", "Webhooks"),
    (
        "roka.watch.hooks.failing",
        "{to} takes no messages from here",
    ),
    (
        "roka.watch.hooks.failing.means",
        "What changes here is not known there. It is tried again by itself, and what was missed goes then.",
    ),
    (
        "roka.watch.hooks.failing.first",
        "Ask whoever runs the other system whether it is up, and whether its address has changed.",
    ),
    (
        "roka.watch.hooks.stopped",
        "Messages to {to} have been stopped, since none got through",
    ),
    (
        "roka.watch.hooks.stopped.means",
        "What changes here is not known there, and it is not tried again by itself.",
    ),
    (
        "roka.watch.hooks.stopped.first",
        "Have the other system put right, then turn it on again: what was missed goes then.",
    ),
    (
        "roka.watch.hooks.stuck",
        "Messages that came from another system cannot be worked on: {n}",
    ),
    (
        "roka.watch.hooks.stuck.means",
        "What they say has not been done here.",
    ),
    (
        "roka.watch.hooks.stuck.first",
        "See why, put that right, then have them done again.",
    ),
    ("roka.watch.sources", "Databases of others"),
    ("roka.watch.sources.none", "None is used here"),
    ("roka.watch.sources.now", "All answer: {n}"),
    (
        "roka.watch.sources.away",
        "The database {name} cannot be reached",
    ),
    (
        "roka.watch.sources.away.means",
        "What is read from it or written to it does not work here meanwhile. All else goes on, and it is tried again by itself.",
    ),
    (
        "roka.watch.sources.away.first",
        "Ask whoever runs it whether it is up, and whether its address or the password for it has changed.",
    ),
    (
        "roka.watch.sources.unfit",
        "The database {name} is not as was agreed: {tables}",
    ),
    (
        "roka.watch.sources.unfit.means",
        "What needs these tables does not work here until they are as they were.",
    ),
    (
        "roka.watch.sources.unfit.first",
        "Ask whoever runs it what was changed there: a table or a column taken away, or a right.",
    ),
    ("roka.watch.streams", "The messages between systems"),
    ("roka.watch.streams.none", "There is none here"),
    (
        "roka.watch.streams.late",
        "Messages for other systems are not carried over",
    ),
    (
        "roka.watch.streams.late.means",
        "What changes here is not known there. What was missed goes once it works again.",
    ),
    (
        "roka.watch.streams.late.first",
        "See whether the message system (APP_STREAMS_URL) runs and can be reached.",
    ),
    ("roka.watch.cold", "The cheaper place for what is old"),
    ("roka.watch.cold.none", "There is none here"),
    (
        "roka.watch.cold.now",
        "{files} files and {packs} packs are there",
    ),
    (
        "roka.watch.cold.away",
        "The cheaper place for what is old cannot be reached",
    ),
    (
        "roka.watch.cold.away.means",
        "What is old and lies there cannot be opened, and nothing more is moved there. The rest goes on as ever.",
    ),
    (
        "roka.watch.cold.away.first",
        "See whether the disk is mounted, or the store runs and can be reached.",
    ),
    (
        "roka.watch.cold.wrong",
        "Old data is missing in its cheaper place, or damaged: {n} packs",
    ),
    (
        "roka.watch.cold.wrong.means",
        "What is in them cannot be opened until it is brought back.",
    ),
    (
        "roka.watch.cold.wrong.first",
        "Bring them back from a backup, and see what happened to that disk or store.",
    ),
    ("roka.watch.certificate", "The certificate of the site"),
    (
        "roka.watch.certificate.none",
        "The site is not opened by https",
    ),
    (
        "roka.watch.certificate.not_reached",
        "The site cannot be opened from here, so its certificate is not seen",
    ),
    ("roka.watch.certificate.now", "Good for {days} more days"),
    (
        "roka.watch.certificate.ends",
        "The certificate of the site ends in {days} days",
    ),
    (
        "roka.watch.certificate.ends.means",
        "From then on every browser warns that the site is not safe, and most people do not get in.",
    ),
    (
        "roka.watch.certificate.ends.first",
        "Put in the new certificate. Where it is renewed by itself, see why that did not happen.",
    ),
    (
        "roka.watch.certificate.over",
        "The certificate of the site has ended",
    ),
    (
        "roka.watch.certificate.over.means",
        "Every browser warns that the site is not safe, and most people do not get in.",
    ),
    (
        "roka.watch.certificate.over.first",
        "Put in a new certificate now.",
    ),
    ("roka.watch.credentials", "The credentials of programs"),
    (
        "roka.watch.credentials.end",
        "The credential {name} of {of} ends in {days} days",
    ),
    (
        "roka.watch.credentials.end.means",
        "From then on that program gets nothing from here and brings nothing in.",
    ),
    (
        "roka.watch.credentials.end.first",
        "Give out a new one and put it into that program before then.",
    ),
    ("roka.watch.errors", "Requests that go wrong"),
    (
        "roka.watch.errors.now",
        "In the last five minutes {failed} of {all} went wrong",
    ),
    (
        "roka.watch.errors.many",
        "Much goes wrong: {failed} of {all} requests in five minutes",
    ),
    (
        "roka.watch.errors.many.means",
        "People are told that something went wrong, and have to try again.",
    ),
    (
        "roka.watch.errors.many.first",
        "Look into the log of the program for what goes wrong. If it began with a new version, go back to the one before.",
    ),
    ("roka.watch.proof", "Whether the audit was altered"),
    (
        "roka.watch.proof.none",
        "Nobody chose anything of it to be proved",
    ),
    (
        "roka.watch.proof.not_yet",
        "It is looked at for the first time within the day",
    ),
    ("roka.watch.proof.now", "Nothing was altered, up to {at}"),
    ("roka.watch.proof.nobody", "nobody known"),
    (
        "roka.watch.proof.gone",
        "A line of the audit is gone: {at}, {what}, {who}. Such places in all: {n}",
    ),
    (
        "roka.watch.proof.gone.means",
        "Somebody has changed the database itself, past the program: what the audit says of that time is not to be relied on.",
    ),
    (
        "roka.watch.proof.gone.first",
        "See who had the logins of the database then, and compare with a backup from before. Then say in the system what it was.",
    ),
    (
        "roka.watch.proof.altered",
        "A line of the audit was altered: {at}, {what}, {who}. Such places in all: {n}",
    ),
    (
        "roka.watch.proof.altered.means",
        "Somebody has changed the database itself, past the program: what the audit says of that time is not to be relied on.",
    ),
    (
        "roka.watch.proof.altered.first",
        "See who had the logins of the database then, and compare with a backup from before. Then say in the system what it was.",
    ),
    (
        "roka.watch.proof.added",
        "A line was put into the audit: {at}, {what}, {who}. Such places in all: {n}",
    ),
    (
        "roka.watch.proof.added.means",
        "Somebody has changed the database itself, past the program: what the audit says of that time is not to be relied on.",
    ),
    (
        "roka.watch.proof.added.first",
        "See who had the logins of the database then, and compare with a backup from before. Then say in the system what it was.",
    ),
    (
        "roka.watch.proof.section_gone",
        "A whole stretch of what proves the audit is gone, before {at}. Such places in all: {n}",
    ),
    (
        "roka.watch.proof.section_gone.means",
        "Somebody has changed the database itself, past the program: what the audit says of that time is not to be relied on.",
    ),
    (
        "roka.watch.proof.section_gone.first",
        "See who had the logins of the database then, and compare with a backup from before. Then say in the system what it was.",
    ),
    (
        "roka.watch.proof.section_altered",
        "What proves the audit was itself altered, at {at}. Such places in all: {n}",
    ),
    (
        "roka.watch.proof.section_altered.means",
        "Somebody has changed the database itself, past the program: what the audit says of that time is not to be relied on.",
    ),
    (
        "roka.watch.proof.section_altered.first",
        "See who had the logins of the database then, and compare with a backup from before. Then say in the system what it was.",
    ),
    (
        "roka.watch.proof.choice",
        "Which of the audit is proved was altered past the program, seen at {at}. Such places in all: {n}",
    ),
    (
        "roka.watch.proof.choice.means",
        "Somebody has changed the database itself, past the program: what the audit says of that time is not to be relied on.",
    ),
    (
        "roka.watch.proof.choice.first",
        "See who had the logins of the database then, and compare with a backup from before. Then say in the system what it was.",
    ),
    (
        "roka.watch.proof.unsent",
        "What proves the audit has not got outside since {at}",
    ),
    (
        "roka.watch.proof.unsent.means",
        "Should somebody alter the database with all it has, that is harder to see.",
    ),
    (
        "roka.watch.proof.unsent.first",
        "See whether the place of the backups can be reached.",
    ),
    ("roka.watch.sign", "The sign of life"),
    (
        "roka.watch.sign.off",
        "It is not turned on: should the program be gone altogether, nobody is told",
    ),
    ("roka.watch.sign.now", "It got through last at {at}"),
    (
        "roka.watch.sign.simulated",
        "It is simulated: should the program be gone altogether, nobody is told",
    ),
    (
        "roka.watch.sign.lost",
        "The sign of life does not get through",
    ),
    (
        "roka.watch.sign.lost.means",
        "Whoever listens to it may take the system for gone, though it runs. Should it be gone, that is not known either.",
    ),
    (
        "roka.watch.sign.lost.first",
        "See whether the address is right and can be reached from this machine.",
    ),
    (
        "roka.files.virus_found",
        "{file} has a virus ({virus}). Nobody can open it.",
    ),
    (
        "roka.files.virus_found_late",
        "{file} has a virus ({virus}), and could be opened from {from} to {to}. Nobody can open it any more. Whoever opened it should have their computer checked.",
    ),
    (
        "roka.files.scanner_wrong",
        "Files are not checked for viruses: ClamAV does not answer. What is sent meanwhile waits, and cannot be opened.",
    ),
    (
        "roka.files.scanner_no_signatures",
        "Files are not checked for viruses: ClamAV has no virus signatures. What is sent meanwhile waits, and cannot be opened.",
    ),
    (
        "roka.files.scanner_limits_not_said",
        "Files are not checked for viruses: ClamAV does not say what it left out, for want of AlertExceedsMax yes in clamd.conf. What is sent meanwhile waits, and cannot be opened.",
    ),
    (
        "roka.files.signatures_old",
        "ClamAV has had no new virus signatures for {n} days: newer viruses are not found.",
    ),
    (
        "roka.hooks.stopped",
        "A webhook has failed for three days on end and is stopped. What changes meanwhile waits for it, and goes once it is on again.",
    ),
    (
        "roka.hooks.stopped.simulated",
        "A webhook has failed for three days on end and is stopped. This is simulated: it is the simulated side that did not take it. What changes meanwhile waits for it, and goes once it is on again.",
    ),
    (
        "roka.assistant.waiting",
        "An assistant asks you to confirm: {what}",
    ),
    ("roka.format.day", "{month} {day}, {year}"),
    (
        "roka.format.months",
        "Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec",
    ),
    ("roka.format.hour", "{hour12}:{minute} {half}"),
    ("roka.format.am", "AM"),
    ("roka.format.pm", "PM"),
    ("roka.format.moment", "{day}, {hour}"),
    ("roka.format.elsewhere", "{said} ({zone})"),
    ("roka.format.money", "{minus}{sign}{number}"),
    (
        "roka.format.signs",
        "AUD A$|BRL R$|CAD CA$|CNY CN¥|EUR €|GBP £|HKD HK$|ILS ₪|INR ₹|JPY ¥|KRW ₩|MXN MX$|NZD NZ$|PHP ₱|TWD NT$|USD $|VND ₫|XAF FCFA|XCD EC$|XCG Cg.|XOF F CFA|XPF CFPF",
    ),
    ("roka.format.point", "."),
    ("roka.format.thousands", ","),
];

pub(crate) const CHINESE: &[(&str, &str)] = &[
    ("roka.nameless", "有人"),
    ("roka.letter.html", LETTER),
    ("roka.letter.register.subject", "{system}：你的账号"),
    (
        "roka.letter.register.text",
        "要在 {system} 注册，请在这里设密码：\n\n{link}\n\n链接一小时内有效。不是你要的，不用理会。",
    ),
    ("roka.letter.invited.subject", "{system}：邀请你加入"),
    (
        "roka.letter.invited.text",
        "有人邀请你加入 {system}。请在这里设密码：\n\n{link}\n\n链接七天内有效。",
    ),
    (
        "roka.letter.invited_for.subject",
        "{system}：邀请你代表{on_behalf_of}加入",
    ),
    (
        "roka.letter.invited_for.text",
        "{system} 邀请你加入，代表{on_behalf_of}办事。请在这里设密码：\n\n{link}\n\n链接七天内有效。",
    ),
    (
        "roka.letter.registered_already.subject",
        "{system}：你已经有账号了",
    ),
    (
        "roka.letter.registered_already.text",
        "有人（多半是你）想用这个地址在 {system} 注册。这个地址已经有账号：直接登录；忘了密码就要一个新的。不是你，不用理会。",
    ),
    ("roka.letter.sign_in.subject", "{system}：登录"),
    (
        "roka.letter.sign_in.text",
        "要登录 {system}，请打开：\n\n{link}\n\n链接只能用一次，十五分钟内有效。不是你要的，不用理会，也不要转给别人：拿到它的人能用你的账号登录。",
    ),
    ("roka.letter.recover.subject", "{system}：设新密码"),
    (
        "roka.letter.recover.text",
        "要在 {system} 设新密码，请打开：\n\n{link}\n\n链接一小时内有效。不是你要的，不用理会，密码不会变。",
    ),
    ("roka.letter.welcome.subject", "{system}：你的账号"),
    (
        "roka.letter.welcome.text",
        "{system} 给你开了账号，登录名是 {login}。请在这里设密码：\n\n{link}\n\n链接七天内有效。",
    ),
    ("roka.letter.change_email.subject", "{system}：确认新邮箱"),
    (
        "roka.letter.change_email.text",
        "要把这个邮箱用作你在 {system} 的账号邮箱，请打开：\n\n{link}\n\n链接一小时内有效。不是你要的，不用理会。",
    ),
    ("roka.letter.password_changed.subject", "{system}：密码改了"),
    (
        "roka.letter.password_changed.text",
        "你在 {system} 的账号密码刚改过。不是你改的，请立刻要一个新密码。",
    ),
    (
        "roka.letter.password_changed_passkeys.subject",
        "{system}：密码改了",
    ),
    (
        "roka.letter.password_changed_passkeys.text",
        "你在 {system} 的账号密码刚改过。不是你改的，请立刻要一个新密码。\n\n不用密码也打得开你账号的通行密钥还有 {passkeys} 把。请去看一眼：在 {at} 登录，打开“我的账号”，不认识的去掉。",
    ),
    (
        "roka.letter.address_given.subject",
        "{system}：这是你的邮箱吗",
    ),
    (
        "roka.letter.address_given.text",
        "{system} 管账号的人把这个邮箱记成了你账号的邮箱。请打开这里，证明它是你的：\n\n{link}\n\n在这以前，不能用它找回账号。链接七天内有效。你在那里没有账号的话，不用理会。",
    ),
    ("roka.letter.email_changed_by.subject", "{system}：邮箱改了"),
    (
        "roka.letter.email_changed_by.text",
        "{by} 给你在 {system} 的账号换了邮箱，不再用这个地址。觉得不对，请联系 {system} 的管理人。",
    ),
    ("roka.letter.email_changed.subject", "{system}：邮箱改了"),
    (
        "roka.letter.email_changed.text",
        "你在 {system} 的账号换了邮箱，不再用这个地址。不是你改的，请联系 {system} 的管理人。",
    ),
    (
        "roka.letter.factor_added.subject",
        "{system}：登录时要验证码了",
    ),
    (
        "roka.letter.factor_added.text",
        "从现在起，登录你在 {system} 的账号还要手机上的验证码。不是你设的，请立刻改密码，并联系 {system} 的管理人。",
    ),
    (
        "roka.letter.factor_removed.subject",
        "{system}：登录时不要验证码了",
    ),
    (
        "roka.letter.factor_removed.text",
        "从现在起，登录你在 {system} 的账号不再要手机上的验证码。不是你关的，请立刻改密码，再把验证码设回来。",
    ),
    (
        "roka.letter.passkey_added.subject",
        "{system}：多了一把通行密钥",
    ),
    (
        "roka.letter.passkey_added.text",
        "你在 {system} 的账号多了一把能登录的通行密钥。不是你加的，请立刻改密码，并去掉那一把。",
    ),
    (
        "roka.letter.passkey_removed.subject",
        "{system}：去掉了一把通行密钥",
    ),
    (
        "roka.letter.passkey_removed.text",
        "你在 {system} 的账号去掉了一把通行密钥，它不能再登录。不是你去掉的，请立刻改密码。",
    ),
    (
        "roka.letter.passkey_copied.subject",
        "{system}：你的通行密钥“{passkey}”可能被复制了",
    ),
    (
        "roka.letter.passkey_copied.text",
        "你的通行密钥“{passkey}”在 {system} 被拒了：它每用一次计一次数，这次的数比上次还小。可能有人手里有一份复制的，也可能已经用它进来过。\n\n换一种办法在 {at} 登录，打开“我的账号”，去掉这一把，把不认识的登录退掉，再把你的设备重新加上。",
    ),
    (
        "roka.letter.passkey_changed.subject",
        "{system}：你的通行密钥“{passkey}”不能用了",
    ),
    (
        "roka.letter.passkey_changed.text",
        "你的通行密钥“{passkey}”在 {system} 被拒了：它能不能复制到别的设备，说的和加的时候不一样。可能是设备升级了，伪造的也会是这样。\n\n换一种办法在 {at} 登录，打开“我的账号”，去掉这一把，再重新加一次。",
    ),
    (
        "roka.letter.key_added.subject",
        "{system}：你的账号发出了一个令牌",
    ),
    (
        "roka.letter.key_added.text",
        "你在 {system} 的账号刚发出一个给脚本用的令牌：拿到它的人能做你能做的事。不是你发的，请到 {at} 登录，打开“我的账号”把它作废，并且立刻改密码。",
    ),
    (
        "roka.letter.login_tied.subject",
        "{system}：多了一种别家登录",
    ),
    (
        "roka.letter.login_tied.text",
        "从现在起，用别家的账号也能登录你在 {system} 的账号。不是你绑的，请立刻改密码，并解除那一家。",
    ),
    (
        "roka.letter.login_untied.subject",
        "{system}：解除了一种别家登录",
    ),
    (
        "roka.letter.login_untied.text",
        "你在 {system} 的账号解除了一家别家登录，它不能再登录。不是你解除的，请立刻改密码。",
    ),
    (
        "roka.letter.number_added.subject",
        "{system}：能用手机号登录了",
    ),
    (
        "roka.letter.number_added.text",
        "从现在起，发到一个手机号的验证码也能登录你在 {system} 的账号。不是你加的，请立刻改密码，并去掉那个号码。",
    ),
    (
        "roka.letter.number_removed.subject",
        "{system}：不能再用手机号登录了",
    ),
    (
        "roka.letter.number_removed.text",
        "你在 {system} 的账号去掉了手机号，或者别人证明了这个号码现在是他的：它不能再登录你的账号。不是你预料的，请立刻改密码，并问运营商这个号码在谁手里。",
    ),
    (
        "roka.text.sign_in_code",
        "{code} 是你登录 {system} 的验证码，5 分钟内有效。谁来要都不要给。",
    ),
    (
        "roka.text.number_code",
        "{code} 是在 {system} 使用这个手机号的验证码，5 分钟内有效。谁来要都不要给。",
    ),
    (
        "roka.text.number_gone",
        "这个手机号不能再登录 {system} 的账号了。不是你改的，请登录后立刻改密码。",
    ),
    ("roka.notices.gathered", "十分钟内同类的又来了 {count} 条："),
    ("roka.reminders.gathered", "同类的有 {count} 件等着你："),
    ("roka.notices.more", "还有 {count} 条，在通知里看"),
    ("roka.reminders.more", "还有 {count} 件，在通知里看"),
    (
        "roka.notices.address_bounced",
        "寄到 {address} 的信被退回，以后不再寄到这里。请给账号换一个邮箱。",
    ),
    (
        "roka.accounts.username_set",
        "{by} 改了你的登录名，以后用 {now} 登录",
    ),
    (
        "roka.accounts.email_set",
        "{by} 把你账号的邮箱改成了 {now}。已往那里寄了一封信，打开信里的链接，证明它是你的",
    ),
    (
        "roka.accounts.number_set",
        "{by} 改了你账号的手机号。你证明它是你的以后，才能用它登录",
    ),
    (
        "roka.accounts.looked_at",
        "{by} 正以你的身份看这个系统，到 {until} 为止，只能看，不能改。原因：{why}",
    ),
    (
        "roka.accounts.looks",
        "{by} 正以 {as} 的身份看这个系统，到 {until} 为止。原因：{why}",
    ),
    (
        "roka.watch.wrong",
        "{what}\n从 {since} 起。\n\n有什么影响：{means}\n先做什么：{first}",
    ),
    ("roka.watch.over", "已经好了：{what}\n这件事从 {since} 起。"),
    ("roka.watch.unseen", "看不了：{what}"),
    ("roka.watch.simulated", "{what}（这是模拟的）"),
    (
        "roka.watch.unseen.means",
        "它要是出了事，这期间没有人会知道。",
    ),
    (
        "roka.watch.unseen.first",
        "看程序的日志是为什么；系统状况那里也写着原话。",
    ),
    ("roka.watch.disk", "盘还剩多少"),
    (
        "roka.watch.disk.now",
        "还剩 {percent}%（{left} GB）：{holds}",
    ),
    (
        "roka.watch.disk.not_seen",
        "这里看不到盘：附件在桶里，也没有写数据库在哪块盘上（APP_DATABASE_DISK）",
    ),
    ("roka.watch.disk.of_database", "数据库那块盘"),
    ("roka.watch.disk.of_files", "附件那块盘"),
    ("roka.watch.disk.of_most", "数据库最多能长到的大小"),
    (
        "roka.watch.disk.low",
        "快没有地方了：{holds}只剩 {percent}%（{left} GB）",
    ),
    (
        "roka.watch.disk.low.means",
        "满了以后，谁都存不了东西，系统等于停了。",
    ),
    (
        "roka.watch.disk.low.first",
        "清出地方，或换大的盘。不要自己动手删数据库文件夹里的东西。",
    ),
    ("roka.watch.fills", "盘什么时候会满"),
    (
        "roka.watch.fills.now",
        "照最近一周的涨法，大约 {days} 天以后满",
    ),
    ("roka.watch.fills.not_so", "没有在涨，或者还没看满三天"),
    ("roka.watch.fills.soon", "大约 {days} 天以后会满：{holds}"),
    (
        "roka.watch.fills.soon.means",
        "现在一切照常；满了以后谁都存不了东西。",
    ),
    (
        "roka.watch.fills.soon.first",
        "看是什么涨得这么快，趁早换大的盘。",
    ),
    ("roka.watch.database", "数据库"),
    (
        "roka.watch.database.now",
        "连接用了 {used} 个，最多 {most} 个",
    ),
    (
        "roka.watch.database.connections",
        "数据库的连接快用完了：最多 {most} 个，用了 {used} 个",
    ),
    (
        "roka.watch.database.connections.means",
        "用完以后，页面打不开，或者要等很久。",
    ),
    (
        "roka.watch.database.connections.first",
        "看还有谁在用这个数据库，是不是多开了几份程序。",
    ),
    (
        "roka.watch.database.transaction",
        "数据库里有一件事开着超过 {minutes} 分钟没有结束",
    ),
    (
        "roka.watch.database.transaction.means",
        "别人可能要等它；数据库也会比平常涨得快。",
    ),
    (
        "roka.watch.database.transaction.first",
        "看是不是有人在数据库里手工查东西没关。不是的话，找人少的时候重启程序。",
    ),
    ("roka.watch.replica", "数据库的副本"),
    ("roka.watch.replica.none", "没有副本"),
    ("roka.watch.replica.now", "跟得上"),
    (
        "roka.watch.replica.behind",
        "数据库的副本落后了 {minutes} 分钟",
    ),
    (
        "roka.watch.replica.behind.means",
        "报表和导出先改读主库，大家会觉得慢一点。这时主库要是坏了，最后这一段不在副本里。",
    ),
    (
        "roka.watch.replica.behind.first",
        "看副本那台机器是不是太忙，或者网络太慢。",
    ),
    ("roka.watch.replica.away", "连不上数据库的副本"),
    (
        "roka.watch.replica.away.means",
        "报表和导出先改读主库，大家会觉得慢一点。",
    ),
    (
        "roka.watch.replica.away.first",
        "看副本那台机器开着没有、连不连得上。",
    ),
    ("roka.watch.waits", "后台该做的事"),
    ("roka.watch.waits.long", "后台的事没有人做：{n} 件在等"),
    (
        "roka.watch.waits.long.means",
        "信、通知、导出这些会晚到，或者一直不来。",
    ),
    (
        "roka.watch.waits.long.first",
        "看程序是不是都开着，是不是有一件很久的事占着地方。",
    ),
    ("roka.watch.machines", "只有某几台机器能做的事"),
    (
        "roka.watch.machines.nobody",
        "没有机器接“{work}”这一类：{n} 件在等",
    ),
    (
        "roka.watch.machines.nobody.means",
        "事情没有丢，有一台接了就马上开始。",
    ),
    (
        "roka.watch.machines.nobody.first",
        "到“机器”里，让一台做得了的接它。",
    ),
    ("roka.watch.programs", "旁边的程序"),
    ("roka.watch.programs.none", "没有登记旁边的程序。"),
    ("roka.watch.programs.failing", "{program} 起不来"),
    (
        "roka.watch.programs.failing.means",
        "它连着倒了三次以上，系统隔一阵再试；要用它的事都在等。",
    ),
    (
        "roka.watch.programs.failing.first",
        "到“机器”里看它为什么起不来，修好以后按“现在就开”。",
    ),
    ("roka.watch.programs.memory", "内存不够开 {program}"),
    (
        "roka.watch.programs.memory.means",
        "它该开着，现在开不了；要用它的事都在等。",
    ),
    (
        "roka.watch.programs.memory.first",
        "到“机器”里关掉别的程序，或让旁边的程序多用些内存。",
    ),
    (
        "roka.watch.programs.nobody",
        "没有机器能开 {program}：{n} 件在等",
    ),
    (
        "roka.watch.programs.nobody.means",
        "事情没有丢，有一台开了它就马上开始。",
    ),
    (
        "roka.watch.programs.nobody.first",
        "看它在哪台装了，再到“机器”里看那台最多开几份。",
    ),
    ("roka.watch.stopped", "停下的事"),
    (
        "roka.watch.stopped.some",
        "后台有事做不成，停下来等人看：{n} 件",
    ),
    (
        "roka.watch.stopped.some.means",
        "系统不会自己再试；该接着发生的事没有发生。",
    ),
    (
        "roka.watch.stopped.some.first",
        "看写着为什么，处理好以后再来一次。",
    ),
    ("roka.watch.rounds", "到点做的事"),
    (
        "roka.watch.rounds.failing",
        "有一件到点该做的事，一直做不成",
    ),
    (
        "roka.watch.rounds.failing.means",
        "系统会自己再试；做成以前，它管的那件事停着。",
    ),
    (
        "roka.watch.rounds.failing.first",
        "看是哪一件、为什么；是外面的东西坏了，就去那边处理。",
    ),
    ("roka.watch.mail", "寄信"),
    ("roka.watch.mail.none", "这里没有设邮件"),
    (
        "roka.watch.mail.simulated",
        "信是模拟的：没有一封真的寄到谁那里",
    ),
    ("roka.watch.mail.stuck", "信寄不出去：{n} 封在等"),
    (
        "roka.watch.mail.stuck.means",
        "等着收信的人收不到：设密码的链接、通知。寄得出去以后会补寄。",
    ),
    (
        "roka.watch.mail.stuck.first",
        "看邮件服务器连不连得上、它的密码是不是换过。",
    ),
    ("roka.watch.hooks", "Webhook"),
    ("roka.watch.hooks.failing", "{to} 收不到这边的消息"),
    (
        "roka.watch.hooks.failing.means",
        "这边改了什么，那边不知道。系统会自己再试，通了以后补送。",
    ),
    (
        "roka.watch.hooks.failing.first",
        "问管那个系统的人：是不是停了，地址是不是换了。",
    ),
    (
        "roka.watch.hooks.stopped",
        "往 {to} 送的消息停了：一直送不到",
    ),
    (
        "roka.watch.hooks.stopped.means",
        "这边改了什么，那边不知道；系统不再自己试。",
    ),
    (
        "roka.watch.hooks.stopped.first",
        "那边修好以后，在这里重新打开，漏掉的会补送。",
    ),
    (
        "roka.watch.hooks.stuck",
        "别的系统送来的消息处理不了：{n} 件",
    ),
    ("roka.watch.hooks.stuck.means", "它们说的事，这边还没有做。"),
    (
        "roka.watch.hooks.stuck.first",
        "看写着为什么，处理好以后再做一次。",
    ),
    ("roka.watch.sources", "别的数据库"),
    ("roka.watch.sources.none", "没有用到"),
    ("roka.watch.sources.now", "都连得上：{n} 个"),
    ("roka.watch.sources.away", "连不上数据库 {name}"),
    (
        "roka.watch.sources.away.means",
        "要从那里查的、要写到那里的，暂时都不行；别的照常，好了会自己接着做。",
    ),
    (
        "roka.watch.sources.away.first",
        "问管那个数据库的人：它在不在运行，地址或密码有没有换过。",
    ),
    (
        "roka.watch.sources.unfit",
        "数据库 {name} 和说好的不一样：{tables}",
    ),
    (
        "roka.watch.sources.unfit.means",
        "用到这几张表的地方都用不了，要等它们改回来。",
    ),
    (
        "roka.watch.sources.unfit.first",
        "问管那个数据库的人改了什么：少了表、少了列，或收回了权限。",
    ),
    ("roka.watch.streams", "消息系统"),
    ("roka.watch.streams.none", "这里没有接"),
    ("roka.watch.streams.late", "给别的系统的消息送不出去"),
    (
        "roka.watch.streams.late.means",
        "这边改了什么，那边不知道。通了以后会补送。",
    ),
    (
        "roka.watch.streams.late.first",
        "看消息系统（APP_STREAMS_URL）开着没有、连不连得上。",
    ),
    ("roka.watch.cold", "放旧数据的便宜地方"),
    ("roka.watch.cold.none", "这里没有设"),
    (
        "roka.watch.cold.now",
        "那里有 {files} 个附件、{packs} 包旧数据",
    ),
    ("roka.watch.cold.away", "放旧数据的便宜地方连不上"),
    (
        "roka.watch.cold.away.means",
        "放在那里的旧附件、旧记录暂时打不开，也搬不过去新的。别的一切照常。",
    ),
    (
        "roka.watch.cold.away.first",
        "看那块盘挂上没有，或者那个存储服务开着没有、连不连得上。",
    ),
    (
        "roka.watch.cold.wrong",
        "放在便宜地方的旧数据少了或坏了：{n} 包",
    ),
    (
        "roka.watch.cold.wrong.means",
        "里面的旧记录打不开，取回来才行。",
    ),
    (
        "roka.watch.cold.wrong.first",
        "从备份取回来，再查那块盘或那个存储出了什么事。",
    ),
    ("roka.watch.certificate", "网站的证书"),
    ("roka.watch.certificate.none", "网站的地址不是 https"),
    (
        "roka.watch.certificate.not_reached",
        "从这里打不开网站的地址，看不到证书",
    ),
    ("roka.watch.certificate.now", "还有 {days} 天到期"),
    (
        "roka.watch.certificate.ends",
        "网站的证书 {days} 天以后到期",
    ),
    (
        "roka.watch.certificate.ends.means",
        "到期以后，浏览器会说这个网站不安全，多数人进不来。",
    ),
    (
        "roka.watch.certificate.ends.first",
        "换上新的证书；本来会自动换的，看为什么没有换成。",
    ),
    ("roka.watch.certificate.over", "网站的证书已经过期"),
    (
        "roka.watch.certificate.over.means",
        "浏览器说这个网站不安全，多数人进不来。",
    ),
    ("roka.watch.certificate.over.first", "现在就换上新的证书。"),
    ("roka.watch.credentials", "程序的凭证"),
    (
        "roka.watch.credentials.end",
        "程序 {of} 的凭证“{name}” {days} 天以后到期",
    ),
    (
        "roka.watch.credentials.end.means",
        "到期以后，那个程序取不到这边的东西，也送不进来。",
    ),
    (
        "roka.watch.credentials.end.first",
        "到期以前发一个新的，换到那个程序里。",
    ),
    ("roka.watch.errors", "出错"),
    (
        "roka.watch.errors.now",
        "最近 5 分钟 {all} 次请求，出错 {failed} 次",
    ),
    (
        "roka.watch.errors.many",
        "很多操作在出错：5 分钟里 {all} 次，错了 {failed} 次",
    ),
    (
        "roka.watch.errors.many.means",
        "用的人看到“出错了”，要再试一次，或者根本做不了。",
    ),
    (
        "roka.watch.errors.many.first",
        "看程序的日志错在哪。换了新版本才开始的，先退回上一版。",
    ),
    ("roka.watch.proof", "操作记录有没有被改过"),
    ("roka.watch.proof.none", "还没有选要核对哪几种"),
    ("roka.watch.proof.not_yet", "一天以内头一次核对"),
    ("roka.watch.proof.now", "到 {at} 都没有被改过"),
    ("roka.watch.proof.nobody", "不知道是谁"),
    (
        "roka.watch.proof.gone",
        "操作记录少了一行：{at}，{what}，{who}。这样的一共 {n} 处",
    ),
    (
        "roka.watch.proof.gone.means",
        "有人绕过程序直接改了数据库，那段时间的操作记录不能全信。",
    ),
    (
        "roka.watch.proof.gone.first",
        "先查那段时间谁拿着数据库的登录，和以前的备份比一比；查清了，在操作记录那里点知道了。",
    ),
    (
        "roka.watch.proof.altered",
        "操作记录有一行被改过：{at}，{what}，{who}。这样的一共 {n} 处",
    ),
    (
        "roka.watch.proof.altered.means",
        "有人绕过程序直接改了数据库，那段时间的操作记录不能全信。",
    ),
    (
        "roka.watch.proof.altered.first",
        "先查那段时间谁拿着数据库的登录，和以前的备份比一比；查清了，在操作记录那里点知道了。",
    ),
    (
        "roka.watch.proof.added",
        "操作记录多了一行假的：{at}，{what}，{who}。这样的一共 {n} 处",
    ),
    (
        "roka.watch.proof.added.means",
        "有人绕过程序直接改了数据库，那段时间的操作记录不能全信。",
    ),
    (
        "roka.watch.proof.added.first",
        "先查那段时间谁拿着数据库的登录，和以前的备份比一比；查清了，在操作记录那里点知道了。",
    ),
    (
        "roka.watch.proof.section_gone",
        "核对操作记录用的一段不见了，在 {at} 以前。这样的一共 {n} 处",
    ),
    (
        "roka.watch.proof.section_gone.means",
        "有人绕过程序直接改了数据库，那段时间的操作记录不能全信。",
    ),
    (
        "roka.watch.proof.section_gone.first",
        "先查那段时间谁拿着数据库的登录，和以前的备份比一比；查清了，在操作记录那里点知道了。",
    ),
    (
        "roka.watch.proof.section_altered",
        "核对操作记录用的一段被改过，在 {at}。这样的一共 {n} 处",
    ),
    (
        "roka.watch.proof.section_altered.means",
        "有人绕过程序直接改了数据库，那段时间的操作记录不能全信。",
    ),
    (
        "roka.watch.proof.section_altered.first",
        "先查那段时间谁拿着数据库的登录，和以前的备份比一比；查清了，在操作记录那里点知道了。",
    ),
    (
        "roka.watch.proof.choice",
        "要核对哪几种，被人绕过程序改过，{at} 看见的。这样的一共 {n} 处",
    ),
    (
        "roka.watch.proof.choice.means",
        "有人绕过程序直接改了数据库，那段时间的操作记录不能全信。",
    ),
    (
        "roka.watch.proof.choice.first",
        "先查那段时间谁拿着数据库的登录，和以前的备份比一比；查清了，在操作记录那里点知道了。",
    ),
    (
        "roka.watch.proof.unsent",
        "核对操作记录用的那一份，从 {at} 起没有送到外面",
    ),
    (
        "roka.watch.proof.unsent.means",
        "有人连数据库一起改时，会更难看出来。",
    ),
    (
        "roka.watch.proof.unsent.first",
        "看放备份的那一处连不连得上。",
    ),
    ("roka.watch.sign", "报平安"),
    ("roka.watch.sign.off", "没有开：程序整个停了，不会有人知道"),
    ("roka.watch.sign.now", "上次报到是 {at}"),
    (
        "roka.watch.sign.simulated",
        "是模拟的，没有真的报：程序整个停了，不会有人知道",
    ),
    ("roka.watch.sign.lost", "报平安报不过去"),
    (
        "roka.watch.sign.lost.means",
        "收平安的那边可能以为系统停了，其实开着；真停了，那边也分不出来。",
    ),
    (
        "roka.watch.sign.lost.first",
        "看地址对不对，从这台机器连不连得上。",
    ),
    (
        "roka.files.virus_found",
        "{file} 查出了病毒（{virus}），谁都打不开它。",
    ),
    (
        "roka.files.virus_found_late",
        "{file} 查出了病毒（{virus}）。{from} 到 {to} 之间它能打开，现在谁都打不开了。这段时间打开过它的，电脑要查一遍。",
    ),
    (
        "roka.files.scanner_wrong",
        "没法给文件查病毒：ClamAV 没有回答。这期间传来的先等着，查完才能打开。",
    ),
    (
        "roka.files.scanner_no_signatures",
        "没法给文件查病毒：ClamAV 没有病毒库。这期间传来的先等着，查完才能打开。",
    ),
    (
        "roka.files.scanner_limits_not_said",
        "没法给文件查病毒：ClamAV 没查完的不说，clamd.conf 里要写 AlertExceedsMax yes。这期间传来的先等着，查完才能打开。",
    ),
    (
        "roka.files.signatures_old",
        "ClamAV 的病毒库已经 {n} 天没更新，新出的病毒查不出来。",
    ),
    (
        "roka.hooks.stopped",
        "一个 Webhook 连着三天发不出去，已经停用。这期间的变化先存着，重新打开后补发。",
    ),
    (
        "roka.hooks.stopped.simulated",
        "一个 Webhook 连着三天发不出去，已经停用。这是模拟的：不收的是模拟的那一边。这期间的变化先存着，重新打开后补发。",
    ),
    ("roka.assistant.waiting", "AI 助手请你确认：{what}"),
    ("roka.format.day", "{year}年{month}月{day}日"),
    ("roka.format.months", "1|2|3|4|5|6|7|8|9|10|11|12"),
    ("roka.format.hour", "{hour}:{minute}"),
    ("roka.format.am", "上午"),
    ("roka.format.pm", "下午"),
    ("roka.format.moment", "{day} {hour}"),
    ("roka.format.elsewhere", "{said}（{zone}）"),
    ("roka.format.money", "{minus}{sign}{number}"),
    (
        "roka.format.signs",
        "AUD AU$|BRL R$|CAD CA$|CNY ¥|EUR €|GBP £|HKD HK$|ILS ₪|INR ₹|JPY JP¥|KRW ₩|MXN MX$|NZD NZ$|TWD NT$|USD US$|VND ₫|XAF FCFA|XCD EC$|XCG Cg.|XOF F CFA|XPF CFPF",
    ),
    ("roka.format.point", "."),
    ("roka.format.thousands", ","),
];
