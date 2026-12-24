//! Every test that goes through the public face of Roka, as one program: the crates, and the two examples as their users see
//! them. Tests that need what is private to a crate stay in it. One program links its dependencies once, where a program for each
//! file would link them again and again; nextest still runs each test by itself and picks them by name (`shop::`, `guard::`).

// What makes the features of the libraries the same for every build; nothing of it is called.
use roka_hack as _;

mod along;
mod batches;
mod brokers;
mod clock;
mod clocks;
mod database;
mod deadlines;
mod defaults;
mod described;
mod doors;
mod each;
mod elsewhere;
mod exported;
mod feeds;
mod given_up;
mod gone;
mod guard;
mod handed;
mod heard;
mod kept;
mod keys;
mod left;
mod load;
mod made;
mod meets;
mod named;
mod numbered;
mod opened;
mod ordered;
mod partners;
mod passkeys;
mod paused;
mod people;
mod pictured;
mod programs;
mod queue;
mod readings;
mod said;
mod sealed;
mod seeds;
mod sent;
mod shop;
mod stand_in;
mod switch;
mod tables;
mod texts;
mod through;
mod tokens;
mod told;
mod tried;
mod vouched;
mod waiting;
mod ways_in;
mod weighed;
mod whenever;
mod which;
mod work_days;
