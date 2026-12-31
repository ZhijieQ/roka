//! Values a system is made of: ids in the order they were made, money, quantities with their units, the numbers on papers, the one clock.

mod clock;
mod decimal;
mod id;
mod money;
mod quantity;
mod serial;

pub use clock::{Backward, Clock};
pub use decimal::{Decimal, NoDecimal};
pub use id::{least, made};
pub use money::{Each, Money, NOT_CONFIGURED, NoRate, Other, Rate, decimals, is_currency};
pub use quantity::{Quantity, Rounding, Same, Unfit, Units, is_unit};
pub use serial::{NoSerial, Serial};
