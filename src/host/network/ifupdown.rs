//! Opt-in import of one simple, applied ifupdown IPv4 stanza. Never source
//! shell fragments, guess static addressing from a lease, or change the host.
use super::{
    active_dhcpcd, capture, network_error, optional_network_file, parse_addresses,
    parse_default_gateway, source_links, spec, validate_inherited_routes, wireless_link,
};
use crate::command::CommandRunner;
use crate::config::{DnsConfig, DnsMode, ExplicitNetwork};
use crate::deployment::{NetworkInterface, valid_interface_name};
use crate::host::handoff::HandoffError;
use crate::worker::initrd_network::AddressFamily;
use std::{collections::BTreeSet, net::Ipv4Addr, path::Path};

const UNSUPPORTED: &str = "Need one active ifupdown static IPv4 uplink without hooks, includes or other address policies; use explicit networking";
const MISMATCH: &str = "Static IPv4 configuration does not match the active link, address or gateway; no settings imported";
const DNS: &str = "Need a regular resolv.conf with 1–3 usable IPv4 nameservers; set DNS manually";

/// Return an editable, explicit plan, not automatic ownership evidence.
pub fn import_static_ipv4(
    runner: &mut impl CommandRunner,
) -> Result<(ExplicitNetwork, DnsConfig), HandoffError> {
    import_at(
        &mut crate::command::InspectionRunner(runner),
        Path::new("/"),
    )
}

fn directives(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.starts_with('#'))
}

fn stanza(text: &str) -> Option<(&str, String, Ipv4Addr)> {
    let mut lines = directives(text).map(|s| s.split_ascii_whitespace().collect::<Vec<_>>());
    let mut first = lines.next()?;
    if first == ["auto", "lo"] {
        if lines.next()? != ["iface", "lo", "inet", "loopback"] {
            return None;
        }
        first = lines.next()?;
    }
    let ["auto", name] = first.as_slice() else {
        return None;
    };
    let name = *name;
    if !valid_interface_name(name) || lines.next()? != ["iface", name, "inet", "static"] {
        return None;
    }
    let (mut address, mut mask, mut gateway) = (None, None, None);
    for fields in lines {
        match fields.as_slice() {
            ["address", value] if address.is_none() => address = Some(*value),
            ["netmask", value] if mask.is_none() => mask = Some(*value),
            ["gateway", value] if gateway.is_none() => {
                gateway = Some(value.parse::<Ipv4Addr>().ok()?)
            }
            _ => return None,
        }
    }
    let address = address?;
    let (ip, prefix) = match (address.split_once('/'), mask) {
        (Some((ip, prefix)), None) => (ip, prefix.parse::<u32>().ok()?),
        (None, Some(mask)) => {
            let bits = u32::from(mask.parse::<Ipv4Addr>().ok()?);
            if bits.leading_ones() != bits.count_ones() {
                return None;
            }
            (address, bits.leading_ones())
        }
        _ => return None,
    };
    let ip: Ipv4Addr = ip.parse().ok()?;
    let gateway = gateway?;
    // Off-prefix and point-to-point networks require a deliberate manual plan.
    if !(1..=30).contains(&prefix) || ip == gateway {
        return None;
    }
    let mask = u32::MAX << (32 - prefix);
    let network = u32::from(ip) & mask;
    if [ip, gateway].iter().any(|&addr| {
        let addr = u32::from(addr);
        addr & mask != network || addr == network || addr == (network | !mask)
    }) {
        return None;
    }
    Some((name, format!("{ip}/{prefix}"), gateway))
}

