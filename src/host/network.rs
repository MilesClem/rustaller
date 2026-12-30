//! Read-only source network observation. Live and target networking are separate.
use super::handoff::{HandoffError, MAX_TEXT, capture, spec};
use crate::command::{CommandRunner, OutputMode};
use crate::deployment::{NetworkInterface, parse_interface_address, valid_interface_name};
use crate::fsutil::effective_uid;
use crate::worker::initrd_network::{AddressFamily, gateway_from_route_output};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

mod ifupdown;
pub use ifupdown::import_static_ipv4;

#[derive(Debug)]
struct SourcePolicy {
    dhcp4: bool,
    dhcp6: bool,
    accept_ra: bool,
}

impl SourcePolicy {
    fn new([dhcp4, dhcp6, accept_ra]: [bool; 3]) -> Self {
        Self {
            dhcp4,
            dhcp6,
            accept_ra,
        }
    }

    fn check_observations(&self, raw: [&str; 2]) -> Result<(), HandoffError> {
        for (i, automatic) in [self.dhcp4, self.dhcp6 || self.accept_ra]
            .into_iter()
            .enumerate()
        {
            let dynamic = |line: &str| line.split_whitespace().any(|part| part == "dynamic");
            let lines = raw[i]
                .lines()
                .filter(|line| !line.split_whitespace().any(|part| part == "temporary"));
            // Linux DHCPv4 clients can use addresses with infinite kernel
            // lifetimes. Legacy IPv4 ownership comes from applied state or a
            // matching active lease, not from the kernel's dynamic marker.
            if i == 1 && lines.clone().any(|line| automatic != dynamic(line)) {
                return Err(network_error(
                    "observed addresses or gateways disagree with the applied source profile; use explicit networking",
                ));
            }
        }
        Ok(())
    }
}

struct SourceLink<'a> {
    name: &'a str,
    mac: &'a str,
    supported: bool,
}

fn source_links(output: &str) -> impl Iterator<Item = SourceLink<'_>> {
    output.lines().filter_map(|line| {
        let fields: Vec<_> = line.split_whitespace().collect();
        let qualified_name = fields.get(1)?.trim_end_matches(':');
        let name = qualified_name.split('@').next()?;
        let hw = fields.iter().position(|word| *word == "link/ether")?;
        let supported = !qualified_name.contains('@')
            && !fields.iter().any(|word| {
                matches!(
                    *word,
                    "master"
                        | "vrf"
                        | "bridge"
                        | "bond"
                        | "vlan"
                        | "vxlan"
                        | "veth"
                        | "macvlan"
                        | "ipvlan"
                        | "tun"
                        | "wireguard"
                )
            });
        Some(SourceLink {
            name,
            mac: fields.get(hw + 1)?,
            supported,
        })
    })
}

fn network_error(reason: &'static str) -> HandoffError {
    HandoffError::Invalid(reason)
}

pub fn collect_network<R: CommandRunner>(
    runner: &mut R,
) -> Result<Vec<NetworkInterface>, HandoffError> {
    collect_network_at(runner, Path::new("/"))
}

