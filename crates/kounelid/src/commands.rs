//! The control commands (decision register D36): `kounelid status`, `kounelid send`
//! and `kounelid subscribe`, which talk to a running daemon over its control
//! socket.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use kouneli_core::{Aspect, Destination, Priority};

use crate::cli::ArgsError;
use crate::control::{self, ControlError};

/// A request for a running daemon.
#[derive(Debug, PartialEq, Eq)]
pub struct ControlCommand {
    /// The daemon's data directory, which holds its control socket.
    pub data: PathBuf,
    /// What to ask.
    pub action: Action,
}

/// What to ask the daemon.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Print its status.
    Status,
    /// Send `text` to `to` in `class`.
    Send {
        /// The destination, as 32 hex digits.
        to: Destination,
        /// The class.
        class: Priority,
        /// The payload, as text.
        text: String,
    },
    /// Print each message to `aspect` as it arrives.
    Subscribe(Aspect),
}

/// The flags each command takes.
fn flags(command: &str) -> &'static [&'static str] {
    match command {
        "status" => &["--data"],
        "send" => &["--data", "--to", "--class"],
        _ => &["--data", "--aspect"],
    }
}

/// Parses the arguments after `status`, `send` or `subscribe`. `send` also
/// takes its text, after `--` if it starts with `--` itself.
pub(crate) fn parse(
    command: &str,
    mut args: impl Iterator<Item = String>,
) -> Result<ControlCommand, ArgsError> {
    let mut given: BTreeMap<&'static str, String> = BTreeMap::new();
    let (mut text, mut only_text) = (None, false);
    while let Some(arg) = args.next() {
        if !only_text && arg == "--" {
            only_text = true;
        } else if !only_text && arg.starts_with("--") {
            let name = flags(command)
                .iter()
                .copied()
                .find(|name| *name == arg)
                .ok_or_else(|| ArgsError::Unknown(arg.clone()))?;
            let value = args
                .next()
                .filter(|value| !value.starts_with("--"))
                .ok_or(ArgsError::Missing(name))?;
            if given.insert(name, value).is_some() {
                return Err(ArgsError::Repeated(name));
            }
        } else if command == "send" && text.is_none() {
            text = Some(arg);
        } else {
            return Err(ArgsError::Unknown(arg));
        }
    }
    let data = PathBuf::from(given.remove("--data").ok_or(ArgsError::Data)?);
    let action = match command {
        "status" => Action::Status,
        "send" => Action::Send {
            to: destination(&given.remove("--to").ok_or(ArgsError::Missing("--to"))?)?,
            class: priority(given.remove("--class").as_deref().unwrap_or("bulk"))?,
            text: text.ok_or(ArgsError::Missing("TEXT"))?,
        },
        _ => {
            let name = given
                .remove("--aspect")
                .ok_or(ArgsError::Missing("--aspect"))?;
            Action::Subscribe(Aspect::new(&name).map_err(|_| ArgsError::Invalid("--aspect", name))?)
        }
    };
    Ok(ControlCommand { data, action })
}

/// A destination as 32 hex digits.
fn destination(hex: &str) -> Result<Destination, ArgsError> {
    let invalid = || ArgsError::Invalid("--to", hex.to_owned());
    let mut bytes = [0_u8; 16];
    if hex.len() != 32 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    for (byte, pair) in bytes.iter_mut().zip(hex.as_bytes().chunks(2)) {
        let pair = core::str::from_utf8(pair).map_err(|_| invalid())?;
        *byte = u8::from_str_radix(pair, 16).map_err(|_| invalid())?;
    }
    Ok(Destination::from_bytes(bytes))
}

fn priority(name: &str) -> Result<Priority, ArgsError> {
    let names = ["control", "consensus", "payment", "sync", "bulk"];
    names
        .iter()
        .position(|n| *n == name)
        .and_then(|rank| Priority::ALL.get(rank).copied())
        .ok_or_else(|| ArgsError::Invalid("--class", name.to_owned()))
}

/// Runs `command`, printing what it gets. Returns when the answer is in, or
/// for `subscribe` when the daemon closes the stream or the output does.
///
/// # Errors
///
/// A [`ControlError`] if the daemon can't be reached or refuses.
pub async fn run(command: &ControlCommand) -> Result<(), ControlError> {
    let dir: &Path = &command.data;
    match &command.action {
        Action::Status => {
            say(&control::status(dir).await?);
        }
        Action::Send { to, class, text } => control::send(dir, to, *class, text.as_bytes()).await?,
        Action::Subscribe(aspect) => {
            let mut subscription = control::subscribe(dir, aspect).await?;
            let mut open = say(&format!("subscribed {:?}", subscription.destination()));
            while open && let Some((class, payload)) = subscription.next().await {
                open = say(&format!("{class:?} {}", shown(&payload)));
            }
        }
    }
    Ok(())
}

/// Prints `line`. False once the output has closed, as when piped to a
/// reader that stopped.
fn say(line: &str) -> bool {
    writeln!(std::io::stdout().lock(), "{line}").is_ok()
}

