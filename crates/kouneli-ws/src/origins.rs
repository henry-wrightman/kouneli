//! Which pages may open a connection (spec §7, ADR 0014 decision 4): the
//! handshake's `Origin` must be one the operator lists, or a page on this
//! machine when none is listed. That stops other sites from using a
//! visitor's browser to reach the gateway. It authenticates no one, since a
//! program that isn't a browser can send any origin.

use std::fmt;

/// The most origins an operator can list.
pub const ORIGINS_MAX: usize = 16;

/// The hosts a page on this machine is served from.
const LOOPBACK_HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];

/// The origins a gateway allows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origins {
    /// Lowercase, each checked; empty allows only this machine's pages.
    listed: Vec<String>,
}

/// Why a list of origins was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OriginsError {
    /// This isn't an origin: scheme http or https, a host and an optional port.
    Invalid(String),
    /// More than [`ORIGINS_MAX`].
    TooMany,
    /// An empty list, which would allow nothing.
    Empty,
}

impl Origins {
    /// Only pages on this machine: `localhost`, `127.0.0.1` or `[::1]`, over http
    /// or https, on any port.
    #[must_use]
    pub const fn loopback() -> Self {
        Self { listed: Vec::new() }
    }

    /// Only the pages of these origins, compared regardless of case. A
    /// scheme's default port, 80 or 443, is dropped, as browsers leave it
    /// out.
    ///
    /// # Errors
    ///
    /// [`OriginsError`] if any isn't an origin, if there are more than
    /// [`ORIGINS_MAX`], or if there are none.
    pub fn listed<'a>(origins: impl IntoIterator<Item = &'a str>) -> Result<Self, OriginsError> {
        let mut listed = Vec::new();
        for origin in origins {
            if listed.len() == ORIGINS_MAX {
                return Err(OriginsError::TooMany);
            }
            if parse(origin).is_none() {
                return Err(OriginsError::Invalid(origin.to_owned()));
            }
            listed.push(canonical(origin));
        }
        if listed.is_empty() {
            return Err(OriginsError::Empty);
        }
        Ok(Self { listed })
    }

    /// Whether a page of `origin` may connect.
    #[must_use]
    pub fn allows(&self, origin: &str) -> bool {
        if self.listed.is_empty() {
            return parse(origin)
                .is_some_and(|host| LOOPBACK_HOSTS.iter().any(|h| h.eq_ignore_ascii_case(host)));
        }
        self.listed.iter().any(|o| o.eq_ignore_ascii_case(origin))
    }
}

/// `origin` as browsers send it: lowercase, without its scheme's default
/// port. `origin` has been checked to be one.
fn canonical(origin: &str) -> String {
    let lower = origin.to_ascii_lowercase();
    let default = if lower.starts_with("https://") {
        ":443"
    } else {
        ":80"
    };
    lower
        .strip_suffix(default)
        .map_or_else(|| lower.clone(), str::to_owned)
}

/// The host of `origin` if it is `http` or `https`, a host, and an optional
/// port from 1 to 65535: nothing else, not even a trailing slash.
fn parse(origin: &str) -> Option<&str> {
    let (scheme, rest) = origin.split_once("://")?;
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return None;
    }
    let (host, port) = split_port(rest)?;
    (host_ok(host) && port_ok(port)).then_some(host)
}

/// `rest` as its host and its port, if it has one. An IPv6 address keeps
/// its brackets, as browsers send it.
fn split_port(rest: &str) -> Option<(&str, Option<&str>)> {
    let end = if rest.starts_with('[') {
        rest.find(']')?.checked_add(1)?
    } else {
        rest.find(':').unwrap_or(rest.len())
    };
    let (host, after) = (rest.get(..end)?, rest.get(end..)?);
    if after.is_empty() {
        return Some((host, None));
    }
    Some((host, Some(after.strip_prefix(':')?)))
}

/// A name or an IPv4 address of letters, digits, dots and hyphens, or an
/// IPv6 address in brackets.
fn host_ok(host: &str) -> bool {
    match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(address) => {
            !address.is_empty() && address.chars().all(|c| c.is_ascii_hexdigit() || c == ':')
        }
        None => {
            !host.is_empty()
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        }
    }
}

/// No port, or digits naming one from 1 to 65535.
fn port_ok(port: Option<&str>) -> bool {
    port.is_none_or(|port| {
        !port.is_empty()
            && port.chars().all(|c| c.is_ascii_digit())
            && port.parse::<u16>().is_ok_and(|p| p > 0)
    })
}

impl fmt::Display for OriginsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(origin) => write!(
                f,
                "`{origin}` isn't an origin: scheme http or https, a host and an optional port"
            ),
            Self::TooMany => write!(f, "at most {ORIGINS_MAX} origins can be listed"),
            Self::Empty => write!(
                f,
                "an empty list allows nothing: list none to allow this machine's pages"
            ),
        }
    }
}

impl std::error::Error for OriginsError {}

#[cfg(test)]
mod tests;