fn collect_network_at<R: CommandRunner>(
    runner: &mut R,
    root: &Path,
) -> Result<Vec<NetworkInterface>, HandoffError> {
    let links = capture(
        runner,
        &spec("ip", ["-o", "-d", "link", "show"], "handoff-network-links"),
    )?;
    let mut result = Vec::new();
    let mut legacy_dhcp4 = BTreeSet::new();
    for link in source_links(&links) {
        let name = link.name;
        if !valid_interface_name(name) {
            return Err(HandoffError::Invalid("unsupported interface name"));
        }
        let mac = link.mac.to_owned();
        let v4 = capture(
            runner,
            &spec(
                "ip",
                ["-o", "-4", "addr", "show", "dev", name, "scope", "global"],
                "handoff-ipv4-address",
            ),
        )?;
        let v6 = capture(
            runner,
            &spec(
                "ip",
                ["-o", "-6", "addr", "show", "dev", name, "scope", "global"],
                "handoff-ipv6-address",
            ),
        )?;
        let ipv4_addresses = parse_addresses(&v4, AddressFamily::Ipv4)?;
        let ipv6_addresses = parse_addresses(&v6, AddressFamily::Ipv6)?;
        if ipv4_addresses.is_empty() && ipv6_addresses.is_empty() {
            continue;
        }
        if !link.supported {
            return Err(HandoffError::Invalid(
                "addressed bridges, bonds, VRFs, VLANs and virtual links cannot be inherited",
            ));
        }
        if wireless_link(root, name) {
            return Err(network_error(
                "wireless interfaces are not supported; use wired Ethernet or explicit wired networking",
            ));
        }
        let policy = applied_policy(runner, root, name, &ipv4_addresses)?;
        let route4 = capture(
            runner,
            &spec(
                "ip",
                ["-4", "route", "show", "default", "dev", name],
                "handoff-ipv4-gateway",
            ),
        )?;
        let route6 = capture(
            runner,
            &spec(
                "ip",
                ["-6", "route", "show", "default", "dev", name],
                "handoff-ipv6-gateway",
            ),
        )?;
        let ipv4_gateway = parse_default_gateway(&route4, AddressFamily::Ipv4)?;
        let ipv6_gateway = parse_default_gateway(&route6, AddressFamily::Ipv6)?;
        policy.check_observations([&v4, &v6])?;
        if policy.dhcp4 {
            legacy_dhcp4.insert(name);
        }
        result.push(NetworkInterface {
            name: name.into(),
            mac,
            ipv4_addresses,
            ipv6_addresses,
            ipv4_gateway,
            ipv6_gateway,
            dhcp4: policy.dhcp4,
            dhcp6: policy.dhcp6,
            accept_ra: policy.accept_ra,
        });
    }
    if result.is_empty() || result.len() > 16 {
        return Err(HandoffError::Invalid(
            "no supported inherited network interface",
        ));
    }
    for family in [AddressFamily::Ipv4, AddressFamily::Ipv6] {
        let version = if family == AddressFamily::Ipv4 {
            "-4"
        } else {
            "-6"
        };
        let rules = if family == AddressFamily::Ipv6
            && !root.join("proc/sys/net/ipv6").exists()
            && result.iter().all(|nic| {
                nic.ipv6_addresses.is_empty()
                    && nic.ipv6_gateway.is_none()
                    && !nic.dhcp6
                    && !nic.accept_ra
            }) {
            let output = runner
                .run(
                    &spec("ip", [version, "rule", "show"], "handoff-routing-rules")
                        .env("LC_ALL", "C")
                        .inspection_limits()
                        .stderr_mode(OutputMode::Capture),
                )
                .map_err(HandoffError::from)?;
            if output.status != Some(0) {
                if output.status == Some(255) && output.stdout.is_empty() {
                    continue;
                }
                return Err(HandoffError::Command(
                    crate::command::CommandError::Failed {
                        program: "ip".into(),
                        status: output.status,
                    },
                ));
            }
            String::from_utf8(output.stdout)
                .map_err(|_| network_error("non-UTF-8 ip rule output"))?
        } else {
            capture(
                runner,
                &spec("ip", [version, "rule", "show"], "handoff-routing-rules"),
            )?
        };
        let routes = capture(
            runner,
            &spec(
                "ip",
                [version, "route", "show", "table", "all"],
                "handoff-routing-tables",
            ),
        )?;
        validate_inherited_routes(&rules, &routes, family, &result, &legacy_dhcp4)?;
    }
    Ok(result)
}

/// Select a real, currently visible interface. The explicit policy owns
/// addresses/routes and therefore does not import the host's route tables.
pub fn collect_explicit_network<R: CommandRunner>(
    runner: &mut R,
    explicit: &crate::config::ExplicitNetwork,
) -> Result<Vec<NetworkInterface>, HandoffError> {
    collect_explicit_network_at(runner, Path::new("/"), explicit)
}

fn collect_explicit_network_at<R: CommandRunner>(
    runner: &mut R,
    root: &Path,
    explicit: &crate::config::ExplicitNetwork,
) -> Result<Vec<NetworkInterface>, HandoffError> {
    explicit.validate().map_err(network_error)?;
    let links = capture(
        runner,
        &spec("ip", ["-o", "-d", "link", "show"], "handoff-network-links"),
    )?;
    let mut selected =
        source_links(&links).filter(|link| link.mac.eq_ignore_ascii_case(&explicit.mac));
    let link = selected
        .next()
        .ok_or_else(|| network_error("explicit network MAC is not present"))?;
    if selected.next().is_some() || !link.supported || !valid_interface_name(link.name) {
        return Err(network_error(
            "explicit network MAC is ambiguous or belongs to an unsupported link",
        ));
    }
    if wireless_link(root, link.name) {
        return Err(network_error(
            "wireless interfaces are not supported; use wired Ethernet",
        ));
    }
    Ok(vec![NetworkInterface::from_explicit(link.name, explicit)])
}

