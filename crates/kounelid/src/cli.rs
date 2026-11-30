//! The daemon's command line (decision register D34, D36, D111): `kounelid run` with
//! its settings as flags, the control commands, and `kounelid help`.

use std::net::SocketAddr;
use std::path::PathBuf;

use kouneli_core::{Aspect, InboundConfig};
use kouneli_iface::rnode::RnodeConfig;

pub use crate::args_error::ArgsError;
use crate::callsign_args::{self, CallsignArgs};
use crate::gateway_args::{self, Gateway, GatewayArgs};
use crate::inbound_args::{self, InboundArgs};
use crate::interface_args;
use crate::kiss_args::{self, KissArgs};
use crate::listen_args::{self, ListenArgs};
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
    pub rnode: Option<Box<(PathBuf, RnodeConfig)>>,
    /// A KISS TNC's port and settings (D104), boxed so a command stays
    /// small.
    pub kiss: Option<Box<(kouneli_runner::KissPort, kouneli_iface::kiss::KissConfig)>>,
    /// The browser gateway (ADR 0014, D116), boxed so a command stays small.
    pub gateway: Option<Box<Gateway>>,
    /// How many interfaces the node tracks: 64 unless given (ADR 0017,
    /// D120). Accepted connections must leave room for the daemon's own.
    pub interfaces: Option<u16>,
    /// Each `--listen`'s settings: `TcpConfig`'s defaults unless the
    /// listener flags say otherwise (ADR 0017, D121). Boxed, as `rnode` is,
    /// since a peer list made it large.
    pub listen_config: Box<kouneli_iface::TcpConfig>,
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
    let mut callsign = CallsignArgs::default();
    let mut gateway = GatewayArgs::default();
    let mut listening = ListenArgs::default();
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
            _ if callsign_args::FLAGS.contains(&name) => callsign.take(name, &value)?,
            _ if gateway_args::FLAGS.contains(&name) => gateway.take(name, &value)?,
            _ if listen_args::FLAGS.contains(&name) => listening.take(name, &value)?,
            interface_args::INTERFACES => interface_args::take(&mut config.interfaces, &value)?,
            _ => inbound.take(name, &value)?,
        }
    }
    config.data = data.ok_or(ArgsError::Data)?;
    config.inbound = inbound.config();
    let identification = callsign.finish()?;
    config.rnode = rnode.finish(identification)?.map(Box::new);
    config.listen_config = Box::new(listening.finish(!config.listen.is_empty())?);
    config.kiss = kiss.finish(identification)?.map(Box::new);
    config.gateway = gateway.finish(config.transport)?.map(Box::new);
    callsign_args::check_taken(&config, identification)?;
    check_together(&config)?;
    Ok(config)
}

/// Refuses settings that are fine alone but not together: an RNode and a
/// KISS TNC on one serial device, and accepted connections that could fill
/// the interface table (D120).
fn check_together(config: &RunConfig) -> Result<(), ArgsError> {
    if let (Some((rnode, _)), Some(kiss)) = (config.rnode.as_deref(), config.kiss.as_deref())
        && matches!(&kiss.0, kouneli_runner::KissPort::Serial { path, .. } if kiss_args::same_device(path, rnode))
    {
        return Err(ArgsError::Conflict(rnode_args::RNODE, kiss_args::KISS));
    }
    interface_args::check(config)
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
    .chain(callsign_args::FLAGS)
    .chain(gateway_args::FLAGS)
    .chain(interface_args::FLAGS)
    .chain(listen_args::FLAGS)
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
mod tests;
