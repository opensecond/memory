//! Exhaustive IPv4 and IPv6 classification for SSRF and egress boundary enforcement.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Semantic security class of an IP address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IpClass {
    /// Globally routable public internet address.
    Public,
    /// Unspecified (`0.0.0.0` / `::`).
    Unspecified,
    /// Loopback (`127.0.0.0/8`, `::1`).
    Loopback,
    /// RFC 1918 private IPv4 or RFC 4193 ULA IPv6 (`fc00::/7`).
    Private,
    /// Carrier-Grade NAT (`100.64.0.0/10`, RFC 6598).
    Cgnat,
    /// Link-local (`169.254.0.0/16` incl. cloud metadata, `fe80::/10`).
    LinkLocal,
    /// Multicast (`224.0.0.0/4`, `ff00::/8`).
    Multicast,
    /// Deprecated IPv6 site-local (`fec0::/10`).
    SiteLocalV6,
    /// Documentation / TEST-NET ranges.
    Documentation,
    /// Reserved / benchmarking / broadcast ranges.
    Reserved,
    /// IPv6 transition/translation address embedding an IPv4 address (6to4, Teredo, NAT64, mapped).
    Translated,
}

impl IpClass {
    /// Returns `true` only when the address is safely routable on the public internet.
    #[must_use]
    pub const fn is_public(self) -> bool {
        matches!(self, Self::Public)
    }
}

/// Classifies an [`IpAddr`] into its exact [`IpClass`].
#[must_use]
pub fn classify_ip(ip: IpAddr) -> IpClass {
    match ip {
        IpAddr::V4(v4) => classify_ipv4(v4),
        IpAddr::V6(v6) => classify_ipv6(v6),
    }
}

fn classify_ipv4(ip: Ipv4Addr) -> IpClass {
    let [a, b, c, d] = ip.octets();
    if ip.is_unspecified() {
        return IpClass::Unspecified;
    }
    if ip.is_loopback() {
        return IpClass::Loopback;
    }
    if ip.is_private() {
        return IpClass::Private;
    }
    // 100.64.0.0/10 (RFC 6598 CGNAT)
    if a == 100 && (64..=127).contains(&b) {
        return IpClass::Cgnat;
    }
    if ip.is_link_local() {
        return IpClass::LinkLocal;
    }
    if ip.is_multicast() {
        return IpClass::Multicast;
    }
    if ip.is_documentation() {
        return IpClass::Documentation;
    }
    // 0.0.0.0/8, 192.0.0.0/24, 198.18.0.0/15 (benchmark), 240.0.0.0/4, broadcast
    if a == 0
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19))
        || a >= 240
        || (a == 255 && b == 255 && c == 255 && d == 255)
    {
        return IpClass::Reserved;
    }
    IpClass::Public
}

fn classify_ipv6(ip: Ipv6Addr) -> IpClass {
    if ip.is_unspecified() {
        return IpClass::Unspecified;
    }
    if ip.is_loopback() {
        return IpClass::Loopback;
    }
    if ip.is_multicast() {
        return IpClass::Multicast;
    }
    let segs = ip.segments();
    // IPv4-mapped ::ffff:a.b.c.d -> classify embedded IPv4 (never allow private via v6 map)
    if let Some(v4) = ip.to_ipv4_mapped() {
        let inner = classify_ipv4(v4);
        return if inner.is_public() {
            IpClass::Translated
        } else {
            inner
        };
    }
    // IPv4-compatible ::a.b.c.d (non-zero, non-::1)
    if segs[0..6] == [0, 0, 0, 0, 0, 0] && (segs[6] != 0 || segs[7] > 1) {
        return IpClass::Translated;
    }
    // IPv4-translated ::ffff:0:a.b.c.d
    if segs[0..5] == [0, 0, 0, 0, 0xffff] && segs[5] == 0 {
        return IpClass::Translated;
    }
    // 6to4 2002::/16
    if segs[0] == 0x2002 {
        return IpClass::Translated;
    }
    // Teredo 2001:0000::/32
    if segs[0] == 0x2001 && segs[1] == 0x0000 {
        return IpClass::Translated;
    }
    // Well-known NAT64 64:ff9b::/96 and RFC 8215 64:ff9b:1::/48
    if segs[0] == 0x0064 && segs[1] == 0xff9b {
        return IpClass::Translated;
    }
    // Unique local fc00::/7 (includes AWS IPv6 metadata fd00:ec2::254)
    if (segs[0] & 0xfe00) == 0xfc00 {
        return IpClass::Private;
    }
    // Link-local fe80::/10
    if (segs[0] & 0xffc0) == 0xfe80 {
        return IpClass::LinkLocal;
    }
    // Deprecated site-local fec0::/10
    if (segs[0] & 0xffc0) == 0xfec0 {
        return IpClass::SiteLocalV6;
    }
    // Documentation 2001:db8::/32
    if segs[0] == 0x2001 && segs[1] == 0x0db8 {
        return IpClass::Documentation;
    }
    IpClass::Public
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    #[test]
    fn classifies_ipv4_and_ipv6_ssrf_targets() {
        assert_eq!(
            classify_ip(IpAddr::from_str("8.8.8.8").unwrap()),
            IpClass::Public
        );
        assert_eq!(
            classify_ip(IpAddr::from_str("127.0.0.1").unwrap()),
            IpClass::Loopback
        );
        assert_eq!(
            classify_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5))),
            IpClass::Private
        );
        assert_eq!(
            classify_ip(IpAddr::V4(Ipv4Addr::new(100, 64, 1, 2))),
            IpClass::Cgnat
        );
        assert_eq!(
            classify_ip(IpAddr::from_str("169.254.169.254").unwrap()),
            IpClass::LinkLocal
        );
        assert_eq!(
            classify_ip(IpAddr::from_str("::ffff:127.0.0.1").unwrap()),
            IpClass::Loopback
        );
        assert_eq!(
            classify_ip(IpAddr::from_str("fd00:ec2::254").unwrap()),
            IpClass::Private
        );
        assert_eq!(
            classify_ip(IpAddr::from_str("64:ff9b::169.254.169.254").unwrap()),
            IpClass::Translated
        );
        assert_eq!(
            classify_ip(IpAddr::from_str("2002:7f00:0001::1").unwrap()),
            IpClass::Translated
        );
        assert_eq!(
            classify_ip(IpAddr::from_str("2606:4700:4700::1111").unwrap()),
            IpClass::Public
        );
    }
}
