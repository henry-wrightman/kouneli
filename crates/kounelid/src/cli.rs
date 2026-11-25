//! The daemon's command line (decision register D34, D36): `kounelid run` with
//! its settings as flags, the control commands, and `kounelid help`.

use std::net::SocketAddr;
use std::path::PathBuf;

use kouneli_core::{Aspect, InboundConfig};
use kouneli_iface::rnode::RnodeConfig;

pub use crate::args_error::ArgsError;
use crate::inbound_args::{self, InboundArgs};
use crate::kiss_args::{self, KissArgs};
use crate::rnode_args::{self, RnodeArgs};

/// Each repeatable flag may be given at most this many times: as many
/// interfaces as routing tracks by default.
pub const REPEAT_MAX: usize = 64;

/// What to run.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Run the daemon.
    Run(RunConfig),
    /// Ask a running daemon something.
    Control(crate::commands::ControlCommand),
    /// Print the usage.
    Help,
}

/// The daemon's settings.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct RunConfig {
    /// The data directory, which holds the keys file.
    pub data: PathBuf,
    /// Addresses to listen on for TCP connections (D12).
    pub listen: Vec<SocketAddr>,
    /// TCP addresses to dial, and dial again.
    pub connect: Vec<SocketAddr>,
    /// UDP interfaces: the address to bind and the broadcast address.
    pub udp: Vec<(SocketAddr, SocketAddr)>,
    /// Destinations to register.
    pub aspects: Vec<Aspect>,
    /// Relay and forward for other nodes (D40).
    pub transport: bool,
    /// Don't prove deliveries of single packets to the node, which nodes do
    /// by default (D47, D52, D61).
    pub skip_proofs: bool,
    /// Don't open links: send every message as a single packet (D31, D85).
    pub skip_links: bool,
    /// Offer Kouneli mode's *groups* (ADR 0013, ADR 0016, D90).
    pub kouneli_mode: bool,
    /// How much the node's inbound streams hold (spec §12, D8).
    pub inbound: InboundConfig,
    /// An RNode's serial port and radio settings (D68).
    pub rnode: Option<(PathBuf, RnodeConfig)>,
    /// A KISS TNC's port and settings (D104), boxed so a command stays
    /// small.
    pub kiss: Option<Box<(kouneli_runner::KissPort, kouneli_iface::kiss::KissConfig)>>,
}

pub use crate::usage::USAGE;

/// Parses the arguments after the program's name, as the operating system
/// gave them.
///
/// # Errors
///
/// An [`ArgsError`] naming the first problem.
pub fn parse_os(args: impl IntoIterator<Item = std::ffi::OsString>) -> Result<Command, ArgsError> {
    let args: Vec<String> = args
        .into_iter()
        .map(|arg| arg.into_string().map_err(|_| ArgsError::NotUtf8))
        .collect::<Result<_, _>>()?;
    parse(args)
}

/// Parses the arguments after the program's name.
///
/// # Errors
///
/// An [`ArgsError`] naming the first problem.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Command, ArgsError> {
    let mut args = args.into_iter();
    match args.next().as_deref() {
        Some("run") => parse_run(args).map(Command::Run),
        Some(command @ ("status" | "send" | "subscribe")) => {
            crate::commands::parse(command, args).map(Command::Control)
        }
        Some("help" | "--help" | "-h") => Ok(Command::Help),
        _ => Err(ArgsError::Command),
    }
}

fn parse_run(mut args: impl Iterator<Item = String>) -> Result<RunConfig, ArgsError> {
    let mut config = RunConfig::default();
    let mut data = None;
    let mut inbound = InboundArgs::default();
    let mut rnode = RnodeArgs::default();
    let mut kiss = KissArgs::default();
    while let Some(flag) = args.next() {
        if switch(&mut config, &flag) {
            continue;
        }
        if flag == kiss_args::FLOW_CONTROL {
            kiss.flow_control();
            continue;
        }
        let name = flag_name(&flag)?;
        let value = args
            .next()
            .filter(|value| !value.starts_with("--"))
            .ok_or(ArgsError::Missing(name))?;
        match name {
            "--data" if data.is_none() => data = Some(PathBuf::from(value)),
            "--data" => return Err(ArgsError::Data),
            "--listen" => push(&mut config.listen, name, address(name, &value)?)?,
            "--connect" => push(&mut config.connect, name, address(name, &value)?)?,
            "--udp" => push(&mut config.udp, name, udp(&value)?)?,
            "--aspect" => push(&mut config.aspects, name, aspect(&value)?)?,
            _ if rnode_args::FLAGS.contains(&name) => rnode.take(name, &value)?,
            _ if kiss_args::FLAGS.contains(&name) => kiss.take(name, &value)?,
            _ => inbound.take(name, &value)?,
        }
    }
    config.data = data.ok_or(ArgsError::Data)?;
    config.inbound = inbound.config();
    config.rnode = rnode.finish()?;
    config.kiss = kiss.finish()?.map(Box::new);
    if let (Some((rnode, _)), Some(kiss)) = (&config.rnode, config.kiss.as_deref())
        && matches!(&kiss.0, kouneli_runner::KissPort::Serial { path, .. } if kiss_args::same_device(path, rnode))
    {
        return Err(ArgsError::Conflict(rnode_args::RNODE, kiss_args::KISS));
    }
    Ok(config)
}

