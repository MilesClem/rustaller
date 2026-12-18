//! Complete target output tests. Every target uses dhcpcd as its sole IP owner.
mod support;
use crate::support::Scratch;
use rustaller::config::{
    AddressPreference, CongestionControl, DnsMode, Ipv6Policy, QueueDiscipline,
};
use rustaller::deployment::{DeploymentManifest, DiskIdentity, NetworkInterface};
use rustaller::model::{BootMode, InstallPlan, Target};
use rustaller::shared::network::{
    apply_network_configuration, render_network_configuration, required_modules,
};
use rustaller::worker::live::validate_live_plan_with_uid;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

const KERNEL: &str =
    "CONFIG_TCP_CONG_BBR=m\nCONFIG_NET_SCH_FQ=y\nCONFIG_IPV6=y\nCONFIG_SYN_COOKIES=y\n";

impl Scratch {
    fn apply(&self, plan: InstallPlan, manifest: &DeploymentManifest) -> Result<(), String> {
        let plan = validate_live_plan_with_uid(plan, "x86_64", 4096, rustaller::RUNTIME_VERSION, 0)
            .map_err(|e| e.to_string())?;
        apply_network_configuration(&self.0, &plan, manifest, KERNEL)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

fn manifest() -> DeploymentManifest {
    DeploymentManifest {
        disk: DiskIdentity {
            device: "/dev/vda".into(),
            size_bytes: 8 * 1024_u64.pow(3),
            serial: "fixture".into(),
            wwn: String::new(),
            partition_table_id: String::new(),
            namespace_id: String::new(),
            topology: String::new(),
            logical_sector_size: 512,
            kernel_stamp: (0, 0),
            partitions: vec![],
        },
        boot_mode: BootMode::Bios,
        authorization: String::new(),
        alpine_branch: "v3.24".into(),
        debian_codename: "trixie".into(),
        gentoo_stage3: None,
        network: vec![NetworkInterface {
            name: "ens3".into(),
            mac: "52:54:00:11:22:33".into(),
            ipv4_addresses: vec!["192.0.2.2/32".into()],
            ipv4_gateway: Some("192.0.2.1".into()),
            ipv6_addresses: vec!["2001:db8::2/128".into()],
            ipv6_gateway: Some("fe80::1".into()),
            dhcp4: false,
            dhcp6: false,
            accept_ra: false,
        }],
    }
}

fn static_dns(target: Target) -> InstallPlan {
    let mut plan = InstallPlan::new(target);
    plan.system.dns.mode = DnsMode::Static;
    plan.system.dns.servers = vec![
        "1.1.1.1".parse().unwrap(),
        "2606:4700:4700::1111".parse().unwrap(),
    ];
    plan.system.dns.search_domains = vec!["example.test".into()];
    plan
}

fn text(plan: &InstallPlan, manifest: &DeploymentManifest, name: &str) -> String {
    String::from_utf8(
        render_network_configuration(plan, manifest)
            .unwrap()
            .into_iter()
            .find(|file| file.path == Path::new(name))
            .unwrap()
            .contents,
    )
    .unwrap()
}

#[test]
fn every_target_uses_only_dhcpcd_for_addresses() {
    for target in [Target::Alpine, Target::Debian, Target::Arch, Target::Gentoo] {
        let mut plan = static_dns(target);
        plan.system.network.mtu = Some(1450);
        let mut m = manifest();
        let scratch = Scratch::new("network-mtu");
        if plan.target.uses_openrc() {
            scratch.service("sysctl");
            scratch.service("modules");
        }
        scratch.apply(plan.clone(), &m).unwrap();
        assert_eq!(
            fs::metadata(scratch.0.join("etc/dhcpcd.exit-hook"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o755
        );
        let files = render_network_configuration(&plan, &m).unwrap();
        assert!(files.iter().all(|file| {
            !file.path.to_string_lossy().contains("systemd/network")
                && !file.path.to_string_lossy().contains("network/interfaces")
                && !file.path.to_string_lossy().contains("conf.d/net")
        }));
        let config = text(&plan, &m, "etc/dhcpcd.conf");
        assert!(config.contains("nohook resolv.conf"));
        assert!(config.contains("static ip_address=192.0.2.2/32"));
        assert!(config.contains("static ip6_address=2001:db8::2/128"));
        assert!(config.contains("static routers=192.0.2.1 fe80::1"));
        assert!(text(&plan, &m, "etc/dhcpcd.exit-hook").contains("mtu 1450"));
        if target == Target::Alpine {
            assert!(
                !files
                    .iter()
                    .any(|f| f.path == Path::new("etc/udev/rules.d/70-rustaller-network.rules"))
            );
        } else {
            let rules = text(&plan, &m, "etc/udev/rules.d/70-rustaller-network.rules");
            assert!(rules.contains("52:54:00:11:22:33"));
            let assignment = if target == Target::Gentoo { "=" } else { ":=" };
            assert!(rules.contains(&format!("NAME{assignment}\"ens3\"")));
        }

        m.network[0].dhcp4 = true;
        m.network[0].dhcp6 = true;
        m.network[0].accept_ra = true;
        let config = text(&InstallPlan::new(target), &m, "etc/dhcpcd.conf");
        assert!(!config.contains("nohook resolv.conf"));
        assert!(!config.contains("static ip_address"));
        assert!(!config.contains("static ip6_address"));
        assert!(!config.contains("noipv4"));
        assert!(!config.contains("noipv6"));
        assert!(!config.contains("noipv6rs"));
        assert!(!config.contains("nodhcp6"));
    }
}

#[test]
fn dhcpcd_flags_preserve_independent_ipv4_ipv6_and_ra_policy() {
    for (dhcp4, dhcp6, ra) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
        (true, false, true),
        (false, true, true),
        (true, true, true),
    ] {
        let mut m = manifest();
        m.network[0].dhcp4 = dhcp4;
        m.network[0].dhcp6 = dhcp6;
        m.network[0].accept_ra = ra;
        let config = text(&InstallPlan::new(Target::Debian), &m, "etc/dhcpcd.conf");
        assert_eq!(
            config.contains("noipv4\n"),
            !dhcp4 && m.network[0].ipv4_addresses.is_empty()
        );
        assert_eq!(config.contains("noipv6rs\n"), !ra);
        assert_eq!(config.contains("nodhcp6\n"), !dhcp6);
        assert_eq!(config.contains("static ip_address="), !dhcp4);
        assert_eq!(config.contains("static ip6_address="), !dhcp6 && !ra);
    }
    let mut m = manifest();
    m.network[0].dhcp4 = true;
    m.network[0].dhcp6 = true;
    let mut plan = InstallPlan::new(Target::Debian);
    plan.system.network.ipv6 = Ipv6Policy::Disable;
    let config = text(&plan, &m, "etc/dhcpcd.conf");
    assert!(config.contains("noipv6\n"));
    assert!(!config.contains("2001:db8::2"));
    m.network[0].dhcp4 = false;
    m.network[0].ipv4_addresses.clear();
    m.network[0].ipv4_gateway = None;
    assert!(render_network_configuration(&plan, &m).is_err());
    m.network[0].dhcp4 = true;
    assert!(render_network_configuration(&plan, &m).is_ok());
}

#[test]
fn resolver_is_owned_by_dhcpcd_or_published_statically_never_resolved() {
    let scratch = Scratch::new("network_config");
    let m = manifest();
    scratch.write("etc/resolv.conf", "nameserver 192.0.2.53\n");
    for _ in 0..2 {
        scratch.apply(InstallPlan::new(Target::Debian), &m).unwrap();
    }
    assert_eq!(scratch.read("etc/resolv.conf"), "nameserver 192.0.2.53\n");
    assert!(
        !fs::symlink_metadata(scratch.0.join("etc/resolv.conf"))
            .unwrap()
            .is_symlink()
    );
    for _ in 0..2 {
        scratch.apply(static_dns(Target::Debian), &m).unwrap();
    }
    let resolver = scratch.read("etc/resolv.conf");
    assert!(resolver.contains("nameserver 1.1.1.1"));
    assert!(resolver.contains("search example.test"));
    assert!(!scratch.0.join("run/systemd/resolve").exists());
}

#[test]
fn static_plan_cannot_silently_become_dhcp_after_a_kernel_rename() {
    let mut plan = static_dns(Target::Debian);
    let mut m = manifest();
    let nic = &m.network[0];
    plan.system.explicit_network = Some(rustaller::config::ExplicitNetwork {
        mac: nic.mac.clone(),
        ipv4_address: Some(nic.ipv4_addresses[0].clone()),
        ipv4_gateway: nic.ipv4_gateway.clone(),
        ipv6_address: Some(nic.ipv6_addresses[0].clone()),
        ipv6_gateway: nic.ipv6_gateway.clone(),
        ..Default::default()
    });
    plan.system.network.mtu = Some(1440);
    m.network[0].name = "eth0".into();
    let hook = text(&plan, &m, "etc/dhcpcd.exit-hook");
    assert!(hook.contains("/sys/class/net/$interface/address"));
    assert!(hook.contains(&m.network[0].mac) && !hook.contains("eth0"));
    assert!(text(&plan, &m, "etc/dhcpcd.conf").contains("static ip_address=192.0.2.2/32"));
    let mut wrong = m.clone();
    wrong.network[0].dhcp4 = true;
    assert!(render_network_configuration(&plan, &wrong).is_err());
    wrong = m.clone();
    wrong.network[0].ipv4_gateway = Some("192.0.2.254".into());
    assert!(render_network_configuration(&plan, &wrong).is_err());
    m.network[0].mac = "52:54:00:11:22:55".into();
    assert!(render_network_configuration(&plan, &m).is_err());
}

#[test]
fn invalid_manifest_values_fail_before_rendering() {
    let plan = InstallPlan::new(Target::Debian);
    for bad in [
        "-option",
        ".",
        "..",
        "lo",
        "bad/name",
        "x\n[Network]",
        "bad;id",
    ] {
        let mut m = manifest();
        m.network[0].name = bad.into();
        assert!(render_network_configuration(&plan, &m).is_err(), "{bad}");
    }
    for bad in [
        "127.1/8",
        "255.255.255.255/32",
        "224.0.1.1/24",
        "192.0.2.1/33",
    ] {
        let mut m = manifest();
        m.network[0].ipv4_addresses = vec![bad.into()];
        assert!(render_network_configuration(&plan, &m).is_err(), "{bad}");
    }
    for bad in ["::/64", "::1/128", "ff02::1/64", "2001:db8::1/129"] {
        let mut m = manifest();
        m.network[0].ipv6_addresses = vec![bad.into()];
        assert!(render_network_configuration(&plan, &m).is_err(), "{bad}");
    }
    let mut m = manifest();
    m.network.push(m.network[0].clone());
    assert!(render_network_configuration(&plan, &m).is_err());
}

#[test]
fn complete_output_validation_rejects_unsafe_files_and_resolver_symlinks() {
    for bad in [
        "etc/dhcpcd.conf",
        "etc/resolv.conf",
        "etc/udev/rules.d/70-rustaller-network.rules",
    ] {
        let scratch = Scratch::new("network_config");
        scratch.write("outside", "unchanged\n");
        let path = scratch.0.join(bad);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        symlink(scratch.0.join("outside"), &path).unwrap();
        assert!(
            scratch
                .apply(static_dns(Target::Debian), &manifest())
                .is_err(),
            "{bad}"
        );
        assert_eq!(scratch.read("outside"), "unchanged\n");
    }
    for kind in ["hardlink", "directory", "writable"] {
        let scratch = Scratch::new("network_config");
        let path = scratch.0.join("etc/dhcpcd.conf");
        scratch.write("outside", "unchanged\n");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        match kind {
            "hardlink" => fs::hard_link(scratch.0.join("outside"), &path).unwrap(),
            "directory" => fs::create_dir(&path).unwrap(),
            _ => {
                fs::write(&path, "untrusted").unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
            }
        }
        assert!(
            scratch
                .apply(static_dns(Target::Debian), &manifest())
                .is_err()
        );
        assert_eq!(scratch.read("outside"), "unchanged\n");
    }
}

#[test]
fn multiple_interfaces_are_independent_and_byte_identical_on_reapplication() {
    let scratch = Scratch::new("network_config");
    let mut m = manifest();
    let mut second = m.network[0].clone();
    second.name = "enp5s0".into();
    second.mac = "52:54:00:11:22:44".into();
    second.ipv4_addresses = vec!["198.51.100.2/24".into()];
    second.ipv4_gateway = None;
    second.ipv6_addresses.clear();
    second.ipv6_gateway = None;
    m.network.push(second);
    let plan = static_dns(Target::Debian);
    let rendered = render_network_configuration(&plan, &m).unwrap();
    scratch.apply(plan, &m).unwrap();
    for file in rendered {
        assert_eq!(fs::read(scratch.0.join(file.path)).unwrap(), file.contents);
    }
    let config = scratch.read("etc/dhcpcd.conf");
    assert_eq!(config.matches("interface ens3\n").count(), 1);
    assert_eq!(config.matches("interface enp5s0\n").count(), 1);
}

#[test]
fn kernel_gai_and_openrc_dependencies_are_checked_before_publication() {
    let scratch = Scratch::new("network_config");
    let mut plan = InstallPlan::new(Target::Debian);
    plan.system.network.congestion = CongestionControl::Bbr;
    plan.system.network.qdisc = QueueDiscipline::Fq;
    assert!(required_modules(&plan.system.network, "").is_err());
    assert_eq!(
        required_modules(&plan.system.network, KERNEL).unwrap(),
        ["tcp_bbr"]
    );
    plan.system.network.address_preference = AddressPreference::Ipv4;
    scratch.write("etc/gai.conf", "precedence ::/0 99\n");
    assert!(scratch.apply(plan, &manifest()).is_err());
    assert!(!scratch.0.join("etc/dhcpcd.conf").exists());
    let mut plan = InstallPlan::new(Target::Alpine);
    plan.system.network.ipv6 = Ipv6Policy::Enable;
    assert!(scratch.apply(plan.clone(), &manifest()).is_err());
    scratch.service("sysctl");
    scratch.apply(plan, &manifest()).unwrap();
    assert_eq!(
        fs::read_link(scratch.0.join("etc/runlevels/boot/sysctl")).unwrap(),
        Path::new("/etc/init.d/sysctl")
    );
}

#[test]
fn manual_tcp_modules_and_complete_glibc_precedence_are_idempotent() {
    let scratch = Scratch::new("network_config");
    scratch.write("etc/gai.conf", "# keep\nlabel ::1/128 0\n");
    scratch.write(
        "etc/modules-load.d/90-rustaller-network.conf",
        "# keep\nloop\n",
    );
    let mut plan = InstallPlan::new(Target::Debian);
    plan.system.network.congestion = CongestionControl::Bbr;
    plan.system.network.qdisc = QueueDiscipline::Fq;
    plan.system.network.address_preference = AddressPreference::Ipv4;
    let live =
        validate_live_plan_with_uid(plan, "x86_64", 4096, rustaller::RUNTIME_VERSION, 0).unwrap();
    for _ in 0..2 {
        apply_network_configuration(&scratch.0, &live, &manifest(), KERNEL).unwrap();
    }
    let sysctl = scratch.read("etc/sysctl.d/90-rustaller-network.conf");
    assert!(sysctl.contains("net.ipv4.tcp_congestion_control = bbr"));
    assert!(!sysctl.contains("accept_ra"));
    assert_eq!(
        scratch.read("etc/gai.conf").matches("precedence ").count(),
        5
    );
    let modules = scratch.read("etc/modules-load.d/90-rustaller-network.conf");
    assert_eq!(modules.matches("tcp_bbr").count(), 1);
    assert!(modules.contains("loop\n"));
}

#[test]
fn competing_default_gateways_are_rejected_before_any_target_file_is_written() {
    for v6 in [false, true] {
        let scratch = Scratch::new("multiple-defaults");
        let mut m = manifest();
        let mut second = m.network[0].clone();
        second.name = "eth1".into();
        second.mac = "52:54:00:11:22:44".into();
        if v6 {
            second.ipv4_gateway = None;
        } else {
            second.ipv6_gateway = None;
        }
        m.network.push(second);
        assert!(scratch.apply(InstallPlan::new(Target::Debian), &m).is_err());
        assert!(!scratch.0.join("etc").exists());
    }
}