/// A payload as quoted text with every control character escaped, if it is
/// UTF-8, or else as hex. Payloads come from anyone who knows the
/// destination, so nothing in one reaches the terminal unescaped.
fn shown(payload: &[u8]) -> String {
    match core::str::from_utf8(payload) {
        Ok(text) => format!("text {text:?}"),
        Err(_) => format!(
            "hex {}",
            payload
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        ),
    }
}

#[cfg(test)]
mod tests {
    use kouneli_core::{Destination, Priority};

    use super::{Action, ControlCommand, parse, shown};
    use crate::cli::ArgsError;

    fn args(line: &str) -> impl Iterator<Item = String> {
        line.split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn each_command_parses() {
        assert_eq!(
            parse("status", args("--data d")),
            Ok(ControlCommand {
                data: "d".into(),
                action: Action::Status
            })
        );
        let to = "000102030405060708090a0b0c0d0e0f";
        let Ok(ControlCommand {
            action:
                Action::Send {
                    to: dest,
                    class,
                    text,
                },
            ..
        }) = parse(
            "send",
            args(&format!("--data d --to {to} --class payment hello")),
        )
        else {
            panic!("should parse");
        };
        assert_eq!(
            dest,
            Destination::from_bytes(core::array::from_fn(|i| u8::try_from(i).unwrap()))
        );
        assert_eq!((class, text.as_str()), (Priority::Payment, "hello"));
        let Ok(ControlCommand {
            action: Action::Send { class, .. },
            ..
        }) = parse("send", args(&format!("hi --to {to} --data d")))
        else {
            panic!("bulk by default");
        };
        assert_eq!(class, Priority::Bulk);
        let Ok(ControlCommand {
            action: Action::Subscribe(aspect),
            ..
        }) = parse("subscribe", args("--data d --aspect ithrane.zone"))
        else {
            panic!("should parse");
        };
        assert_eq!(aspect.to_string(), "ithrane.zone");
    }

    #[test]
    fn text_after_a_double_dash_may_look_like_a_flag() {
        let to = "000102030405060708090a0b0c0d0e0f";
        let Ok(ControlCommand {
            action: Action::Send { text, .. },
            ..
        }) = parse("send", args(&format!("--data d --to {to} -- --dashes")))
        else {
            panic!("text after --");
        };
        assert_eq!(text, "--dashes");
    }

    #[test]
    fn mistakes_in_any_command_are_named() {
        let cases = [
            ("status", "", ArgsError::Data),
            ("status", "--data d --data e", ArgsError::Repeated("--data")),
            (
                "status",
                "--data d extra",
                ArgsError::Unknown("extra".into()),
            ),
            (
                "status",
                "--data d --port 1",
                ArgsError::Unknown("--port".into()),
            ),
            (
                "status",
                "--data d --to x",
                ArgsError::Unknown("--to".into()),
            ),
            (
                "status",
                "--data d --aspect a",
                ArgsError::Unknown("--aspect".into()),
            ),
            (
                "subscribe",
                "--data d --class bulk",
                ArgsError::Unknown("--class".into()),
            ),
            (
                "send",
                "--data d --aspect a",
                ArgsError::Unknown("--aspect".into()),
            ),
            ("send", "--data d hi", ArgsError::Missing("--to")),
            ("send", "--data d --to --class", ArgsError::Missing("--to")),
            ("subscribe", "--data d", ArgsError::Missing("--aspect")),
            (
                "subscribe",
                "--data d --aspect ..",
                ArgsError::Invalid("--aspect", "..".into()),
            ),
        ];
        for (command, line, error) in cases {
            assert_eq!(parse(command, args(line)), Err(error), "{command} {line}");
        }
    }

    #[test]
    fn mistakes_in_a_send_are_named() {
        let to = "000102030405060708090a0b0c0d0e0f";
        let bad_hex = "000102030405060708090a0b0c0d0ezz";
        let plus = "+f+f+f+f+f+f+f+f+f+f+f+f+f+f+f+f";
        let cases = [
            (format!("--data d --to {to}"), ArgsError::Missing("TEXT")),
            (
                format!("--data d --to {to} a b"),
                ArgsError::Unknown("b".into()),
            ),
            (
                "--data d --to 00 hi".to_owned(),
                ArgsError::Invalid("--to", "00".into()),
            ),
            (
                format!("--data d --to {bad_hex} hi"),
                ArgsError::Invalid("--to", bad_hex.into()),
            ),
            (
                format!("--data d --to {plus} hi"),
                ArgsError::Invalid("--to", plus.into()),
            ),
            (
                format!("--data d --to {to} --class top hi"),
                ArgsError::Invalid("--class", "top".into()),
            ),
        ];
        for (line, error) in cases {
            assert_eq!(parse("send", args(&line)), Err(error), "{line}");
        }
    }

    #[test]
    fn payloads_show_as_text_or_hex() {
        assert_eq!(shown(b"vote"), r#"text "vote""#);
        assert_eq!(shown(&[0xff, 0x01]), "hex ff01");
        assert_eq!(shown(b"ff01"), r#"text "ff01""#);
        let hostile = "x\nPayment approve\u{1b}]52;c;Zm9v\u{7}";
        assert_eq!(
            shown(hostile.as_bytes()),
            r#"text "x\nPayment approve\u{1b}]52;c;Zm9v\u{7}""#
        );
    }
}