/// Takes a flag without a value, if `flag` is one.
fn switch(config: &mut RunConfig, flag: &str) -> bool {
    let set = match flag {
        "--transport" => &mut config.transport,
        "--no-prove-deliveries" => &mut config.skip_proofs,
        "--no-links" => &mut config.skip_links,
        "--kouneli-mode" => &mut config.kouneli_mode,
        // Proving is the default since D61; the old flag still parses.
        "--prove-deliveries" => return true,
        _ => return false,
    };
    *set = true;
    true
}

fn flag_name(flag: &str) -> Result<&'static str, ArgsError> {
    [
        "--data",
        "--listen",
        "--connect",
        "--udp",
        "--aspect",
        inbound_args::MESSAGES,
        inbound_args::BYTES,
        inbound_args::ASPECT_MESSAGES,
    ]
    .into_iter()
    .chain(rnode_args::FLAGS)
    .chain(kiss_args::FLAGS)
    .find(|name| *name == flag)
    .ok_or_else(|| ArgsError::Unknown(flag.to_owned()))
}

fn push<T>(list: &mut Vec<T>, name: &'static str, value: T) -> Result<(), ArgsError> {
    if list.len() >= REPEAT_MAX {
        return Err(ArgsError::TooMany(name));
    }
    list.push(value);
    Ok(())
}

fn address(name: &'static str, value: &str) -> Result<SocketAddr, ArgsError> {
    value
        .parse()
        .map_err(|_| ArgsError::Invalid(name, value.to_owned()))
}

fn udp(value: &str) -> Result<(SocketAddr, SocketAddr), ArgsError> {
    let invalid = || ArgsError::Invalid("--udp", value.to_owned());
    let (bind, broadcast) = value.split_once(',').ok_or_else(invalid)?;
    let bind = bind.parse().map_err(|_| invalid())?;
    let broadcast = broadcast.parse().map_err(|_| invalid())?;
    Ok((bind, broadcast))
}

fn aspect(value: &str) -> Result<Aspect, ArgsError> {
    Aspect::new(value).map_err(|_| ArgsError::Invalid("--aspect", value.to_owned()))
}

#[cfg(test)]
mod tests {
    use kouneli_core::InboundConfig;

    use super::{ArgsError, Command, REPEAT_MAX, RunConfig, parse};

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn inbound_flags_parse_in_any_order_and_need_their_values() {
        let Ok(Command::Run(config)) = parse(args("run --inbound-messages 8 --data d")) else {
            panic!("should parse");
        };
        assert_eq!(config.inbound.default_capacity(), 8);
        for flag in ["--inbound-messages", "--inbound-bytes", "--aspect-messages"] {
            assert_eq!(
                parse(args(&format!("run --data d {flag}"))),
                Err(ArgsError::Missing(flag))
            );
            assert_eq!(
                parse(args(&format!("run --data d {flag} --transport"))),
                Err(ArgsError::Missing(flag))
            );
        }
    }

    #[test]
    fn run_takes_every_flag_and_repeats() {
        let line = "run --data /var/lib/kounelid --listen 0.0.0.0:4242 --connect 10.0.0.2:4242 \
                    --connect [::1]:4242 --udp 0.0.0.0:4243,10.0.0.255:4243 --aspect kizuna.zone \
                    --inbound-messages 32 --inbound-bytes 65536 --aspect-messages kizuna.zone=8";
        let Ok(Command::Run(config)) = parse(args(line)) else {
            panic!("should parse");
        };
        assert_eq!(config.data.to_str(), Some("/var/lib/kounelid"));
        assert_eq!(config.listen, ["0.0.0.0:4242".parse().unwrap()]);
        assert_eq!(config.connect.len(), 2);
        assert_eq!(
            config.udp,
            [(
                "0.0.0.0:4243".parse().unwrap(),
                "10.0.0.255:4243".parse().unwrap()
            )]
        );
        assert_eq!(config.aspects[0].to_string(), "kizuna.zone");
        assert_eq!(
            config.inbound,
            InboundConfig::new(32, 65_536).with_capacity(config.aspects[0].clone(), 8)
        );
        assert!(!config.transport, "an end node unless asked");
    }