fn local_output<R: CommandRunner, const N: usize>(
    runner: &mut R,
    program: &str,
    args: [&str; N],
) -> Result<Option<crate::command::CommandOutput>, HandoffError> {
    let command = spec(program, args, "handoff-network-owner")
        .env("LC_ALL", "C")
        .stdout_mode(OutputMode::Capture)
        .stderr_mode(OutputMode::Capture)
        .inspection_limits();
    match runner.run(&command) {
        Ok(output) if output.stdout.len() <= MAX_TEXT => Ok(Some(output)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
        Ok(_) => Err(network_error("oversized network manager response")),
    }
}

fn applied_policy<R: CommandRunner>(
    runner: &mut R,
    root: &Path,
    name: &str,
    ipv4: &[String],
) -> Result<SourcePolicy, HandoffError> {
    active_dhcpcd(root, name)?
        .map(|owner| dhcpcd_policy(runner, root, name, ipv4, owner))
        .unwrap_or_else(|| {
            Err(network_error(
                "no verified dhcpcd lease owns this Ethernet interface; use explicit networking",
            ))
        })
}

#[derive(Clone, Copy)]
struct DhcpcdOwner {
    ipv4_only: bool,
}

fn active_dhcpcd(root: &Path, name: &str) -> Result<Option<DhcpcdOwner>, HandoffError> {
    let invalid =
        || network_error("unsupported or competing dhcpcd runtime state; use explicit networking");
    let mut owner = None;
    for dir in ["run", "run/dhcpcd"] {
        let mut files = vec![
            ("dhcpcd.pid".to_owned(), false),
            (format!("dhcpcd.{name}.pid"), false),
            (format!("dhcpcd.{name}-4.pid"), true),
            (format!("dhcpcd.{name}-6.pid"), false),
        ];
        if dir == "run/dhcpcd" {
            files.extend([
                ("pid".to_owned(), false),
                (format!("{name}.pid"), false),
                (format!("{name}-4.pid"), true),
                (format!("{name}-6.pid"), false),
            ]);
        }
        for (file, mut ipv4_only) in files {
            let Some(raw_pid) = optional_network_file(&root.join(dir).join(&file))? else {
                continue;
            };
            let pid = raw_pid
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|pid| *pid > 1)
                .ok_or_else(invalid)?;
            let proc = root.join("proc").join(pid.to_string());
            let exe = match fs::read_link(proc.join("exe")) {
                Ok(exe) => exe,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    return Err(invalid());
                }
                Err(error) => return Err(error.into()),
            };
            if exe.file_name() != Some(OsStr::new("dhcpcd")) {
                continue;
            }
            if file.ends_with("-6.pid") {
                return Err(invalid());
            }
            if !ipv4_only
                && let Ok(cmdline) = fs::read(proc.join("cmdline"))
                && let Ok(text) = std::str::from_utf8(&cmdline)
                && text.contains("[ip4]")
                && !text.contains("[ip6]")
            {
                ipv4_only = true;
            }
            if owner.replace(DhcpcdOwner { ipv4_only }).is_some() {
                return Err(invalid());
            }
        }
    }
    Ok(owner)
}

