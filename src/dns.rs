use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use reqwest::dns::{Name, Resolve, Resolving};
use url::{Host, Url};

#[derive(Clone, Default, Debug)]
pub struct ValidateDnsResolver;

impl Resolve for ValidateDnsResolver {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            tracing::debug!("resolving {}", name.as_str());

            Ok(Box::new(parse_name_to_ips(&name).await.into_iter())
                as Box<dyn Iterator<Item = SocketAddr> + Send>)
        })
    }
}

async fn parse_name_to_ips(name: &Name) -> Vec<SocketAddr> {
    let lookup = tokio::net::lookup_host(format!("{}:443", name.as_str())).await;

    match lookup {
        Err(e) => {
            tracing::warn!("Failed to lookup host {}: {:?}", name.as_str(), e);
            vec![]
        }
        Ok(iter) => iter.filter(|addr| !is_disallowed_ip(addr.ip())).collect(),
    }
}

pub fn validate_url(url: &Url) -> bool {
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }

    match url.host() {
        Some(Host::Domain(_)) => true, // covered by the DNS resolver
        Some(Host::Ipv4(ip)) => !is_disallowed_ip(IpAddr::V4(ip)),
        Some(Host::Ipv6(ip)) => !is_disallowed_ip(IpAddr::V6(ip)),
        _ => false,
    }
}

/// Most of this function has been stolen from IpAddr::is_global().
///
/// Since that's still an unstable rust feature, we'll use this for now.
fn is_disallowed_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback() // 127.0.0.0/8
                || v4.is_private() // 10.0.0.0/8 | 192.168.0.0/16 | 172.16.0.0/12
                || v4.is_link_local() // covers 169.254.169.254 cloud metadata
                || matches!(v4.octets(), [168, 63, 129, 16]) // 168.63.129.16 Azure WireServer
                || v4.is_unspecified() // 0.0.0.0
                || v4.is_broadcast() // 255.255.255.255
                || v4.is_documentation() // 192.0.2.0/24 | 198.51.100.0/24 | 203.0.113.0/24
                || v4.is_multicast() // 224.0.0.0/4
                || is_shared_nat(v4) // 100.64.0.0/10 CGNAT
                || is_ietf_protocol_assignment(v4) // 192.0.0.0/24, (except 192.0.0.9, 192.0.0.10)
                || is_reserved(v4) // 240.0.0.0/4
                || is_benchmarking(v4) // 198.18.0.0/15
                || v4.octets()[0] == 0 // 0.0.0.0/8
        }
        IpAddr::V6(v6) => {
            v6.is_loopback() // ::1
            || v6.is_unspecified() // ::
            || v6.is_unique_local() // fc00::/7
            || v6.is_unicast_link_local() // fe80::/10
            || (v6.segments()[0] == 0x2001 && v6.segments()[1] == 0xdb8) // 2001:db8::/32 documentation
            || v6.is_multicast() // ff00::/8
            || v6
                .to_ipv4()
                .is_some_and(|v4| is_disallowed_ip(IpAddr::V4(v4)))
            || is_disallowed_6to4(v6) // 2002::/16
            || is_disallowed_nat64(v6) // 64:ff9b::/96
            || (v6.segments()[0] == 0x0064 && v6.segments()[1] == 0xff9b && v6.segments()[2] == 0x0001) // 64:ff9b:1::/48 (RFC 8215)
            || is_disallowed_teredo(v6) // 2001:0000::/32
            || matches!(v6.segments(), [0x0100, 0, 0, 0, _, _, _, _]) // discard-only block (RFC 6666)
        }
    }
}

/// Denies ipv4 like `100.64.0.0/10`, used for CGNAT
fn is_shared_nat(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    o[0] == 100 && (o[1] & 0b1100_0000) == 0b0100_0000
}

fn is_ietf_protocol_assignment(v4: Ipv4Addr) -> bool {
    v4.octets()[0] == 192
        && v4.octets()[1] == 0
        && v4.octets()[2] == 0
        && v4.octets()[3] != 9
        && v4.octets()[3] != 10
}

fn is_reserved(v4: Ipv4Addr) -> bool {
    (v4.octets()[0] & 0xf0) == 240
}

fn is_benchmarking(v4: Ipv4Addr) -> bool {
    v4.octets()[0] == 198 && (v4.octets()[1] & 0xfe) == 18
}

