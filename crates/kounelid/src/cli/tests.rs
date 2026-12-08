//! `kounelid`'s command line: `run`'s flags, and what is refused.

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
                --connect [::1]:4242 --udp 0.0.0.0:4243,10.0.0.255:4243 --aspect ithrane.zone \
                --inbound-messages 32 --inbound-bytes 65536 --aspect-messages ithrane.zone=8";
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
    assert_eq!(config.aspects[0].to_string(), "ithrane.zone");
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

/// `n` listeners on ports from 4000.
fn listeners(n: u16) -> String {
    (0..n)
        .map(|port| format!(" --listen 0.0.0.0:{}", 4000_u16.checked_add(port).unwrap()))
        .collect()
}

#[test]
fn accepted_connections_must_leave_the_node_room() {
    // Four listeners of 16 fill the 64 interfaces a node tracks by default.
    assert!(parse(args(&format!("run --data d{}", listeners(4)))).is_ok());
    let one_more = format!("run --data d{} --connect 10.0.0.2:4242", listeners(4));
    let refused = ArgsError::Interfaces {
        needed: 65,
        room: 64,
    };
    assert_eq!(parse(args(&one_more)), Err(refused));
    let gateway = "run --data d --transport --gateway 127.0.0.1:8080 \
                   --gateway-connections 32 --udp 0.0.0.0:4243,10.0.0.255:4243";
    let line = format!("{gateway}{}", listeners(2));
    let refused = ArgsError::Interfaces {
        needed: 65,
        room: 64,
    };
    assert_eq!(parse(args(&line)), Err(refused), "the gateway's count too");
    let kiss = "--kiss-tcp 127.0.0.1:8001 --kiss-region eu868 --kiss-frequency 869525000 \
                --kiss-width 25000 --kiss-bit-rate 9600 --kiss-tx-power 14 --kiss-max-frame 500";
    let line = format!("run --data d{} {kiss}", listeners(4));
    let refused = ArgsError::Interfaces {
        needed: 65,
        room: 64,
    };
    assert_eq!(parse(args(&line)), Err(refused), "a radio's count too");
    let Ok(Command::Run(config)) = parse(args(&format!("{one_more} --interfaces 65"))) else {
        panic!("a larger table makes room");
    };
    assert_eq!(config.interfaces, Some(65));
}

#[test]
fn interfaces_takes_1_to_256_once() {
    let Ok(Command::Run(config)) = parse(args("run --data d")) else {
        panic!("should parse");
    };
    assert_eq!(config.interfaces, None, "the node's default unless given");
    assert!(parse(args("run --data d --interfaces 256")).is_ok());
    assert!(parse(args("run --data d --interfaces 1")).is_ok());
    for bad in ["0", "257", "many"] {
        assert_eq!(
            parse(args(&format!("run --data d --interfaces {bad}"))),
            Err(ArgsError::Invalid("--interfaces", bad.to_owned()))
        );
    }
    assert_eq!(
        parse(args("run --data d --interfaces 8 --interfaces 9")),
        Err(ArgsError::Repeated("--interfaces"))
    );
    assert_eq!(
        ArgsError::Interfaces {
            needed: 65,
            room: 64
        }
        .to_string(),
        "listeners and interfaces could need 65 interfaces, and the node tracks 64: \
         give fewer --listen, a smaller --listen-connections or --gateway-connections, \
         or a larger --interfaces"
    );
}

#[test]
fn listener_limits_apply_to_every_listener() {
    let Ok(Command::Run(config)) = parse(args("run --data d --listen 0.0.0.0:4242")) else {
        panic!("should parse");
    };
    assert_eq!(*config.listen_config, kouneli_iface::TcpConfig::default());
    let line = "run --data d --listen 0.0.0.0:4242 --listen 0.0.0.0:4243 \
                --listen-connections 8 --listen-per-address 2 --listen-per-site 3";
    let Ok(Command::Run(config)) = parse(args(line)) else {
        panic!("should parse");
    };
    let limits = &config.listen_config;
    assert_eq!((limits.max_connections, limits.max_per_address), (8, 2));
    assert_eq!(limits.max_per_site, 3);
    // Eight listeners of 8 fill the 64; one more interface is refused.
    let full = format!("run --data d{} --listen-connections 8", listeners(8));
    assert!(parse(args(&full)).is_ok());
    let refused = ArgsError::Interfaces {
        needed: 65,
        room: 64,
    };
    let line = format!("{full} --udp 0.0.0.0:4243,10.0.0.255:4243");
    assert_eq!(parse(args(&line)), Err(refused));
}

#[test]
fn listener_limits_need_a_listener_and_take_1_to_256_once() {
    let flags = [
        "--listen-connections",
        "--listen-per-address",
        "--listen-per-site",
    ];
    for flag in flags {
        assert_eq!(
            parse(args(&format!("run --data d {flag} 2"))),
            Err(ArgsError::Needs(flag, "--listen"))
        );
        let listen = "run --data d --listen 0.0.0.0:4242 --interfaces 256";
        for good in ["1", "256"] {
            let line = format!("{listen} {flag} {good}");
            assert!(parse(args(&line)).is_ok(), "{line}");
        }
        for bad in ["0", "257", "many"] {
            let refused = ArgsError::Invalid(flag, bad.to_owned());
            assert_eq!(parse(args(&format!("{listen} {flag} {bad}"))), Err(refused));
        }
        let twice = format!("{listen} {flag} 2 {flag} 3");
        assert_eq!(parse(args(&twice)), Err(ArgsError::Repeated(flag)));
    }
}