fn dhcpcd_policy<R: CommandRunner>(
    runner: &mut R,
    root: &Path,
    name: &str,
    addresses: &[String],
    owner: DhcpcdOwner,
) -> Result<SourcePolicy, HandoffError> {
    let invalid = || {
        network_error("dhcpcd policy or active lease cannot be verified; use explicit networking")
    };
    let config = optional_network_file(&root.join("etc/dhcpcd.conf"))?.unwrap_or_default();
    let mut noipv6 = owner.ipv4_only;
    let mut nora = false;
    let mut nodhcp6 = false;
    let mut applicable = true;
    for line in config.lines() {
        let words: Vec<_> = line
            .split_whitespace()
            .take_while(|word| !word.starts_with('#'))
            .collect();
        match words.as_slice() {
            [] => {}
            ["interface", interface] => applicable = *interface == name,
            [
                "include" | "profile" | "ssid" | "allowinterfaces" | "denyinterfaces",
                ..,
            ] => return Err(invalid()),
            _ if !applicable => {}
            ["noipv6" | "ipv4only"] => noipv6 = true,
            ["noipv6rs"] => nora = true,
            ["nodhcp6"] => nodhcp6 = true,
            ["duid"] | ["vendorclassid"] => {}
            [
                "hostname" | "persistent" | "rapid_commit" | "require" | "option" | "slaac"
                | "nohook" | "timeout" | "waitip",
                ..,
            ] => {}
            _ => return Err(invalid()),
        }
    }
    let lease = local_output(runner, "dhcpcd", ["-4", "--dumplease", name])?
        .filter(|output| output.status == Some(0))
        .ok_or_else(invalid)?;
    let text = std::str::from_utf8(&lease.stdout).map_err(|_| invalid())?;
    if !lease_matches_ipv4(text, addresses) {
        return Err(invalid());
    }
    // Automatic IPv6 without RA cannot be recovered unambiguously from a
    // legacy daemon's lease view. Accept the normal RA-driven policy.
    if !noipv6 && nora && !nodhcp6 {
        return Err(invalid());
    }
    Ok(SourcePolicy::new([
        true,
        !noipv6 && !nodhcp6,
        !noipv6 && !nora,
    ]))
}

fn lease_matches_ipv4(text: &str, addresses: &[String]) -> bool {
    let mut ips = text.lines().filter_map(|line| {
        let (key, value) = line.split_once('=')?;
        matches!(key, "ip_address" | "new_ip_address").then_some(value.trim_matches(['\'', '"']))
    });
    let Some(lease) = ips.next().and_then(|value| value.parse::<Ipv4Addr>().ok()) else {
        return false;
    };
    ips.next().is_none()
        && addresses.len() == 1
        && parse_interface_address(&addresses[0], false)
            .is_ok_and(|(ip, _)| ip == IpAddr::V4(lease))
}

fn wireless_link(root: &Path, name: &str) -> bool {
    let sys = root.join("sys/class/net").join(name);
    sys.join("wireless").is_dir() || sys.join("phy80211").exists()
}

fn optional_network_file(path: &Path) -> Result<Option<String>, HandoffError> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
        Ok(_) => {
            crate::shared::configure::validate_planned_parent(path)
                .map_err(|_| network_error("unsafe source network policy directory"))?;
            read_network_file(path, effective_uid()).map(Some)
        }
    }
}

fn read_network_file(path: &Path, owner: u32) -> Result<String, HandoffError> {
    // Linux O_NOFOLLOW | O_NONBLOCK: never block on a substituted FIFO.
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(0x20000 | 0x800)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.len() > MAX_TEXT as u64
        || ![0, owner].contains(&metadata.uid())
        || metadata.mode() & 0o022 != 0
    {
        return Err(HandoffError::Invalid("unsafe network policy file"));
    }
    let mut text = String::new();
    (&mut file)
        .take((MAX_TEXT + 1) as u64)
        .read_to_string(&mut text)?;
    if text.len() > MAX_TEXT || text.contains('\0') {
        return Err(HandoffError::Invalid("invalid network policy text"));
    }
    Ok(text)
}

