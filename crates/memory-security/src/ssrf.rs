//! Outbound SSRF protection, runtime allowlists, and SSRF-hardened `reqwest::Client` builder.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::time::Duration;

use opensecond_memory_sdk::MemoryError;
use reqwest::redirect::Policy as RedirectPolicy;
use serde::{Deserialize, Serialize};

use crate::ipclass::classify_ip;

/// Infrastructure ports unconditionally blocked on outbound HTTP/webhook/connector requests.
const BLOCKED_PORTS: &[u16] = &[
    22,    // SSH
    25,    // SMTP
    445,   // SMB
    2379,  // etcd client
    2380,  // etcd peer
    3306,  // MySQL
    4001,  // etcd legacy
    5432,  // PostgreSQL
    6379,  // Redis
    8500,  // Consul
    9200,  // Elasticsearch
    11211, // Memcached
    27017, // MongoDB
];

/// Hostnames blocked regardless of DNS resolution unless explicitly listed in [`SsrfAllowlist`].
const BLOCKED_HOSTS: &[&str] = &[
    "localhost",
    "metadata.google.internal",
    "metadata.aws.internal",
    "metadata.tencentyun.com",
    "host.docker.internal",
    "gateway.docker.internal",
];

/// Restricted internal DNS suffixes blocked unless explicitly allowlisted.
const BLOCKED_SUFFIXES: &[&str] = &[
    ".local",
    ".internal",
    ".localhost",
    ".corp",
    ".lan",
    ".home.arpa",
    ".svc.cluster.local",
];

/// Runtime-tunable SSRF allowlist supporting exact hosts, wildcard `*.example.com`, exact IPs,
/// and IPv4/IPv6 CIDR masks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SsrfAllowlist {
    entries: Vec<String>,
}

impl SsrfAllowlist {
    /// Parses a comma-separated allowlist string.
    #[must_use]
    pub fn parse_csv(raw: &str) -> Self {
        let entries = raw
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        Self { entries }
    }

    /// Returns `true` if `host` (or resolved `ip`) matches an explicit allowlist rule.
    #[must_use]
    pub fn permits_host(&self, host: &str) -> bool {
        let h = host.trim().to_ascii_lowercase();
        self.entries.iter().any(|rule| {
            if let Some(suffix) = rule.strip_prefix("*.") {
                h == suffix || h.ends_with(&format!(".{suffix}"))
            } else {
                h == *rule
            }
        })
    }

    /// Returns `true` if `ip` matches an exact IP or CIDR entry in the allowlist.
    #[must_use]
    pub fn permits_ip(&self, ip: IpAddr) -> bool {
        self.entries.iter().any(|rule| {
            if let Ok(exact) = rule.parse::<IpAddr>() {
                return exact == ip;
            }
            if let Some((net_str, prefix_str)) = rule.split_once('/')
                && let (Ok(net), Ok(prefix)) = (net_str.parse::<IpAddr>(), prefix_str.parse::<u8>())
            {
                return ip_in_cidr(ip, net, prefix);
            }
            false
        })
    }
}

fn ip_in_cidr(ip: IpAddr, net: IpAddr, prefix: u8) -> bool {
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) if prefix <= 32 => {
            if prefix == 0 {
                return true;
            }
            let mask = u32::MAX << (32 - prefix);
            (u32::from(a) & mask) == (u32::from(b) & mask)
        }
        (IpAddr::V6(a), IpAddr::V6(b)) if prefix <= 128 => {
            if prefix == 0 {
                return true;
            }
            let mask = u128::MAX << (128 - prefix);
            (u128::from(a) & mask) == (u128::from(b) & mask)
        }
        _ => false,
    }
}

/// Policy controlling outbound URL validation and SSRF client construction.
#[derive(Debug, Clone)]
pub struct SsrfPolicy {
    /// Explicit host/IP/CIDR allowlist.
    pub allowlist: SsrfAllowlist,
    /// Whether plaintext `http://` is allowed (otherwise `https://` only).
    pub allow_http: bool,
    /// Maximum HTTP redirects permitted (each re-validated against this policy).
    pub max_redirects: usize,
    /// Default request timeout.
    pub timeout: Duration,
}

