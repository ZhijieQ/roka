//! Keeps the program on its feet when too much is asked of it ([`Gate`]) and others from being asked too much when they
//! are down ([`Breaker`]). Both were chosen among those of go-zero, Kratos, Netflix and Google SRE by putting them through the same scenes.
//! Counts what each asks for ([`Rates`]). And keeps what nobody may read or change: seals, signatures, and the keys to them ([`Keys`]).

mod breaker;
mod der;
mod gate;
mod keys;
mod proof;
mod rate;
mod stream;

pub use breaker::Breaker;
pub use der::der;
pub use gate::{Busy, Gate, Pass, What};
pub use keys::{Keys, MARK, Place, Purpose, Shut};
pub use proof::{ProofKey, chance};
pub use rate::Rates;
pub use stream::{Opening, Sealing, Unsealed};

use std::sync::{Mutex, MutexGuard, PoisonError};

/// The id of what goes by a name and is kept sealed, worked out of that name: what is sealed is bound to an id, and whoever looks it
/// up by its name has it at once. `what` says what kind of thing it is.
pub fn id_of_name(what: &str, name: &str) -> uuid::Uuid {
    id_of_print(&print_of([format!("roka {what} {name}").as_bytes()]))
}

/// The SHA-256 of all of these, one behind the other.
pub fn print_of<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> [u8; 32] {
    let mut print = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    for part in parts {
        print.update(part);
    }
    let mut bytes = [0; 32];
    bytes.copy_from_slice(print.finish().as_ref());
    bytes
}

/// As much of a print as an id holds.
pub fn id_of_print(print: &[u8; 32]) -> uuid::Uuid {
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&print[..16]);
    uuid::Uuid::from_bytes(bytes)
}

/// What is kept under these locks is whole after every statement, so one who panicked holding it leaves nothing half done.
fn lock<T>(it: &Mutex<T>) -> MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}
