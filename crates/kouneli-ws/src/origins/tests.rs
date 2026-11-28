use super::{ORIGINS_MAX, Origins, OriginsError};

#[test]
fn with_none_listed_only_this_machines_pages_are_allowed() {
    let loopback = Origins::loopback();
    for origin in [
        "http://localhost",
        "http://localhost:8080",
        "https://localhost:443",
        "http://127.0.0.1:3000",
        "http://[::1]:5173",
        "HTTP://LOCALHOST:8080",
    ] {
        assert!(loopback.allows(origin), "{origin}");
    }
    for origin in [
        "null",
        "",
        "http://localhost.zone.example",
        "http://zone.example",
        "http://127.0.0.1.zone.example",
        "http://127.0.0.2",
        "file://localhost",
        "ws://localhost",
        "http://localhost/",
        "http://localhost:",
        "http://localhost:65536",
        "http://localhost:80a",
        "http://localhost:+80",
        "http://user@localhost",
    ] {
        assert!(!loopback.allows(origin), "{origin}");
    }
}

#[test]
fn a_listed_origin_is_allowed_exactly_and_only_it() {
    let listed = Origins::listed(["https://zone.example", "http://box.local:8080"]).unwrap();
    assert!(listed.allows("https://zone.example"));
    assert!(listed.allows("HTTPS://Zone.Example"));
    assert!(listed.allows("http://box.local:8080"));
    for origin in [
        "https://zone.example:443",
        "http://zone.example",
        "https://zone.example.evil",
        "http://box.local",
        "http://localhost:8080",
    ] {
        assert!(!listed.allows(origin), "{origin}");
    }
}

#[test]
fn a_default_port_listed_is_dropped_as_browsers_drop_it() {
    let listed = Origins::listed(["https://zone.example:443", "http://box.local:80"]).unwrap();
    assert!(listed.allows("https://zone.example"));
    assert!(listed.allows("http://box.local"));
    let other = Origins::listed(["https://zone.example:80", "http://box.local:443"]).unwrap();
    assert!(other.allows("https://zone.example:80"));
    assert!(!other.allows("https://zone.example"));
    assert!(other.allows("http://box.local:443"));
    assert!(!other.allows("http://box.local"));
}

#[test]
fn only_origins_are_listed() {
    for origin in [
        "",
        "null",
        "zone.example",
        "https://",
        "https://zone.example/",
        "https://zone.example/path",
        "https://zone example",
        "ftp://zone.example",
        "https://zone.example:0",
        "https://zone.example:99999",
        "https://user@zone.example",
        "https://[]",
        "https://[zz::1]",
        "https://[::1",
    ] {
        let listed = Origins::listed([origin]);
        assert_eq!(
            listed,
            Err(OriginsError::Invalid(origin.to_owned())),
            "{origin}"
        );
    }
    assert!(Origins::listed(["https://[::1]:8443", "http://10.0.0.7:80"]).is_ok());
}

#[test]
fn the_list_is_bounded_and_not_empty() {
    let many: Vec<String> = (0..=ORIGINS_MAX)
        .map(|n| format!("https://zone{n}.example"))
        .collect();
    let listed = Origins::listed(many.iter().map(String::as_str));
    assert_eq!(listed, Err(OriginsError::TooMany));
    assert!(Origins::listed(many.iter().take(ORIGINS_MAX).map(String::as_str)).is_ok());
    assert_eq!(
        Origins::listed(Vec::<&str>::new()),
        Err(OriginsError::Empty)
    );
}

#[test]
fn errors_say_what_is_wrong() {
    assert_eq!(
        OriginsError::Invalid("zone.example".to_owned()).to_string(),
        "`zone.example` isn't an origin: scheme http or https, a host and an optional port"
    );
    assert_eq!(
        OriginsError::TooMany.to_string(),
        format!("at most {ORIGINS_MAX} origins can be listed")
    );
    assert_eq!(
        OriginsError::Empty.to_string(),
        "an empty list allows nothing: list none to allow this machine's pages"
    );
}