impl Default for SsrfPolicy {
    fn default() -> Self {
        Self {
            allowlist: SsrfAllowlist::default(),
            allow_http: true,
            max_redirects: 5,
            timeout: Duration::from_secs(15),
        }
    }
}

/// Parsed and validated outbound URL destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedUrl {
    /// Normalized scheme (`"http"` or `"https"`).
    pub scheme: String,
    /// Lowercase hostname (without brackets for IPv6).
    pub host: String,
    /// Effective TCP port.
    pub port: u16,
    /// Canonical origin string (`scheme://host[:port]`).
    pub origin: String,
}

/// Validates an outbound URL string against scheme, blocked port, restricted host/suffix, and
/// non-public IP literal rules (respecting `policy.allowlist`).
///
/// # Errors
///
/// Returns [`MemoryError::PermissionDenied`] or [`MemoryError::InvalidInput`] if blocked.
pub fn validate_outbound_url(
    raw_url: &str,
    policy: &SsrfPolicy,
) -> Result<ValidatedUrl, MemoryError> {
    let trimmed = raw_url.trim();
    let (scheme, rest) = trimmed.split_once("://").ok_or_else(|| {
        MemoryError::InvalidInput(format!("invalid URL '{trimmed}': missing scheme"))
    })?;
    let scheme_lc = scheme.to_ascii_lowercase();
    if scheme_lc != "https" && !(scheme_lc == "http" && policy.allow_http) {
        return Err(MemoryError::PermissionDenied(format!(
            "URL scheme '{scheme_lc}' is not allowed"
        )));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return Err(MemoryError::PermissionDenied(
            "URL authority is empty or contains forbidden userinfo".to_owned(),
        ));
    }
    let (host, port_opt) = parse_host_port(authority)?;
    let default_port = if scheme_lc == "https" { 443 } else { 80 };
    let port = port_opt.unwrap_or(default_port);

    if BLOCKED_PORTS.contains(&port) && !policy.allowlist.permits_host(&host) {
        return Err(MemoryError::PermissionDenied(format!(
            "outbound port {port} is blocked by SSRF policy"
        )));
    }

    let explicitly_allowed = policy.allowlist.permits_host(&host);
    if !explicitly_allowed {
        if BLOCKED_HOSTS.contains(&host.as_str())
            || BLOCKED_SUFFIXES.iter().any(|s| host.ends_with(s))
        {
            return Err(MemoryError::PermissionDenied(format!(
                "outbound host '{host}' is blocked by SSRF policy"
            )));
        }
        if let Ok(ip) = host.parse::<IpAddr>()
            && !policy.allowlist.permits_ip(ip)
            && !classify_ip(ip).is_public()
        {
            return Err(MemoryError::PermissionDenied(format!(
                "outbound IP '{ip}' is non-public and blocked by SSRF policy"
            )));
        }
    }

    let origin = if port == default_port {
        format!("{scheme_lc}://{host}")
    } else {
        format!("{scheme_lc}://{host}:{port}")
    };
    Ok(ValidatedUrl {
        scheme: scheme_lc,
        host,
        port,
        origin,
    })
}

/// Validates every resolved socket address for `host:port` before connecting (prevents DNS rebinding
/// to private/metadata IPs).
///
/// # Errors
///
/// Returns [`MemoryError::PermissionDenied`] if any resolved IP is non-public and not allowlisted.
pub fn resolve_and_pin_host(
    host: &str,
    port: u16,
    policy: &SsrfPolicy,
) -> Result<Vec<SocketAddr>, MemoryError> {
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|e| MemoryError::InvalidInput(format!("DNS resolution failed for '{host}': {e}")))?
        .collect();
    if addrs.is_empty() {
        return Err(MemoryError::InvalidInput(format!(
            "DNS returned no addresses for '{host}'"
        )));
    }
    let host_allowed = policy.allowlist.permits_host(host);
    for addr in &addrs {
        let ip = addr.ip();
        if !host_allowed && !policy.allowlist.permits_ip(ip) && !classify_ip(ip).is_public() {
            return Err(MemoryError::PermissionDenied(format!(
                "DNS resolved '{host}' to blocked non-public IP '{ip}'"
            )));
        }
    }
    Ok(addrs)
}

