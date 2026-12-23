#![allow(
    clippy::unwrap_used,
    reason = "a test stops where something is not as it should be"
)]

use roka_guard::{Keys, Place, Purpose, Shut, Unsealed};
use uuid::Uuid;

const ONE: &str = "1:1111111111111111111111111111111111111111111111111111111111111111";
const TWO: &str = "2:2222222222222222222222222222222222222222222222222222222222222222";

const NUMBER: Place = Place {
    purpose: Purpose::Field,
    table: "people.card",
    id: "id",
    column: "number",
    marked: true,
};
const ANN: Uuid = Uuid::from_u128(1);
const BOB: Uuid = Uuid::from_u128(2);

fn keys(all: &[&str]) -> Keys {
    let keys = Keys::read(&all.join(",")).unwrap();
    keys.keeps(&[NUMBER]);
    keys
}

#[test]
fn what_was_sealed_before_and_after_a_change_opens() {
    let old = keys(&[ONE]).seal(&NUMBER, ANN, b"4711").unwrap();
    assert!(!old.windows(4).any(|w| w == b"4711"));
    let both = keys(&[TWO, ONE]);
    let new = both.seal(&NUMBER, ANN, b"4711").unwrap();
    assert!(new.starts_with(&both.begins()) && !old.starts_with(&both.begins()));
    for sealed in [&old, &new] {
        assert_eq!(both.open(&NUMBER, ANN, sealed).unwrap(), b"4711");
    }
    let only = keys(&[TWO]);
    assert_eq!(only.open(&NUMBER, ANN, &new).unwrap(), b"4711");
    assert_eq!(
        only.open(&NUMBER, ANN, &old),
        Err(Shut::Key(NUMBER, "1".to_owned()))
    );
    // Called the same, but another key.
    let other = keys(&["1:3333333333333333333333333333333333333333333333333333333333333333"]);
    assert_eq!(other.open(&NUMBER, ANN, &old), Err(Shut::Spoilt(NUMBER)));
}

#[test]
fn it_opens_only_where_it_was_sealed_and_as_it_was() {
    let keys = keys(&[ONE]);
    let sealed = keys.seal(&NUMBER, ANN, b"4711").unwrap();
    assert_ne!(sealed, keys.seal(&NUMBER, ANN, b"4711").unwrap());
    let elsewhere = [
        Place {
            column: "pin",
            ..NUMBER
        },
        Place {
            table: "people.person",
            ..NUMBER
        },
        Place {
            purpose: Purpose::SecondFactor,
            ..NUMBER
        },
    ];
    assert!(keys.open(&NUMBER, BOB, &sealed).is_err(), "in another row");
    for at in elsewhere {
        assert!(keys.open(&at, ANN, &sealed).is_err(), "{at:?}");
    }
    for nth in 0..sealed.len() {
        let mut changed = sealed.clone();
        changed[nth] ^= 1;
        assert!(keys.open(&NUMBER, ANN, &changed).is_err(), "byte {nth}");
        assert!(
            keys.open(&NUMBER, ANN, &sealed[..nth]).is_err(),
            "cut at {nth}"
        );
    }
}

#[test]
fn nothing_is_sealed_where_nobody_would_look_for_it() {
    let keys = Keys::read(ONE).unwrap();
    assert_eq!(keys.seal(&NUMBER, ANN, b"x"), Err(Shut::Place(NUMBER)));
    keys.keeps(&[NUMBER]);
    keys.keeps(&[NUMBER]);
    assert!(keys.seal(&NUMBER, ANN, b"x").is_ok());
    assert_eq!(keys.places(), [NUMBER]);
}

#[test]
fn a_mark_finds_the_same_however_it_is_written() {
    let (old, both) = (keys(&[ONE]), keys(&[TWO, ONE]));
    let mark = old.mark(&NUMBER, "11010X 1234");
    assert_eq!(mark, old.mark(&NUMBER, " 11010x1234 "));
    assert_ne!(mark, old.mark(&NUMBER, "11010x1235"));
    assert_ne!(
        mark,
        old.mark(
            &Place {
                table: "people.person",
                ..NUMBER
            },
            "11010x1234"
        )
    );
    // Found by the old key until it is marked anew.
    assert_ne!(mark, both.mark(&NUMBER, "11010x1234"));
    assert_eq!(
        both.marks(&NUMBER, "11010x1234"),
        [both.mark(&NUMBER, "11010x1234"), mark]
    );
}

