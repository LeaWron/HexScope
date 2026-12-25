pub fn valid(ip: &str, base: &str) -> bool {
    let Ok(addr) = ip.parse::<std::net::Ipv4Addr>() else {
        return false;
    };
    let Some(token) = base.strip_prefix(&format!("http://{addr}:18742/")) else {
        return false;
    };
    matches!(addr.octets(), [100, 64..=127, _, _])
        && ip == addr.to_string()
        && token.len() >= 32
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
