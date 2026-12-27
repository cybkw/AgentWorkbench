//! Rank the interfaces a phone can reach, independently of outbound proxy routing.
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr};
use windows_sys::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfEntry2, GetIpForwardTable2, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211,
    MIB_IF_ROW2, MIB_IPFORWARD_ROW2,
};
use windows_sys::Win32::Networking::WinSock::AF_INET;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Link {
    Tailscale,
    RoutedLan,
    Lan,
    Other,
}

pub struct Address {
    pub ip: Ipv4Addr,
    pub name: String,
    pub link: Link,
}

fn hardware_lan(index: u32) -> bool {
    let mut row = MIB_IF_ROW2 {
        InterfaceIndex: index,
        ..Default::default()
    };
    // SAFETY: the index selects the adapter, all other input fields are zeroed.
    let result = unsafe { GetIfEntry2(&mut row) };
    // HardwareInterface is the first bit of InterfaceAndOperStatusFlags (netioapi.h).
    result == 0
        && row.InterfaceAndOperStatusFlags._bitfield & 1 != 0
        && matches!(row.Type, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
}

fn gateway_indices() -> HashSet<u32> {
    let mut table = std::ptr::null_mut();
    // SAFETY: the OS returns a table of NumEntries rows for the requested family.
    // Copy only interface indices, then release the table with the matching API.
    unsafe {
        if GetIpForwardTable2(AF_INET, &mut table) != 0 || table.is_null() {
            return HashSet::new();
        }
        let rows = std::slice::from_raw_parts(
            std::ptr::addr_of!((*table).Table).cast::<MIB_IPFORWARD_ROW2>(),
            (*table).NumEntries as usize,
        );
        let indices = rows
            .iter()
            .filter(|r| {
                r.DestinationPrefix.PrefixLength == 0
                    && r.NextHop.si_family == AF_INET
                    && r.NextHop.Ipv4.sin_addr.S_un.S_addr != 0
            })
            .map(|r| r.InterfaceIndex)
            .collect();
        FreeMibTable(table.cast());
        indices
    }
}

fn candidate(ip: Ipv4Addr, name: String, hardware: bool, gateway: bool) -> Option<Address> {
    let shared = matches!(ip.octets(), [100, 64..=127, _, _]);
    if !ip.is_private() && !shared {
        return None;
    }
    let link = if shared && name.to_ascii_lowercase().contains("tailscale") {
        Link::Tailscale
    } else if hardware && gateway {
        Link::RoutedLan
    } else if hardware {
        Link::Lan
    } else {
        Link::Other
    };
    Some(Address { ip, name, link })
}

fn ranked(mut entries: Vec<Address>) -> Vec<Address> {
    entries.sort_by_key(|a| (a.link, a.ip));
    let mut seen = HashSet::new();
    entries.retain(|a| seen.insert(a.ip));
    entries
}

pub(super) fn addresses() -> Vec<Address> {
    let gateways = gateway_indices();
    ranked(
        if_addrs::get_if_addrs()
            .unwrap_or_default()
            .into_iter()
            .filter(|interface| interface.is_oper_up())
            .filter_map(|interface| {
                let IpAddr::V4(ip) = interface.ip() else {
                    return None;
                };
                candidate(
                    ip,
                    interface.name,
                    interface.index.is_some_and(hardware_lan),
                    interface.index.is_some_and(|idx| gateways.contains(&idx)),
                )
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_lan_precedes_tunnels_even_when_the_proxy_installs_a_default_route() {
        let entries = ranked(vec![
            candidate([172, 18, 0, 1].into(), "xray_tun".into(), false, false).unwrap(),
            candidate([10, 0, 0, 1].into(), "VPN".into(), false, true).unwrap(),
            candidate([100, 65, 3, 2].into(), "Tunnel".into(), false, false).unwrap(),
            candidate([10, 1, 0, 2].into(), "Wi-Fi".into(), true, false).unwrap(),
            candidate([192, 168, 1, 6].into(), "以太网".into(), true, true).unwrap(),
        ]);
        assert_eq!(entries[0].name, "以太网");
        assert_eq!(entries[1].name, "Wi-Fi");
        assert_eq!(entries.len(), 5);
    }

    #[test]
    fn tailscale_is_preserved_and_public_or_unusable_ips_are_excluded() {
        let entries = ranked(vec![
            candidate([192, 168, 1, 6].into(), "LAN".into(), true, true).unwrap(),
            candidate([100, 64, 0, 1].into(), "Tailscale".into(), false, false).unwrap(),
            candidate([100, 64, 0, 1].into(), "Another".into(), false, false).unwrap(),
        ]);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].link, Link::Tailscale);
        for ip in [
            [127, 0, 0, 1],
            [169, 254, 0, 3],
            [0, 0, 0, 0],
            [100, 128, 0, 1],
            [203, 0, 113, 2],
        ] {
            assert!(candidate(ip.into(), "Tailscale".into(), true, true).is_none());
        }
    }
}
