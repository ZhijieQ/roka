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
        "roka.old.pack_wrong",
        "{n} packs of old data are missing in their cheaper place, or damaged. What is in them cannot be opened until a backup has put them right.",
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
        "roka.old.pack_wrong",
        "放在便宜那一处的旧数据，有 {n} 包少了或坏了。里面的暂时打不开，要从备份取回来。",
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
