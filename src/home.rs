// SPDX-License-Identifier: MIT OR Apache-2.0
//! Who is at home: the addresses that a server answers before its owner lets others in.

use std::net::{IpAddr, Ipv6Addr};

/// Whether an address is at home. `own` holds each IPv6 address of this machine with the length of its network.
pub fn at_home(address: IpAddr, own: &[(Ipv6Addr, u8)]) -> bool {
    match address.to_canonical() {
        IpAddr::V4(address) => address.is_loopback() || address.is_private() || address.is_link_local(),
        IpAddr::V6(address) => {
            address.is_loopback()
                || address.is_unique_local()
                || address.is_unicast_link_local()
                || own.iter().any(|&(mine, length)| same_network(address, mine, length))
        }
    }
}

fn same_network(a: Ipv6Addr, b: Ipv6Addr, length: u8) -> bool {
    // A length of 0 would let everyone in, and no home has one.
    let mask = u128::MAX.checked_shl(128 - u32::from(length.min(128))).unwrap_or(0);
    length > 0 && a.to_bits() & mask == b.to_bits() & mask
}

/// This machine's IPv6 addresses now. They change when the provider gives the home a new network.
pub fn own_networks() -> Vec<(Ipv6Addr, u8)> {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    interfaces
        .into_iter()
        .filter_map(|interface| match interface.addr {
            if_addrs::IfAddr::V6(v6) => Some((v6.ip, v6.netmask.to_bits().leading_ones() as u8)),
            if_addrs::IfAddr::V4(_) => None,
        })
        .collect()
}

/// The addresses to put in a pairing link: those that another device at home can reach.
pub fn reachable_addresses(port: u16) -> Vec<String> {
    let interfaces = if_addrs::get_if_addrs().unwrap_or_default();
    let mut out: Vec<IpAddr> = interfaces.iter().map(if_addrs::Interface::ip).filter(|ip| !ip.is_loopback()).collect();
    out.retain(|ip| !matches!(ip, IpAddr::V6(v6) if v6.is_unicast_link_local())); // means nothing on another machine
    out.sort_by_key(IpAddr::is_ipv6);
    out.dedup();
    out.into_iter().take(8).map(|ip| std::net::SocketAddr::new(ip, port).to_string()).collect()
}