fn validate_inherited_routes(
    rules: &str,
    routes: &str,
    family: AddressFamily,
    network: &[NetworkInterface],
    legacy_dhcp4: &BTreeSet<&str>,
) -> Result<(), HandoffError> {
    let invalid = || {
        HandoffError::Invalid(
            "unsupported inherited routing: require only local/main/default rules, one gateway default per family and connected routes; policy tables, VRFs and extra routes cannot be preserved",
        )
    };
    if rules.trim().is_empty()
        && routes.trim().is_empty()
        && family == AddressFamily::Ipv6
        && network.iter().all(|nic| {
            nic.ipv6_addresses.is_empty()
                && nic.ipv6_gateway.is_none()
                && !nic.dhcp6
                && !nic.accept_ra
        })
    {
        return Ok(());
    }
    let mut seen = BTreeSet::new();
    for line in rules.lines().filter(|line| !line.trim().is_empty()) {
        let words: Vec<_> = line.split_whitespace().collect();
        if words.len() != 5 || words[1..4] != ["from", "all", "lookup"] {
            return Err(invalid());
        }
        let expected = match words[0] {
            "0:" => ["local", "255"],
            "32766:" => ["main", "254"],
            "32767:" => ["default", "253"],
            _ => return Err(invalid()),
        };
        if !expected.contains(&words[4]) || !seen.insert(words[0]) {
            return Err(invalid());
        }
    }
    if !seen.contains("0:") || !seen.contains("32766:") {
        return Err(invalid());
    }
    let v6 = family == AddressFamily::Ipv6;
    let mut defaults = 0;
    for line in routes.lines().filter(|line| !line.trim().is_empty()) {
        let words: Vec<_> = line.split_whitespace().collect();
        let field = |key| words.windows(2).find(|p| p[0] == key).map(|p| p[1]);
        if words
            .iter()
            .any(|w| matches!(*w, "nexthop" | "nhid" | "encap" | "vrf"))
        {
            return Err(invalid());
        }
        if let Some(table) = field("table") {
            if matches!(table, "local" | "255") {
                if matches!(words[0], "local" | "broadcast" | "multicast")
                    && field("proto") == Some("kernel")
                    && field("via").is_none()
                {
                    continue;
                }
                return Err(invalid());
            }
            if !matches!(table, "main" | "254") {
                return Err(invalid());
            }
        }
        let nic = network
            .iter()
            .find(|nic| Some(nic.name.as_str()) == field("dev"))
            .ok_or_else(invalid)?;
        let gateway = if v6 {
            &nic.ipv6_gateway
        } else {
            &nic.ipv4_gateway
        };
        if words[0] == "default" {
            defaults += 1;
            if defaults > 1 || parse_default_gateway(line, family)?.as_ref() != gateway.as_ref() {
                return Err(invalid());
            }
            if (!v6
                && nic.dhcp4
                && field("proto") != Some("dhcp")
                && !(legacy_dhcp4.contains(nic.name.as_str())
                    && matches!(field("proto"), None | Some("boot"))))
                || (v6 && nic.accept_ra && field("proto") != Some("ra"))
                || (v6 && nic.dhcp6 && !nic.accept_ra)
            {
                return Err(HandoffError::Invalid(
                    "automatic address policy has a static or unsupported default gateway that cannot be preserved",
                ));
            }
            let addresses = if v6 {
                &nic.ipv6_addresses
            } else {
                &nic.ipv4_addresses
            };
            if field("src").is_some_and(|src| {
                addresses
                    .first()
                    .and_then(|value| value.split_once('/'))
                    .map(|(ip, _)| ip)
                    != Some(src)
            }) {
                return Err(HandoffError::Invalid(
                    "default route selects a non-primary source address that cannot be preserved",
                ));
            }
            continue;
        }
        if field("via").is_some() {
            return Err(invalid());
        }
        let destination = words[0];
        // Kernel connected routes, link-local IPv6, or an on-link provider
        // gateway host route are recreated by addresses/GatewayOnLink.
        let addresses = if v6 {
            &nic.ipv6_addresses
        } else {
            &nic.ipv4_addresses
        };
        if destination == "fe80::/64" && v6 && field("proto") == Some("kernel") {
            continue;
        }
        if gateway
            .as_deref()
            .is_some_and(|g| destination.trim_end_matches(if v6 { "/128" } else { "/32" }) == g)
        {
            continue;
        }
        if !v6
            && nic.dhcp4
            && field("proto") == Some("dhcp")
            && field("scope") == Some("link")
            && destination
                .strip_suffix("/32")
                .unwrap_or(destination)
                .parse::<Ipv4Addr>()
                .is_ok()
        {
            continue;
        }
        if !addresses
            .iter()
            .any(|cidr| same_network_prefix(destination, cidr, v6))
        {
            return Err(invalid());
        }
    }
    if defaults
        != network
            .iter()
            .filter(|nic| {
                if v6 {
                    nic.ipv6_gateway.is_some()
                } else {
                    nic.ipv4_gateway.is_some()
                }
            })
            .count()
    {
        return Err(invalid());
    }
    Ok(())
}