    #[test]
    fn transport_takes_no_value_and_goes_anywhere() {
        for line in [
            "run --transport --data d",
            "run --data d --transport",
            "run --data d --transport --transport",
        ] {
            let Ok(Command::Run(config)) = parse(args(line)) else {
                panic!("{line} should parse");
            };
            assert!(config.transport, "{line}");
            assert_eq!(config.data.to_str(), Some("d"));
        }
        assert_eq!(
            parse(args("run --data d --transport yes")),
            Err(ArgsError::Unknown("yes".into()))
        );
    }

    #[test]
    fn proving_is_on_unless_turned_off_and_its_flags_take_no_value() {
        for (line, skip) in [
            ("run --data d", false),
            ("run --prove-deliveries --data d", false),
            ("run --no-prove-deliveries --data d", true),
            ("run --data d --no-prove-deliveries --transport", true),
        ] {
            let Ok(Command::Run(config)) = parse(args(line)) else {
                panic!("{line} should parse");
            };
            assert_eq!(config.skip_proofs, skip, "{line}");
        }
        for line in [
            "run --data d --prove-deliveries yes",
            "run --data d --no-prove-deliveries yes",
        ] {
            assert_eq!(parse(args(line)), Err(ArgsError::Unknown("yes".into())));
        }
    }

    #[test]
    fn links_are_on_and_kouneli_mode_off_unless_set_and_neither_flag_takes_a_value() {
        for (line, flags) in [
            ("run --data d", (false, false)),
            ("run --no-links --data d", (true, false)),
            ("run --data d --kouneli-mode --transport", (false, true)),
            ("run --kouneli-mode --data d --no-links", (true, true)),
        ] {
            let Ok(Command::Run(config)) = parse(args(line)) else {
                panic!("{line} should parse");
            };
            assert_eq!((config.skip_links, config.kouneli_mode), flags, "{line}");
        }
        for line in [
            "run --data d --no-links yes",
            "run --data d --kouneli-mode yes",
        ] {
            assert_eq!(parse(args(line)), Err(ArgsError::Unknown("yes".into())));
        }
    }

    #[test]
    fn help_and_bad_commands() {
        for help in ["help", "--help", "-h"] {
            assert_eq!(parse(args(help)), Ok(Command::Help));
        }
        assert_eq!(parse(args("")), Err(ArgsError::Command));
        assert_eq!(parse(args("start")), Err(ArgsError::Command));
    }

    #[test]
    fn listeners_are_off_unless_given() {
        assert_eq!(
            parse(args("run --data d")),
            Ok(Command::Run(RunConfig {
                data: "d".into(),
                ..RunConfig::default()
            }))
        );
    }

    #[test]
    fn mistakes_are_named() {
        let cases = [
            ("run", ArgsError::Data),
            ("run --data a --data b", ArgsError::Data),
            ("run --data", ArgsError::Missing("--data")),
            ("run --data --aspect", ArgsError::Missing("--data")),
            ("run --data d --port 1", ArgsError::Unknown("--port".into())),
            (
                "run --data d --listen nowhere",
                ArgsError::Invalid("--listen", "nowhere".into()),
            ),
            (
                "run --data d --connect 1.2.3.4",
                ArgsError::Invalid("--connect", "1.2.3.4".into()),
            ),
            (
                "run --data d --udp 0.0.0.0:1",
                ArgsError::Invalid("--udp", "0.0.0.0:1".into()),
            ),
            (
                "run --data d --udp x,0.0.0.0:1",
                ArgsError::Invalid("--udp", "x,0.0.0.0:1".into()),
            ),
            (
                "run --data d --udp 0.0.0.0:1,x",
                ArgsError::Invalid("--udp", "0.0.0.0:1,x".into()),
            ),
            (
                "run --data d --aspect ..",
                ArgsError::Invalid("--aspect", "..".into()),
            ),
        ];
        for (line, error) in cases {
            assert_eq!(parse(args(line)), Err(error), "{line}");
        }
    }

    #[test]
    fn res_1_a_repeated_flag_is_bounded() {
        let mut line = String::from("run --data d");
        for port in 0..=REPEAT_MAX {
            line.push_str(&format!(" --connect 127.0.0.1:{}", 1000 + port));
        }
        assert_eq!(parse(args(&line)), Err(ArgsError::TooMany("--connect")));
    }

    #[test]
    fn arguments_that_are_not_utf8_are_refused_not_a_panic() {
        use std::os::unix::ffi::OsStringExt;
        let args = ["run", "--data"].map(std::ffi::OsString::from);
        let bad = std::ffi::OsString::from_vec(vec![0xff]);
        let parsed = super::parse_os(args.into_iter().chain([bad]));
        assert_eq!(parsed, Err(ArgsError::NotUtf8));
        assert_eq!(super::parse_os(["help".into()]), Ok(Command::Help));
    }

    #[test]
    fn errors_read_plainly() {
        assert_eq!(
            ArgsError::Missing("--data").to_string(),
            "--data needs a value"
        );
        assert_eq!(
            ArgsError::TooMany("--udp").to_string(),
            "--udp given more than 64 times"
        );
    }
}
