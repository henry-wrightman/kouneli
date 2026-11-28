use kouneli_ws::{CONNECTIONS_MAX, ORIGINS_MAX, Origins, OriginsError, WsConfig};

use crate::cli::{ArgsError, Command, RunConfig, parse};

use super::Gateway;

fn run(line: &str) -> Result<RunConfig, ArgsError> {
    match parse(line.split_whitespace().map(str::to_owned))? {
        Command::Run(config) => Ok(config),
        other => panic!("{other:?}"),
    }
}

fn gateway(line: &str) -> Result<Option<Gateway>, ArgsError> {
    run(&format!("run --data d --transport {line}")).map(|config| config.gateway.map(|g| *g))
}

#[test]
fn no_gateway_unless_asked() {
    assert_eq!(run("run --data d --transport").unwrap().gateway, None);
}

#[test]
fn a_gateway_takes_this_machines_pages_and_16_connections_by_default() {
    let taken = gateway("--gateway 127.0.0.1:8080").unwrap().unwrap();
    assert_eq!(taken.addr, "127.0.0.1:8080".parse().unwrap());
    assert_eq!(taken.origins, Origins::loopback());
    assert_eq!(taken.config, WsConfig::default());
    assert_eq!(taken.config.max_connections, 16);
}

#[test]
fn listed_origins_and_a_cap() {
    let line = "--gateway-origin https://zone.example --gateway 0.0.0.0:8080 \
                --gateway-origin http://box.local:8000 --gateway-connections 32";
    let taken = gateway(line).unwrap().unwrap();
    let listed = Origins::listed(["https://zone.example", "http://box.local:8000"]);
    assert_eq!(taken.origins, listed.unwrap());
    assert_eq!(taken.config.max_connections, CONNECTIONS_MAX);
}

#[test]
fn a_gateway_relays_so_it_needs_transport() {
    let refused = run("run --data d --gateway 127.0.0.1:8080");
    assert_eq!(refused, Err(ArgsError::Needs("--gateway", "--transport")));
}

#[test]
fn gateway_settings_need_a_gateway() {
    for (line, flag) in [
        ("--gateway-origin https://zone.example", "--gateway-origin"),
        ("--gateway-connections 8", "--gateway-connections"),
    ] {
        assert_eq!(gateway(line), Err(ArgsError::Needs(flag, "--gateway")));
    }
}

#[test]
fn one_gateway_a_node() {
    let line = "--gateway 127.0.0.1:8080 --gateway 127.0.0.1:8081";
    assert_eq!(gateway(line), Err(ArgsError::Repeated("--gateway")));
    let line = "--gateway 127.0.0.1:8080 --gateway-connections 8 --gateway-connections 9";
    assert_eq!(
        gateway(line),
        Err(ArgsError::Repeated("--gateway-connections"))
    );
}

#[test]
fn values_out_of_range_are_refused() {
    for value in ["0", "33", "-1", "many"] {
        let line = format!("--gateway 127.0.0.1:8080 --gateway-connections {value}");
        let refused = ArgsError::Invalid("--gateway-connections", value.to_owned());
        assert_eq!(gateway(&line), Err(refused));
    }
    let refused = ArgsError::Invalid("--gateway", "localhost".to_owned());
    assert_eq!(gateway("--gateway localhost"), Err(refused));
}

#[test]
fn an_origin_is_checked_and_at_most_16_are_listed() {
    let line = "--gateway 127.0.0.1:8080 --gateway-origin zone.example";
    let invalid = OriginsError::Invalid("zone.example".to_owned());
    assert_eq!(gateway(line), Err(ArgsError::Origins(invalid)));
    let mut line = "--gateway 127.0.0.1:8080".to_owned();
    for port in 0..=ORIGINS_MAX {
        line.push_str(&format!(
            " --gateway-origin https://zone.example:{}",
            port + 1
        ));
    }
    assert_eq!(
        gateway(&line),
        Err(ArgsError::Origins(OriginsError::TooMany))
    );
}

#[test]
fn an_origin_error_names_the_flag() {
    let error = ArgsError::Origins(OriginsError::TooMany);
    assert_eq!(
        error.to_string(),
        "--gateway-origin: at most 16 origins can be listed"
    );
}
