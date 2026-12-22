//! Every test that goes through the public face of Roka, as one program: the crates, and the two examples as their users see
//! them. Tests that need what is private to a crate stay in it. One program links its dependencies once, where a program for each
//! file would link them again and again; nextest still runs each test by itself and picks them by name (`shop::`, `guard::`).

mod along;
mod brokers;
mod clocks;
mod database;
mod defaults;
mod doors;
mod each;
mod elsewhere;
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
mod partners;
mod people;
mod queue;
mod readings;
mod sent;
mod shop;
mod switch;
mod texts;
mod through;
mod told;
mod tried;
mod weighed;
mod which;
mod work_days;