#[test]
fn what_is_lent_and_signed_comes_back_as_what_it_was() {
    let (old, both, new) = (keys(&[ONE]), keys(&[TWO, ONE]), keys(&[TWO]));
    let lent = old.lend("away", b"next").unwrap();
    assert_eq!(both.back("away", &lent).unwrap(), b"next");
    assert!(both.back("other", &lent).is_none() && new.back("away", &lent).is_none());
    assert!(old.back("away", &lent[1..]).is_none() && old.back("away", "").is_none());
    let signature = old.sign("link", b"/a?until=5");
    assert!(both.signed("link", b"/a?until=5", &signature));
    for (what, said, signature) in [
        ("link", &b"/a?until=6"[..], signature.as_str()),
        ("cursor", b"/a?until=5", &signature),
        ("lin", b"k/a?until=5", &signature),
        ("link", b"/a?until=5", &signature[1..]),
        ("link", b"/a?until=5", "1."),
        ("link", b"/a?until=5", ""),
    ] {
        assert!(!both.signed(what, said, signature), "{what} {signature}");
    }
    assert!(!new.signed("link", b"/a?until=5", &signature));
}

#[test]
fn what_is_wrong_with_the_keys_is_told_without_them() {
    let twice = format!("{ONE},{ONE}");
    let same = format!("{ONE},3{}", &ONE[1..]);
    for (said, why) in [
        ("", "name:key"),
        (&ONE[2..], "name:key"),
        ("one two:11", "is called"),
        ("a-name-of-seventeen:11", "is called"),
        ("1:1234", "64 hexadecimal"),
        (&ONE[..ONE.len() - 1], "64 hexadecimal"),
        (&twice, "1 is there twice"),
        (&same, "3 is there twice"),
    ] {
        let told = Keys::read(said).unwrap_err();
        assert!(
            told.contains(why) && !told.contains("1111"),
            "{said}: {told}"
        );
    }
    assert_eq!(format!("{:?}", keys(&[TWO, ONE])), r#"["2", "1"]"#);
}

/// Sealed in lumps of one size and opened in lumps of another.
fn through(by: &Keys, what: &str, plain: &[u8], lump: usize) -> Vec<u8> {
    let mut sealing = by.sealing(what).unwrap();
    let lumps = plain.chunks(lump);
    let mut all: Vec<u8> = lumps.flat_map(|some| sealing.push(some).unwrap()).collect();
    all.extend(sealing.end().unwrap());
    all
}
fn opened(by: &Keys, what: &str, sealed: &[u8], lump: usize) -> Result<Vec<u8>, Unsealed> {
    let mut opening = by.opening(what);
    let mut all = Vec::new();
    for some in sealed.chunks(lump) {
        all.extend(opening.push(some)?);
    }
    all.extend(opening.end()?);
    Ok(all)
}

#[test]
fn what_is_large_is_sealed_as_it_comes() {
    const PIECE: usize = 64 << 10;
    let (old, both) = (keys(&[ONE]), keys(&[TWO, ONE]));
    for size in [0, 1, PIECE - 1, PIECE, PIECE + 1, 3 * PIECE, 3 * PIECE + 7] {
        let plain: Vec<u8> = (0..size).map(|n| (n % 251) as u8).collect();
        for (lump, other) in [(1 << 20, 1000), (1000, 1 << 20), (PIECE, PIECE + 16)] {
            let sealed = through(&old, "a", &plain, lump);
            assert!(both.fits(size as u64, sealed.len() as u64), "{size}");
            assert_eq!(opened(&both, "a", &sealed, other).unwrap(), plain, "{size}");
        }
    }
    assert!(!both.fits(5, 5));
}

#[test]
fn what_is_large_opens_whole_and_unchanged_or_not() {
    const PIECE: usize = (64 << 10) + 16;
    let keys = keys(&[ONE]);
    let plain = vec![7; 200_000];
    let sealed = through(&keys, "a", &plain, 50_000);
    let head = sealed.len() - 200_000 - 4 * 16;
    let spoilt = Err(Unsealed::Spoilt("a".to_owned()));
    for nth in [
        0,
        2,
        5,
        head,
        head + 1000,
        head + 2 * PIECE,
        sealed.len() - 1,
    ] {
        let mut changed = sealed.clone();
        changed[nth] ^= 1;
        assert!(opened(&keys, "a", &changed, 9999).is_err(), "byte {nth}");
    }
    for end in [0, 1, head, head + PIECE, head + 2 * PIECE, sealed.len() - 1] {
        assert_eq!(
            opened(&keys, "a", &sealed[..end], 9999),
            spoilt,
            "cut at {end}"
        );
    }
    let (first, rest) = sealed[head..].split_at(PIECE);
    let (second, rest) = rest.split_at(PIECE);
    let moved = [&sealed[..head], second, first, rest].concat();
    assert_eq!(opened(&keys, "a", &moved, 9999), spoilt);
    let more = [sealed.as_slice(), &[0]].concat();
    assert_eq!(opened(&keys, "a", &more, 9999), spoilt);
    assert!(opened(&keys, "b", &sealed, 9999).is_err(), "another name");
    let other = self::keys(&[TWO]);
    let key = Unsealed::Key("a".to_owned(), "1".to_owned());
    assert_eq!(opened(&other, "a", &sealed, 9999), Err(key));
}
