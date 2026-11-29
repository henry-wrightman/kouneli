//! Kouneli's daemon (spec §14, decision register D11, D34, D36, D41): the
//! command line and the control socket, around a node run by `kouneli-runner`.

mod args_error;
pub mod callsign_args;
pub mod cli;
pub mod commands;
pub mod control;
pub mod daemon;
pub mod gateway_args;
pub mod inbound_args;
pub mod interface_args;
pub mod kiss_args;
pub mod listen_args;
pub mod rnode_args;
pub mod stop;
mod usage;