fn import_at(
    runner: &mut impl CommandRunner,
    root: &Path,
) -> Result<(ExplicitNetwork, DnsConfig), HandoffError> {
    let read = |file: &str| {
        optional_network_file(&root.join(file))?.ok_or_else(|| network_error(UNSUPPORTED))
    };
    let text = read("etc/network/interfaces")?;
    let (name, cidr, gateway) = stanza(&text).ok_or_else(|| network_error(UNSUPPORTED))?;
    let state = read("run/network/ifstate")?;
    let expected = format!("{name}={name}");
    if !state
        .lines()
        .filter(|line| *line != "lo=lo")
        .eq([expected.as_str()])
        || wireless_link(root, name)
        || active_dhcpcd(root, name)?.is_some()
        || root
            .join("run/dhcpcd")
            .join(format!("{name}.pid"))
            .try_exists()?
    {
        return Err(network_error(UNSUPPORTED));
    }
    let probe = |runner: &mut _, args: &[&str]| {
        capture(runner, &spec("ip", args, "inspect-static-network"))
    };
    let links = probe(runner, &["-o", "-d", "link", "show"])?;
    let mut ethernet = source_links(&links);
    let link = ethernet.next().ok_or_else(|| network_error(MISMATCH))?;
    if !link.supported
        || link.name != name
        || ethernet.next().is_some()
        || !crate::worker::firstboot::resolve_link(&links, link.mac)
            .is_ok_and(|nic| nic.up && nic.carrier && nic.name == name)
    {
        return Err(network_error(MISMATCH));
    }
    let v4 = probe(runner, &["-o", "-4", "addr", "show", "scope", "global"])?;
    let v6 = probe(runner, &["-o", "-6", "addr", "show", "scope", "global"])?;
    let route = probe(runner, &["-4", "route", "show", "default"])?;
    let gateway = gateway.to_string();
    if !v6.trim().is_empty()
        || v4.lines().count() != 1
        || v4.split_whitespace().nth(1) != Some(name)
        || v4
            .split_whitespace()
            .any(|v| matches!(v, "dynamic" | "temporary" | "secondary" | "deprecated"))
        || parse_addresses(&v4, AddressFamily::Ipv4)? != [cidr.as_str()]
        || !route
            .split_whitespace()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|w| w == ["dev", name])
        || route.split_whitespace().any(|v| v == "dhcp")
        || parse_default_gateway(&route, AddressFamily::Ipv4)?.as_deref() != Some(&gateway)
    {
        return Err(network_error(MISMATCH));
    }
    let network = ExplicitNetwork {
        mac: link.mac.to_ascii_lowercase(),
        ipv4_address: Some(cidr),
        ipv4_gateway: Some(gateway),
        ..Default::default()
    };
    network.validate().map_err(network_error)?;
    let nic = NetworkInterface::from_explicit(name, &network);
    for (flag, family) in [("-4", AddressFamily::Ipv4), ("-6", AddressFamily::Ipv6)] {
        let rules = probe(runner, &[flag, "rule", "show"])?;
        let routes = probe(runner, &[flag, "route", "show", "table", "all"])?;
        if family == AddressFamily::Ipv4
            && !routes
                .lines()
                .any(|l| l.split_whitespace().next() == Some("default"))
        {
            return Err(network_error(MISMATCH));
        }
        validate_inherited_routes(
            &rules,
            &routes,
            family,
            std::slice::from_ref(&nic),
            &BTreeSet::new(),
        )?;
    }
    let mut dns = DnsConfig {
        mode: DnsMode::Static,
        ..Default::default()
    };
    for line in directives(&read("etc/resolv.conf")?) {
        let mut words = line.split_ascii_whitespace();
        if words.next() != Some("nameserver") || dns.servers.len() == 3 {
            return Err(network_error(DNS));
        }
        let ip = words
            .next()
            .and_then(|s| s.parse::<Ipv4Addr>().ok())
            .ok_or_else(|| network_error(DNS))?;
        if words.next().is_some() || ip.is_link_local() {
            return Err(network_error(DNS));
        }
        dns.servers.push(ip.into());
    }
    dns.validate().map_err(|_| network_error(DNS))?;
    Ok((network, dns))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{CommandOutput, MockRunner};
    use crate::test_support::Scratch;

    const SOURCE: &str = "# provider\nauto lo\niface lo inet loopback\n\nauto eth0\niface eth0 inet static\n\taddress 192.0.2.9\n\tnetmask 255.255.255.0\n\tgateway 192.0.2.1\n";
    const LINK: &str = "2: eth0: <BROADCAST,UP,LOWER_UP> mtu 1500 link/ether 52:54:00:12:34:56\n";
    const ADDR: &str = "2: eth0 inet 192.0.2.9/24 scope global eth0\n";
    const ROUTE: &str = "default via 192.0.2.1 dev eth0 onlink\n";
    const RULES: &str = "0: from all lookup local\n32766: from all lookup main\n";

    #[test]
    fn static_stanza_accepts_cidr_or_mask_but_not_hooks_or_ambiguous_networks() {
        let expected = (
            "eth0",
            "192.0.2.9/24".to_owned(),
            Ipv4Addr::new(192, 0, 2, 1),
        );
        assert_eq!(stanza(SOURCE), Some(expected.clone()));
        assert_eq!(
            stanza(&SOURCE.replace(".9\n\tnetmask 255.255.255.0", ".9/24")),
            Some(expected)
        );
        for bad in [
            SOURCE.replace("static", "dhcp"),
            SOURCE.replace("255.255.255.0", "255.0.255.0"),
            SOURCE.replace("192.0.2.1", "198.51.100.1"),
            SOURCE.replace("192.0.2.1", "192.0.2.9"),
            SOURCE.replace("192.0.2.9", "192.0.2.255"),
            SOURCE.replace("255.255.255.0", "255.255.255.255"),
            format!("{SOURCE}post-up echo unsafe\n"),
            format!("{SOURCE}source /etc/network/interfaces.d/*\n"),
            format!("{SOURCE}gateway 192.0.2.254\n"),
            format!("{SOURCE}iface eth0 inet6 auto\n"),
        ] {
            assert!(stanza(&bad).is_none());
        }
    }

    #[test]
    fn import_requires_applied_static_policy_and_matching_live_observations() {
        let root = Scratch::new("ifupdown-static");
        root.write("etc/network/interfaces", SOURCE);
        root.write("run/network/ifstate", "lo=lo\neth0=eth0\n");
        root.write(
            "etc/resolv.conf",
            "nameserver 192.0.2.53\nnameserver 192.0.2.54\n",
        );
        let replies = [
            LINK,
            ADDR,
            "",
            ROUTE,
            RULES,
            "default via 192.0.2.1 dev eth0 onlink\n192.0.2.0/24 dev eth0 proto kernel scope link src 192.0.2.9\n",
            RULES,
            "fe80::/64 dev eth0 proto kernel\n",
        ];
        let run = |lines: [&str; 8]| {
            let mut runner = MockRunner::new(
                lines.map(|s| CommandOutput::new(Some(0), s.as_bytes().to_vec(), Vec::new())),
            );
            let result = import_at(&mut runner, &root.0);
            assert!(
                runner
                    .calls()
                    .iter()
                    .all(|c| c.program == "ip" && c.args.iter().any(|a| a == "show"))
            );
            result
        };
        let (network, dns) = run(replies).unwrap();
        assert_eq!(network.ipv4_address.as_deref(), Some("192.0.2.9/24"));
        assert_eq!(network.ipv4_gateway.as_deref(), Some("192.0.2.1"));
        assert_eq!(network.mac, "52:54:00:12:34:56");
        assert!(!network.dhcp4 && !network.dhcp6 && !network.accept_ra);
        assert_eq!(dns.mode, DnsMode::Static);
        assert_eq!(dns.servers.len(), 2);
        for (i, bad) in [
            (0, "2: eth0: <UP> link/ether 52:54:00:12:34:56"),
            (1, "2: eth0 inet 192.0.2.9/24 dynamic"),
            (2, "2: eth0 inet6 2001:db8::2/64"),
            (3, "default via 192.0.2.2 dev eth0"),
            (3, "default via 192.0.2.1 dev eth0 proto dhcp"),
            (4, "0: from all lookup local"),
            (5, ""),
        ] {
            let mut invalid = replies;
            invalid[i] = bad;
            assert!(run(invalid).is_err());
        }
        root.write("etc/resolv.conf", "nameserver 127.0.0.53\n");
        assert!(run(replies).is_err());
        root.write("etc/resolv.conf", "nameserver 192.0.2.53\n");
        root.write("run/network/ifstate", "lo=lo\neth0=other\n");
        assert!(run(replies).is_err());
    }
}
