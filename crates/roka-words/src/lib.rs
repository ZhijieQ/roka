//! What the program itself says to people (letters, notices) in their language. Each text has a key (`roka.letter.recover.subject`)
//! and a text for each language, with `{name}` where something goes in. Roka brings its own in English and Chinese; a system adds
//! its own, and puts its words in place of Roka's under the same key. What somebody gets is in the language of his account, else in
//! the one he asked in, else in the deployment's (APP_LANGUAGE); a key that has no text there is said in English, and where there is
//! none at all, as the key itself, so that it is seen at once. Every text may say `{system}`: what the system is called, the words of
//! [`SYSTEM`], which are its own name where it has none. How many there are decides the words where the language has it so
//! (`{n, plural, one {# day} other {# days}}`, as the usual tools for texts write it).

mod words;
mod words_of_roka;
mod written;

pub use words::{LETTER, SYSTEM, Text, Words, escape};
pub use written::To;