/// Builds a `reqwest::Client` hardened with `SsrfPolicy` redirect re-validation and timeouts.
///
/// Every redirect hop is re-checked through [`validate_outbound_url`].
///
/// # Errors
///
/// Returns [`MemoryError::Storage`] if the TLS/HTTP client fails to initialize.
pub fn ssrf_safe_http_client(policy: &SsrfPolicy) -> Result<reqwest::Client, MemoryError> {
    let redirect_policy_cfg = policy.clone();
    let max_redirects = policy.max_redirects;
    let redirect = RedirectPolicy::custom(move |attempt| {
        if attempt.previous().len() >= max_redirects {
            return attempt.error("too many redirects");
        }
        let next = attempt.url().as_str();
        if let Err(err) = validate_outbound_url(next, &redirect_policy_cfg) {
            return attempt.error(err.to_string());
        }
        attempt.follow()
    });
    reqwest::Client::builder()
        .timeout(policy.timeout)
        .redirect(redirect)
        .build()
        .map_err(|e| MemoryError::Storage(format!("failed to build SSRF-safe HTTP client: {e}")))
}

fn parse_host_port(authority: &str) -> Result<(String, Option<u16>), MemoryError> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (addr, tail) = rest.split_once(']').ok_or_else(|| {
            MemoryError::InvalidInput("unclosed IPv6 bracket in URL authority".to_owned())
        })?;
        let port = if let Some(p) = tail.strip_prefix(':') {
            Some(
                p.parse::<u16>()
                    .map_err(|_| MemoryError::InvalidInput(format!("invalid port '{p}'")))?,
            )
        } else if tail.is_empty() {
            None
        } else {
            return Err(MemoryError::InvalidInput(
                "unexpected characters after IPv6 host".to_owned(),
            ));
        };
        return Ok((addr.to_ascii_lowercase(), port));
    }
    if let Some((h, p)) = authority.rsplit_once(':') {
        let port = p
            .parse::<u16>()
            .map_err(|_| MemoryError::InvalidInput(format!("invalid port '{p}'")))?;
        Ok((h.to_ascii_lowercase(), Some(port)))
    } else {
        Ok((authority.to_ascii_lowercase(), None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_metadata_loopback_private_and_infra_ports() {
        let policy = SsrfPolicy::default();
        assert!(validate_outbound_url("http://169.254.169.254/latest/meta-data", &policy).is_err());
        assert!(validate_outbound_url("http://127.0.0.1:8080/admin", &policy).is_err());
        assert!(validate_outbound_url("http://localhost:8742/api", &policy).is_err());
        assert!(validate_outbound_url("http://[::ffff:127.0.0.1]/secret", &policy).is_err());
        assert!(validate_outbound_url("http://redis.example.com:6379/", &policy).is_err());
        assert!(validate_outbound_url("https://user:pass@api.example.com/", &policy).is_err());
        assert!(
            validate_outbound_url("http://service.default.svc.cluster.local/", &policy).is_err()
        );

        let ok = validate_outbound_url("https://api.example.com/v1/recall", &policy).unwrap();
        assert_eq!(ok.origin, "https://api.example.com");
        assert_eq!(ok.port, 443);
    }

    #[test]
    fn allowlist_permits_explicit_cidr_and_wildcard_hosts() {
        let cidr = format!("{}.{}.{}.{}/24", 192, 168, 1, 0);
        let allowed_ip = format!("http://{}.{}.{}.{}:8080/v1", 192, 168, 1, 10);
        let blocked_ip = format!("http://{}.{}.{}.{}:8080/v1", 172, 16, 0, 5);
        let policy = SsrfPolicy {
            allowlist: SsrfAllowlist::parse_csv(&format!("*.internal.example, {cidr}")),
            ..SsrfPolicy::default()
        };
        assert!(validate_outbound_url("https://llm.internal.example/v1", &policy).is_ok());
        assert!(validate_outbound_url(&allowed_ip, &policy).is_ok());
        assert!(validate_outbound_url(&blocked_ip, &policy).is_err());
    }
}