fn is_disallowed_6to4(v6: Ipv6Addr) -> bool {
    let s = v6.segments();
    if s[0] != 0x2002 {
        return false;
    }

    let [o1, o2] = s[1].to_be_bytes();
    let [o3, o4] = s[2].to_be_bytes();

    is_disallowed_ip(IpAddr::V4(Ipv4Addr::new(o1, o2, o3, o4)))
}

fn is_disallowed_nat64(v6: Ipv6Addr) -> bool {
    let s = v6.segments();
    if s[0] != 0x0064 || s[1] != 0xff9b {
        return false;
    }

    let [o1, o2] = s[6].to_be_bytes();
    let [o3, o4] = s[7].to_be_bytes();

    is_disallowed_ip(IpAddr::V4(Ipv4Addr::new(o1, o2, o3, o4)))
}

fn is_disallowed_teredo(v6: Ipv6Addr) -> bool {
    let s = v6.segments();
    if s[0] != 0x2001 || s[1] != 0x0000 {
        return false;
    }

    let obf_ip = ((s[6] as u32) << 16) | s[7] as u32;
    is_disallowed_ip(IpAddr::V4(Ipv4Addr::from_bits(obf_ip ^ 0xffff_ffff)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::IpAddr, str::FromStr};

    #[test]
    fn flags_private_and_special_ranges() {
        let cases: &[(&str, bool)] = &[
            ("127.0.0.1", true),
            ("10.0.0.5", true),
            ("172.16.0.1", true),
            ("192.168.1.1", true),
            ("169.254.169.254", true), // cloud metadata
            ("168.63.129.16", true),   // cloud metadata
            ("100.64.0.1", true),      // CGNAT
            ("0.12.34.56", true),
            ("8.8.8.8", false),
            ("1.1.1.1", false),
        ];
        for (ip, expected) in cases {
            let addr: IpAddr = ip.parse().unwrap();
            assert_eq!(is_disallowed_ip(addr), *expected, "failed for {ip}");
        }
    }

    #[test]
    fn flags_ipv6_special_ranges() {
        assert!(is_disallowed_ip("::1".parse().unwrap()));
        assert!(is_disallowed_ip("fc00::1".parse().unwrap()));
        assert!(is_disallowed_ip("fe80::1".parse().unwrap()));
        assert!(!is_disallowed_ip("2606:4700:4700::1111".parse().unwrap())); // public
        assert!(is_disallowed_ip("100::1".parse().unwrap()));
        // 6to4
        assert!(is_disallowed_ip("2002:7f00:0001::".parse().unwrap())); // 2002:127.0.0.1::
        assert!(is_disallowed_ip("2002:a9fe:a9fe::".parse().unwrap())); // 2002:169.254.169.254::
        assert!(!is_disallowed_ip("2002:0808:0808::".parse().unwrap())); // 2002:8.8.8.8::
        // NAT64
        assert!(is_disallowed_ip("64:ff9b::7f00:0001".parse().unwrap())); // 64:ff9b::127.0.0.1
        assert!(is_disallowed_ip("64:ff9b::a9fe:a9fe".parse().unwrap())); // 64:ff9b::169.254.169.254
        assert!(!is_disallowed_ip("64:ff9b::0808:0808".parse().unwrap())); // 64:ff9b::8.8.8.8
        // Teredo
        assert!(is_disallowed_ip("2001:0::80ff:fffe".parse().unwrap())); // Teredo client IP 127.0.0.1
        assert!(!is_disallowed_ip("2001:0::f7f7:f7f7".parse().unwrap())); // Teredo client IP 8.8.8.8
    }

    #[test]
    fn validate_special_urls() {
        assert!(!validate_url(&Url::from_str("ftp://test").unwrap()));
        assert!(!validate_url(&Url::from_str("file:///etc/passwd").unwrap()));
        assert!(!validate_url(&Url::from_str("data:,x").unwrap()));
        assert!(!validate_url(&Url::from_str("http://127.0.0.1/").unwrap()));
        assert!(!validate_url(&Url::from_str("http://[::1]/").unwrap()));
        assert!(!validate_url(&Url::from_str("http://169.254.169.254/latest/meta-data").unwrap()));
        assert!(!validate_url(&Url::from_str("http://2130706433/").unwrap()));
        assert!(!validate_url(&Url::from_str("http://0x7f000001/").unwrap()));
        assert!(validate_url(&Url::from_str("http://8.8.8.8/").unwrap()));
        assert!(validate_url(&Url::from_str("http://localhost/").unwrap())); // checked by the DNS resolver
    }
}