fn same_network_prefix(route: &str, address: &str, v6: bool) -> bool {
    let parse = |value: &str| -> Option<(u128, u32)> {
        let (ip, prefix) = value
            .split_once('/')
            .unwrap_or((value, if v6 { "128" } else { "32" }));
        let prefix: u32 = prefix.parse().ok()?;
        let (number, bits) = match ip.parse::<std::net::IpAddr>().ok()? {
            std::net::IpAddr::V4(ip) if !v6 => (u32::from(ip) as u128, 32),
            std::net::IpAddr::V6(ip) if v6 => (u128::from(ip), 128),
            _ => return None,
        };
        if prefix > bits {
            return None;
        }
        let mask = if prefix == 0 {
            0
        } else {
            u128::MAX << (bits - prefix)
        };
        Some((number & mask, prefix))
    };
    parse(route)
        .zip(parse(address))
        .is_some_and(|(route, address)| route == address)
}

/// The manifest represents one simple default gateway per family and link.
/// Refuse multipath/ambiguous routes rather than silently selecting one.
pub fn parse_default_gateway(
    output: &str,
    family: AddressFamily,
) -> Result<Option<String>, HandoffError> {
    let lines: Vec<_> = output
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if lines.is_empty() {
        return Ok(None);
    }
    if lines.len() != 1
        || lines[0].split_whitespace().next() != Some("default")
        || lines[0]
            .split_whitespace()
            .any(|word| matches!(word, "nexthop" | "nhid" | "encap"))
    {
        return Err(HandoffError::Invalid(
            "unsupported multipath/ambiguous default route",
        ));
    }
    let gateway = gateway_from_route_output(output).ok_or(HandoffError::Invalid(
        "default route requires a simple gateway",
    ))?;
    let ip = gateway
        .parse::<std::net::IpAddr>()
        .map_err(|_| HandoffError::Invalid("invalid default gateway"))?;
    if ip.is_ipv6() != (family == AddressFamily::Ipv6)
        || ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
    {
        return Err(HandoffError::Invalid(
            "invalid default gateway family/address",
        ));
    }
    Ok(Some(ip.to_string()))
}

