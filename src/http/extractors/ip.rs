use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use actix_web::{
    FromRequest, HttpRequest,
    http::header::{HeaderMap, X_FORWARDED_FOR},
    web,
};
use ipnetwork::{IpNetwork, Ipv4Network, Ipv6Network};

use crate::{config::AppData, http::error::ApiError, rate_limit::IpKey};

const LOOPBACK_V4: IpNetwork =
    IpNetwork::V4(Ipv4Network::new_checked(Ipv4Addr::new(127, 0, 0, 0), 8).unwrap());
const LOOPBACK_V6: IpNetwork =
    IpNetwork::V6(Ipv6Network::new_checked(Ipv6Addr::LOCALHOST, 128).unwrap());
const LOOPBACKS: [IpNetwork; 2] = [LOOPBACK_V4, LOOPBACK_V6];

pub struct ClientIp(pub IpAddr);

impl From<ClientIp> for IpKey {
    fn from(client_ip: ClientIp) -> Self {
        IpKey::from(client_ip.0)
    }
}

impl FromRequest for ClientIp {
    type Error = ApiError;
    type Future = std::future::Ready<Result<Self, Self::Error>>;

    fn from_request(req: &HttpRequest, _payload: &mut actix_web::dev::Payload) -> Self::Future {
        std::future::ready(resolve_client_ip(req))
    }
}

fn resolve_client_ip(req: &HttpRequest) -> Result<ClientIp, ApiError> {
    let peer_addr = req
        .peer_addr()
        .ok_or(ApiError::InternalError("no client IP detected".into()))?
        .ip()
        .to_canonical();
    let data = req.app_data::<web::Data<AppData>>().unwrap().clone();
    let headers = req.headers().clone();

    resolve_client_ip_inner(peer_addr, &headers, data.trusted_proxies())
}

fn resolve_client_ip_inner(
    peer_addr: IpAddr,
    headers: &HeaderMap,
    trusted_proxies: &[IpNetwork],
) -> Result<ClientIp, ApiError> {
    if !is_trusted(peer_addr.clone(), trusted_proxies) {
        return Ok(ClientIp(peer_addr));
    }

    let Ok(lines) = headers
        .get_all(X_FORWARDED_FOR)
        .map(|value| value.to_str())
        .collect::<Result<Vec<_>, _>>()
    else {
        return Ok(ClientIp(peer_addr));
    };

    let Ok(addresses) = lines
        .iter()
        .flat_map(|line| line.split(',').map(|x| x.trim()))
        .map(|x| {
            x.parse::<SocketAddr>()
                .map(|s| s.ip())
                .or_else(|_| x.parse::<IpAddr>())
                .map(|x| x.to_canonical())
        })
        .collect::<Result<Vec<IpAddr>, _>>()
    else {
        return Ok(ClientIp(peer_addr));
    };

    Ok(ClientIp(
        addresses
            .iter()
            .copied()
            .rev()
            .find(|&x| !is_trusted(x, trusted_proxies))
            .or(addresses.first().cloned())
            .unwrap_or(peer_addr),
    ))
}

fn is_trusted(ip: IpAddr, trusted_proxies: &[IpNetwork]) -> bool {
    LOOPBACKS
        .iter()
        .chain(trusted_proxies)
        .any(|network| network.contains(ip))
}

#[cfg(test)]
mod tests {
    use actix_web::{http::header::HeaderValue, test::TestRequest};

    use super::*;

