//! The inbound flags of `kounelid run` (spec §12, decision register D8): how
//! many messages each stream holds, by default and for named aspects, and
//! how many bytes they hold between them. A value of 0, or one above its D8
//! maximum, is refused rather than lowered, so a mistake shows.

use kouneli_core::{Aspect, InboundConfig};

use crate::cli::{ArgsError, REPEAT_MAX};

/// The default messages per stream.
pub const MESSAGES: &str = "--inbound-messages";
/// The bytes held across every stream.
pub const BYTES: &str = "--inbound-bytes";
/// One aspect's messages, as `NAME=N`.
pub const ASPECT_MESSAGES: &str = "--aspect-messages";

/// The inbound flags seen so far.
#[derive(Debug, Default)]
pub(crate) struct InboundArgs {
    messages: Option<usize>,
    bytes: Option<usize>,
    aspects: Vec<(Aspect, usize)>,
}

impl InboundArgs {
    /// Takes `value` for `flag`, one of the inbound flags.
    pub(crate) fn take(&mut self, flag: &'static str, value: &str) -> Result<(), ArgsError> {
        // The defaults are the D8 maximums.
        let most = InboundConfig::default();
        match flag {
            MESSAGES => once(
                &mut self.messages,
                flag,
                count(flag, value, most.default_capacity())?,
            ),
            BYTES => once(
                &mut self.bytes,
                flag,
                count(flag, value, most.total_bytes())?,
            ),
            _ => {
                if self.aspects.len() >= REPEAT_MAX {
                    return Err(ArgsError::TooMany(flag));
                }
                let invalid = || ArgsError::Invalid(flag, value.to_owned());
                let (name, messages) = value.split_once('=').ok_or_else(invalid)?;
                let aspect = Aspect::new(name).map_err(|_| invalid())?;
                if self.aspects.iter().any(|(seen, _)| *seen == aspect) {
                    return Err(ArgsError::Repeated(flag));
                }
                let messages =
                    count(flag, messages, most.default_capacity()).map_err(|_| invalid())?;
                self.aspects.push((aspect, messages));
                Ok(())
            }
        }
    }

    /// The streams' capacities: the flags given, and the D8 defaults for
    /// the rest.
    pub(crate) fn config(self) -> InboundConfig {
        let defaults = InboundConfig::default();
        let config = InboundConfig::new(
            self.messages.unwrap_or(defaults.default_capacity()),
            self.bytes.unwrap_or(defaults.total_bytes()),
        );
        self.aspects
            .into_iter()
            .fold(config, |config, (aspect, messages)| {
                config.with_capacity(aspect, messages)
            })
    }
}

fn once(slot: &mut Option<usize>, flag: &'static str, value: usize) -> Result<(), ArgsError> {
    if slot.replace(value).is_some() {
        return Err(ArgsError::Repeated(flag));
    }
    Ok(())
}

/// A count from 1 to `max`.
fn count(flag: &'static str, value: &str, max: usize) -> Result<usize, ArgsError> {
    value
        .parse()
        .ok()
        .filter(|n| (1..=max).contains(n))
        .ok_or_else(|| ArgsError::Invalid(flag, value.to_owned()))
}

#[cfg(test)]
mod tests {
    use kouneli_core::{Aspect, InboundConfig};

    use super::{ASPECT_MESSAGES, BYTES, InboundArgs, MESSAGES};
    use crate::cli::{ArgsError, REPEAT_MAX};

    fn zone() -> Aspect {
        Aspect::new("ithrane.zone").unwrap()
    }

    #[test]
    fn no_flags_keep_the_defaults() {
        assert_eq!(InboundArgs::default().config(), InboundConfig::default());
    }

    #[test]
    fn each_flag_sets_its_limit() {
        let mut args = InboundArgs::default();
        args.take(MESSAGES, "32").unwrap();
        args.take(BYTES, "65536").unwrap();
        args.take(ASPECT_MESSAGES, "ithrane.zone=8").unwrap();
        let config = args.config();
        assert_eq!(config.default_capacity(), 32);
        assert_eq!(config.total_bytes(), 65_536);
        assert_eq!(config.capacity(&zone()), 8);
        assert_eq!(config.capacity(&Aspect::new("other.app").unwrap()), 32);
    }

    #[test]
    fn the_largest_values_are_the_d8_maximums() {
        let mut args = InboundArgs::default();
        args.take(MESSAGES, "256").unwrap();
        args.take(BYTES, "8388608").unwrap();
        args.take(ASPECT_MESSAGES, "ithrane.zone=256").unwrap();
        assert_eq!(
            args.config(),
            InboundConfig::default().with_capacity(zone(), 256)
        );
    }

    #[test]
    fn zero_too_large_and_malformed_values_are_refused() {
        for (flag, value) in [
            (MESSAGES, "0"),
            (MESSAGES, "257"),
            (MESSAGES, "-1"),
            (BYTES, "0"),
            (BYTES, "8388609"),
            (BYTES, "lots"),
            (ASPECT_MESSAGES, "ithrane.zone"),
            (ASPECT_MESSAGES, "ithrane.zone=0"),
            (ASPECT_MESSAGES, "ithrane.zone=257"),
            (ASPECT_MESSAGES, "=8"),
            (ASPECT_MESSAGES, "bad name=8"),
        ] {
            let refused = InboundArgs::default().take(flag, value);
            assert_eq!(
                refused,
                Err(ArgsError::Invalid(flag, value.to_owned())),
                "{flag} {value}"
            );
        }
    }

    #[test]
    fn a_limit_or_an_aspect_given_twice_is_refused() {
        let mut args = InboundArgs::default();
        args.take(MESSAGES, "8").unwrap();
        assert_eq!(args.take(MESSAGES, "9"), Err(ArgsError::Repeated(MESSAGES)));
        args.take(BYTES, "8").unwrap();
        assert_eq!(args.take(BYTES, "9"), Err(ArgsError::Repeated(BYTES)));
        args.take(ASPECT_MESSAGES, "ithrane.zone=8").unwrap();
        assert_eq!(
            args.take(ASPECT_MESSAGES, "ithrane.zone=9"),
            Err(ArgsError::Repeated(ASPECT_MESSAGES))
        );
    }

    #[test]
    fn aspect_limits_stop_at_the_repeat_maximum() {
        let mut args = InboundArgs::default();
        for n in 0..REPEAT_MAX {
            args.take(ASPECT_MESSAGES, &format!("app.n{n}=1")).unwrap();
        }
        assert_eq!(
            args.take(ASPECT_MESSAGES, "app.last=1"),
            Err(ArgsError::TooMany(ASPECT_MESSAGES))
        );
    }
}