pub fn parse_addresses(output: &str, family: AddressFamily) -> Result<Vec<String>, HandoffError> {
    let token = if family == AddressFamily::Ipv4 {
        "inet"
    } else {
        "inet6"
    };
    let mut result = Vec::new();
    for line in output.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let index = fields
            .iter()
            .position(|value| *value == token)
            .ok_or(HandoffError::Invalid("malformed address inventory"))?;
        let value = fields
            .get(index + 1)
            .ok_or(HandoffError::Invalid("missing CIDR"))?
            .to_string();
        if fields
            .iter()
            .any(|field| matches!(*field, "tentative" | "dadfailed"))
        {
            return Err(HandoffError::Invalid(
                "inherited address has not passed duplicate address detection",
            ));
        }
        if fields.contains(&"temporary") {
            continue;
        }
        crate::deployment::parse_interface_address(&value, family == AddressFamily::Ipv6)
            .map_err(|_| HandoffError::Invalid("invalid inherited CIDR address"))?;
        if !result.contains(&value) {
            result.push(value);
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{CommandOutput, MockRunner};
    use crate::test_support::Scratch;
    use std::os::unix::fs::symlink;
    fn out(status: i32, text: &str) -> CommandOutput {
        CommandOutput::new(Some(status), text.as_bytes().to_vec(), vec![])
    }
    const RULES: &str =
        "0: from all lookup local\n32766: from all lookup main\n32767: from all lookup default\n";

    #[test]
    fn inherited_routing_rejects_nonrepresentable_tables_rules_defaults_and_routes() {
        let nic = NetworkInterface {
            name: "eth0".into(),
            mac: "52:54:00:12:34:56".into(),
            ipv4_addresses: vec!["192.0.2.2/24".into()],
            ipv4_gateway: Some("192.0.2.1".into()),
            ipv6_addresses: vec![],
            ipv6_gateway: None,
            dhcp4: false,
            dhcp6: false,
            accept_ra: false,
        };
        let network = [nic];
        let routes = "default via 192.0.2.1 dev eth0 proto static\n192.0.2.0/24 dev eth0 proto kernel\nlocal 192.0.2.2 dev eth0 table local proto kernel\n";
        let no_legacy = BTreeSet::new();
        assert!(
            validate_inherited_routes(RULES, routes, AddressFamily::Ipv4, &network, &no_legacy)
                .is_ok()
        );
        for extra in [
            "100: from 192.0.2.2 lookup 100\n",
            "100: from all fwmark 1 lookup main\n",
            "1000: from all lookup [l3mdev-table]\n",
            "32766: from all lookup main\n",
        ] {
            assert!(
                validate_inherited_routes(
                    &format!("{RULES}{extra}"),
                    routes,
                    AddressFamily::Ipv4,
                    &network,
                    &no_legacy,
                )
                .is_err()
            );
        }
        for bad in [
            "default dev eth0\n",
            "default via 192.0.2.1 dev eth0\ndefault via 192.0.2.3 dev eth0\n",
            "default via 192.0.2.1 dev eth0 table 100\n",
            "default nexthop via 192.0.2.1 dev eth0 weight 1\n",
            "default nhid 3\n",
            "default via 192.0.2.1 dev eth0\n198.51.100.0/24 via 192.0.2.9 dev eth0\n",
            "default via 192.0.2.1 dev eth0\nblackhole 198.51.100.0/24\n",
            "default via 192.0.2.1 dev eth0\n192.0.2.0/24 dev eth0 table 100\n",
            "default via 192.0.2.1 dev eth0 table local proto static\n",
            "default via 192.0.2.1 dev eth0 src 192.0.2.99\n",
        ] {
            assert!(
                validate_inherited_routes(RULES, bad, AddressFamily::Ipv4, &network, &no_legacy)
                    .is_err(),
                "{bad}"
            );
        }
        let mut dynamic = network.clone();
        dynamic[0].dhcp4 = true;
        assert!(
            validate_inherited_routes(RULES, routes, AddressFamily::Ipv4, &dynamic, &no_legacy)
                .is_err()
        );
        assert!(
            validate_inherited_routes(
                RULES,
                &routes.replace("proto static", "proto dhcp"),
                AddressFamily::Ipv4,
                &dynamic,
                &no_legacy,
            )
            .is_ok()
        );
    }

    #[test]
    fn dhcpcd_requires_an_active_matching_ipv4_lease() {
        let root = Scratch::new("source-dhcpcd");
        let proc = root.0.join("proc/25");
        fs::create_dir_all(&proc).unwrap();
        symlink("/usr/sbin/dhcpcd", proc.join("exe")).unwrap();
        let pid = root.0.join("run/dhcpcd.eth0-4.pid");
        fs::create_dir_all(pid.parent().unwrap()).unwrap();
        fs::write(&pid, "25\n").unwrap();
        let addresses = vec!["192.0.2.2/24".to_owned()];
        let mut runner = MockRunner::new([out(0, "new_ip_address='192.0.2.2'\n")]);
        let lease = active_dhcpcd(&root.0, "eth0").unwrap().unwrap();
        let policy = dhcpcd_policy(&mut runner, &root.0, "eth0", &addresses, lease).unwrap();
        assert!(policy.dhcp4 && !policy.dhcp6 && !policy.accept_ra);
        assert!(!lease_matches_ipv4(
            "new_ip_address=192.0.2.3\n",
            &addresses
        ));
        assert_eq!(runner.calls()[0].args, ["-4", "--dumplease", "eth0"]);
        assert!(runner.calls().iter().all(|call| call.program == "dhcpcd"));
    }

    #[test]
    fn automatic_capture_uses_only_the_verified_dhcpcd_lease() {
        let root = Scratch::new("source-dhcpcd-capture");
        let proc = root.0.join("proc/25");
        fs::create_dir_all(&proc).unwrap();
        symlink("/usr/sbin/dhcpcd", proc.join("exe")).unwrap();
        let pid = root.0.join("run/dhcpcd.eth0-4.pid");
        fs::create_dir_all(pid.parent().unwrap()).unwrap();
        fs::write(&pid, "25\n").unwrap();
        let route = "default via 192.0.2.1 dev eth0 proto dhcp\n";
        let routes =
            format!("{route}192.0.2.0/24 dev eth0 proto kernel scope link src 192.0.2.2\n");
        let mut runner = MockRunner::new([
            out(0, "2: eth0: <UP> mtu 1500 link/ether 52:54:00:12:34:56\n"),
            out(0, "2: eth0 inet 192.0.2.2/24 scope global dynamic eth0\n"),
            out(0, ""),
            out(0, "new_ip_address='192.0.2.2'\n"),
            out(0, route),
            out(0, ""),
            out(0, RULES),
            out(0, &routes),
            out(0, RULES),
            out(0, ""),
        ]);
        let network = collect_network_at(&mut runner, &root.0).unwrap();
        assert!(network[0].dhcp4);
        assert!(!network[0].dhcp6);
        assert!(!network[0].accept_ra);
        assert_eq!(network[0].ipv4_addresses, ["192.0.2.2/24"]);
        assert!(
            runner
                .calls()
                .iter()
                .all(|call| matches!(call.program.to_str(), Some("ip" | "dhcpcd")))
        );
    }

    #[test]
    fn dhcpcd_per_interface_pidfile_slash32_routes_and_disabled_ipv6_are_accepted() {
        let root = Scratch::new("source-dhcpcd-debian13");
        let proc = root.0.join("proc/805");
        fs::create_dir_all(&proc).unwrap();
        symlink("/usr/sbin/dhcpcd", proc.join("exe")).unwrap();
        fs::write(proc.join("cmdline"), b"dhcpcd: eth0 [ip4]\0").unwrap();
        let pid = root.0.join("run/dhcpcd/eth0.pid");
        fs::create_dir_all(pid.parent().unwrap()).unwrap();
        fs::write(&pid, "805\n").unwrap();
        let conf = root.0.join("etc/dhcpcd.conf");
        fs::create_dir_all(conf.parent().unwrap()).unwrap();
        fs::write(
            &conf,
            "hostname\nduid\npersistent\nvendorclassid\noption classless_static_routes\nrequire dhcp_server_identifier\nslaac private\n",
        )
        .unwrap();
        let route = "default via 10.255.100.1 dev eth0 proto dhcp src 198.51.100.10 metric 1002\n";
        let routes = format!(
            "{route}10.255.100.1 dev eth0 proto dhcp scope link src 198.51.100.10 metric 1002\n10.255.100.6 dev eth0 proto dhcp scope link src 198.51.100.10 metric 1002\n"
        );
        let mut runner = MockRunner::new([
            out(0, "2: eth0: <UP> mtu 1500 link/ether 52:54:00:12:34:56\n"),
            out(
                0,
                "2: eth0 inet 198.51.100.10/32 scope global dynamic eth0\n",
            ),
            out(0, ""),
            out(0, "ip_address=198.51.100.10\n"),
            out(0, route),
            out(0, ""),
            out(0, RULES),
            out(0, &routes),
            CommandOutput::new(
                Some(255),
                vec![],
                b"RTNETLINK answers: Address family not supported by protocol\n".to_vec(),
            ),
        ]);
        let network = collect_network_at(&mut runner, &root.0).unwrap();
        assert!(network[0].dhcp4);
        assert!(!network[0].dhcp6);
        assert!(!network[0].accept_ra);
        assert_eq!(network[0].ipv4_addresses, ["198.51.100.10/32"]);
        assert_eq!(network[0].ipv4_gateway.as_deref(), Some("10.255.100.1"));

        // Manager PID file layout (/run/dhcpcd/pid) used by Gentoo and Alpine.
        fs::remove_file(&pid).unwrap();
        fs::write(root.0.join("run/dhcpcd/pid"), "805\n").unwrap();
        let manager = active_dhcpcd(&root.0, "eth0").unwrap().unwrap();
        assert!(manager.ipv4_only);
    }

    #[test]
    fn wireless_links_are_rejected_without_probing_association_or_credentials() {
        let root = Scratch::new("source-wireless");
        let device = root.0.join("sys/class/net/wlan0");
        fs::create_dir_all(device.join("wireless")).unwrap();
        let mut runner = MockRunner::new([out(
            0,
            "2: wlan0: <UP> mtu 1500 link/ether 52:54:00:11:22:33\n",
        )]);
        let error = collect_explicit_network_at(
            &mut runner,
            &root.0,
            &crate::config::ExplicitNetwork {
                mac: "52:54:00:11:22:33".into(),
                ipv4_address: None,
                ipv4_gateway: None,
                ipv6_address: None,
                ipv6_gateway: None,
                dhcp4: true,
                dhcp6: false,
                accept_ra: false,
            },
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("wireless interfaces are not supported")
        );
        assert_eq!(runner.calls().len(), 1);
        assert_eq!(runner.calls()[0].program, "ip");
        assert!(wireless_link(&root.0, "wlan0"));
        assert!(!wireless_link(&root.0, "eth0"));
    }
}
