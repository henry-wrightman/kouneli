//! The rules for a kept identity (ADR 0014 decision 5, D141) that need no
//! browser: which names a page may give one, the Web Lock's name for it,
//! and how its last emission time is written down.

use kouneli_node::EMISSION_TIME_MAX;

/// The longest identity name, in bytes.
pub const NAME_MAX: usize = 64;

/// What every kept identity's Web Lock name starts with, so a page's own
/// locks can't take it by chance.
const LOCK_PREFIX: &str = "kouneli.identity:";

/// More digits than any valid time has.
const TIME_DIGITS_MAX: usize = 13;

/// Whether `name` can name a kept identity: 1 to [`NAME_MAX`] bytes, none
/// of them a control character.
pub(crate) fn valid_name(name: &str) -> bool {
    (1..=NAME_MAX).contains(&name.len()) && !name.chars().any(char::is_control)
}

/// The Web Lock held while identity `name` runs.
pub(crate) fn lock_name(name: &str) -> String {
    format!("{LOCK_PREFIX}{name}")
}

/// An emission time as it is stored: decimal digits, as the runner's
/// emission-time file holds it, so no float rounds it.
pub(crate) fn time_text(time: u64) -> String {
    time.to_string()
}

/// The emission time `text` holds, if it is one: decimal digits only, no
/// later than 5 bytes hold.
pub(crate) fn parse_time(text: &str) -> Option<u64> {
    if text.is_empty() || text.len() > TIME_DIGITS_MAX || !text.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    text.parse::<u64>()
        .ok()
        .filter(|&time| time <= EMISSION_TIME_MAX)
}

#[cfg(test)]
mod tests {
    use kouneli_node::EMISSION_TIME_MAX;

    use super::{NAME_MAX, lock_name, parse_time, time_text, valid_name};

    #[test]
    fn names_are_short_and_printable() {
        assert!(valid_name("main"));
        assert!(valid_name(&"é".repeat(NAME_MAX / 2)));
        assert!(!valid_name(""));
        assert!(!valid_name(&"a".repeat(NAME_MAX + 1)));
        assert!(!valid_name("a\nb"));
        assert!(!valid_name("\u{7f}"));
    }

    #[test]
    fn lock_names_carry_the_prefix() {
        assert_eq!(lock_name("main"), "kouneli.identity:main");
        assert_ne!(lock_name("-x"), "-x");
    }

    #[test]
    fn times_round_trip_and_bad_ones_are_refused() {
        for time in [0, 1, 1_766_000_000, EMISSION_TIME_MAX] {
            assert_eq!(parse_time(&time_text(time)), Some(time));
        }
        assert_eq!(parse_time("007"), Some(7));
        for bad in [
            "",
            "-1",
            "1.5",
            " 1",
            "1\n",
            "1e3",
            "0x10",
            "99999999999999",
        ] {
            assert_eq!(parse_time(bad), None, "{bad:?}");
        }
        let past = EMISSION_TIME_MAX + 1;
        assert_eq!(parse_time(&past.to_string()), None);
    }
}
