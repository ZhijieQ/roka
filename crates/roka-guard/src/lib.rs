//! Keeps the program on its feet when too much is asked of it ([`Gate`]) and others from being asked too much when they
//! are down ([`Breaker`]). Both were chosen among those of go-zero, Kratos, Netflix and Google SRE by putting them through the same scenes.
//! And keeps what nobody may read or change: seals, signatures, and the keys to them ([`Keys`]).

mod breaker;
mod gate;
mod keys;
mod stream;

pub use breaker::Breaker;
pub use gate::{Busy, Gate, Pass, What};
pub use keys::{Keys, Marks, Place, Purpose, Shut};
pub use stream::{Opening, Sealing, Unsealed};

use std::sync::{Mutex, MutexGuard, PoisonError};

/// What is kept under these locks is whole after every statement, so one who panicked holding it leaves nothing half done.
fn lock<T>(it: &Mutex<T>) -> MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}