    const PROXY: &str = "10.0.0.1";
    const PROXY_NET: &str = "10.0.0.0/8";
    const CDN_NET: &str = "192.0.2.0/24";
    const CLIENT: &str = "203.0.113.7";
    const SPOOFED: &str = "198.51.100.9";

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn xff(lines: &[&str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for line in lines {
            headers.append(X_FORWARDED_FOR, HeaderValue::from_str(line).unwrap());
        }
        headers
    }

    fn resolve_headers(peer: &str, headers: &HeaderMap, trusted: &[&str]) -> IpAddr {
        let trusted: Vec<IpNetwork> = trusted.iter().map(|s| s.parse().unwrap()).collect();
        resolve_client_ip_inner(ip(peer), headers, &trusted)
            .ok()
            .unwrap()
            .0
    }

    fn resolve(peer: &str, lines: &[&str], trusted: &[&str]) -> IpAddr {
        resolve_headers(peer, &xff(lines), trusted)
    }

    #[test]
    fn untrusted_peer_is_client() {
        assert_eq!(resolve(CLIENT, &[], &[PROXY_NET]), ip(CLIENT));
    }

    #[test]
    fn untrusted_peer_ignores_forwarded_header() {
        assert_eq!(resolve(CLIENT, &[SPOOFED], &[PROXY_NET]), ip(CLIENT));
        assert_eq!(resolve(CLIENT, &[SPOOFED], &[]), ip(CLIENT));
    }

    #[test]
    fn trusted_peer_without_header_is_client() {
        assert_eq!(resolve(PROXY, &[], &[PROXY_NET]), ip(PROXY));
    }

    #[test]
    fn loopback_is_always_trusted() {
        for peer in ["127.0.0.1", "127.5.5.5", "::1"] {
            assert_eq!(resolve(peer, &[CLIENT], &[]), ip(CLIENT), "peer {peer}");
        }
    }

    #[test]
    fn single_proxy_returns_forwarded_client() {
        assert_eq!(resolve(PROXY, &[CLIENT], &[PROXY_NET]), ip(CLIENT));
    }

    #[test]
    fn spoofed_leftmost_entry_is_ignored() {
        let header = format!("{SPOOFED}, {CLIENT}");
        assert_eq!(resolve(PROXY, &[&header], &[PROXY_NET]), ip(CLIENT));
    }

    #[test]
    fn proxy_chain_skips_trusted_hops() {
        let trusted = [PROXY_NET, CDN_NET];
        assert_eq!(
            resolve(PROXY, &[&format!("{CLIENT}, 192.0.2.10")], &trusted),
            ip(CLIENT)
        );
        assert_eq!(
            resolve(
                PROXY,
                &[&format!("{SPOOFED}, {CLIENT}, 192.0.2.10")],
                &trusted
            ),
            ip(CLIENT)
        );
    }

    #[test]
    fn untrusted_intermediate_hop_is_client() {
        assert_eq!(
            resolve(PROXY, &[&format!("{CLIENT}, 192.0.2.10")], &[PROXY_NET]),
            ip("192.0.2.10")
        );
    }

    #[test]
    fn all_trusted_entries_return_leftmost() {
        assert_eq!(
            resolve(PROXY, &["10.0.0.2, 10.0.0.3"], &[PROXY_NET]),
            ip("10.0.0.2")
        );
    }

    #[test]
    fn multiple_header_lines_keep_order() {
        assert_eq!(resolve(PROXY, &[SPOOFED, CLIENT], &[PROXY_NET]), ip(CLIENT));
        assert_eq!(
            resolve(PROXY, &[CLIENT, "10.0.0.2"], &[PROXY_NET]),
            ip(CLIENT)
        );
    }

    #[test]
    fn invalid_entries_fall_back_to_peer() {
        let cases = [
            "203.0.113.7, nope",
            "nope, 203.0.113.7",
            "203.0.113.7,,10.0.0.2",
            "203.0.113.7,",
            "203.0.113.7:abc",
            "203.0.113.7:99999",
            "",
        ];
        for case in cases {
            assert_eq!(
                resolve(PROXY, &[case], &[PROXY_NET]),
                ip(PROXY),
                "header {case:?}"
            );
        }
    }

    #[test]
    fn ports_are_stripped() {
        assert_eq!(
            resolve(PROXY, &["203.0.113.7:8080"], &[PROXY_NET]),
            ip(CLIENT)
        );
        assert_eq!(
            resolve(PROXY, &["[2001:db8::1]:8080"], &[PROXY_NET]),
            ip("2001:db8::1")
        );
        assert_eq!(
            resolve(PROXY, &["[::ffff:203.0.113.7]:8080"], &[PROXY_NET]),
            ip(CLIENT)
        );
        assert_eq!(
            resolve(PROXY, &["203.0.113.7:8080, 10.0.0.2:443"], &[PROXY_NET]),
            ip(CLIENT)
        );
    }

    #[test]
    fn invalid_entry_in_any_line_falls_back_to_peer() {
        assert_eq!(resolve(PROXY, &["nope", CLIENT], &[PROXY_NET]), ip(PROXY));
    }

    #[test]
    fn non_ascii_header_falls_back_to_peer() {
        let mut headers = HeaderMap::new();
        headers.append(
            X_FORWARDED_FOR,
            HeaderValue::from_bytes(b"203.0.113.7\xff").unwrap(),
        );
        assert_eq!(resolve_headers(PROXY, &headers, &[PROXY_NET]), ip(PROXY));
    }

    #[test]
    fn mapped_entries_are_normalized() {
        assert_eq!(
            resolve(PROXY, &["::ffff:203.0.113.7"], &[PROXY_NET]),
            ip(CLIENT)
        );
        assert_eq!(
            resolve(
                PROXY,
                &[&format!("{CLIENT}, ::ffff:10.0.0.2")],
                &[PROXY_NET]
            ),
            ip(CLIENT)
        );
    }

    #[test]
    fn ipv6_addresses_and_whitespace() {
        assert_eq!(
            resolve(PROXY, &[" 2001:db8::1 ,10.0.0.2 "], &[PROXY_NET]),
            ip("2001:db8::1")
        );
        assert_eq!(
            resolve("2001:db8::10", &[CLIENT], &["2001:db8::/32"]),
            ip(CLIENT)
        );
    }

    #[test]
    fn missing_peer_is_error() {
        let req = TestRequest::default().to_http_request();
        assert!(matches!(
            resolve_client_ip(&req),
            Err(ApiError::InternalError(_))
        ));
    }

    #[actix_web::test]
    async fn mapped_peer_is_normalized() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://localhost/unused")
            .unwrap();
        let data = web::Data::new(AppData::builder(pool).build().unwrap());

        let resolve_peer = |peer: &str| {
            let req = TestRequest::default()
                .peer_addr(peer.parse().unwrap())
                .insert_header((X_FORWARDED_FOR, CLIENT))
                .app_data(data.clone())
                .to_http_request();
            resolve_client_ip(&req).ok().map(|client| client.0)
        };

        assert_eq!(resolve_peer("[::ffff:127.0.0.1]:1234"), Some(ip(CLIENT)));
        assert_eq!(
            resolve_peer("[::ffff:198.51.100.9]:1234"),
            Some(ip(SPOOFED))
        );
    }
}
