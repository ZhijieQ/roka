//! The tests that go through the public face of Roka, in four programs: those that work in the example shop (`of_the_shop`),
//! those about claims that somebody stands in for (`of_claims`), those that call by gRPC with what others wrote (`../grpc`), and here
//! the rest. As one it took nearly 5 GB to compile. A new file is named in the one whose modules it leans on, else here; nextest
//! picks tests by name in all of them (`shop::`, `guard::`).

// What makes the features of the libraries the same for every build; nothing of it is called.
use roka_hack as _;

mod brokers;
mod common;
mod deadlines;
mod defaults;
mod directory;
mod each;
mod feeds;
mod forms;
mod from_next;
mod front_page;
mod given_up;
mod glances;
mod heard;
mod keys;
mod labels;
mod looked_after;
mod meant;
mod meets;
mod named;
mod numbered;
mod ordered;
mod outside;
mod own;
mod put_out;
mod queue;
mod quiet;
mod readings;
mod sealed;
mod sources;
mod telling;
mod tokens;
mod told;
mod until;
mod views;
mod watched;
mod which;
mod work_days;
mod wrong;

use common::{none_begins, none_begins_with_a_database};
