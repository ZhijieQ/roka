use std::sync::atomic::{AtomicU32, Ordering};

use jiff::Timestamp;
use uuid::Uuid;

/// A new id made at a moment of the program's clock (UUID version 7): ids are in the order of their moments, to the
/// microsecond, and within one in the order in which this program made them. What is listed by its time is listed by its id.
pub fn made(at: Timestamp) -> Uuid {
    static MADE: AtomicU32 = AtomicU32::new(0);
    let nth = u64::from(MADE.fetch_add(1, Ordering::Relaxed));
    let (_, chance) = Uuid::new_v4().as_u64_pair();
    let rest = u64::try_from(at.subsec_nanosecond() % 1_000_000).unwrap_or_default() / 1000;
    Uuid::from_u64_pair(
        millis(at) << 16 | 0x7 << 12 | rest,
        0b10 << 62 | nth << 30 | chance & 0x3fff_ffff,
    )
}

/// Below every id made at this moment or later and above every one made before its millisecond.
pub fn least(at: Timestamp) -> Uuid {
    Uuid::from_u64_pair(millis(at) << 16, 0)
}

/// Since 1970; nothing was made before.
fn millis(at: Timestamp) -> u64 {
    u64::try_from(at.as_millisecond()).unwrap_or_default()
}

#[cfg(test)]
mod made {
    use super::*;

    #[test]
    fn ids_are_in_the_order_of_their_moments() {
        let at: Timestamp = "2026-04-30T23:59:59.999123Z".parse().unwrap();
        let next: Timestamp = "2026-05-01T00:00:00Z".parse().unwrap();
        let ids = [
            made(at),
            made(at),
            made("2026-04-30T23:59:59.999124Z".parse().unwrap()),
            made(next),
        ];
        assert!(ids.is_sorted(), "{ids:?}");
        assert!(ids[2] < least(next) && least(next) <= ids[3]);
        assert_eq!(ids[0].get_version_num(), 7);
        assert_eq!(ids[0].get_variant(), uuid::Variant::RFC4122);
    }
}
