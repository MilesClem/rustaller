mod support;
use rustaller::codec::{PlanCodecError, decode_plan, encode_plan};
use rustaller::config::{DnsMode, ExplicitNetwork, Ipv6Policy, RootFilesystem};
use rustaller::model::{InstallPlan, PlanError, Target, validate_host_arch};
use support::TEST_PUBLIC_KEY;

fn plan(target: Target) -> InstallPlan {
    let mut plan = InstallPlan::new(target);
    plan.ssh_keys = vec![TEST_PUBLIC_KEY.into()];
    plan
}

#[test]
fn plans_roundtrip_for_every_target_and_reject_incompatible_schemas() {
    for target in [Target::Alpine, Target::Debian, Target::Arch, Target::Gentoo] {
        let selected = plan(target);
        let decoded = decode_plan(&encode_plan(&selected).unwrap()).unwrap();
        assert_eq!(decoded, selected);
        assert_eq!(decoded.account_name(), "root");
        let mut old = encode_plan(&selected).unwrap();
        let offset = b"RINSTALL\0".len();
        old[offset..offset + 2].copy_from_slice(&12_u16.to_le_bytes());
        assert_eq!(
            decode_plan(&old),
            Err(PlanCodecError::InvalidPlan(PlanError::UnsupportedSchema(
                12
            )))
        );
    }
    for schema in [1_u16, 2, 3, 4, rustaller::model::CURRENT_SCHEMA_VERSION + 1] {
        let mut bytes = b"RINSTALL\0".to_vec();
        bytes.extend_from_slice(&schema.to_le_bytes());
        assert!(decode_plan(&bytes).is_err());
    }
}

#[test]
fn plan_encoding_rejects_unresolved_and_malformed_ssh_keys() {
    for ssh_key in ["/run/rustaller-vm/client.pub", "ssh-ed25519 not-a-key"] {
        let mut selected = plan(Target::Debian);
        selected.ssh_keys = vec![ssh_key.into()];
        assert!(matches!(
            encode_plan(&selected),
            Err(PlanCodecError::UnresolvedSshKey)
        ));
    }
}

#[test]
fn only_amd64_hosts_are_supported() {
    assert!(validate_host_arch("x86_64").is_ok());
    for machine in ["aarch64", "i686", "AMD64", ""] {
        assert!(validate_host_arch(machine).is_err());
    }
}

#[test]
fn credentials_require_public_keys_and_valid_accounts() {
    for target in [Target::Alpine, Target::Debian, Target::Arch, Target::Gentoo] {
        let mut selected = plan(target);
        selected.validate_install_credentials().unwrap();
        selected.ssh_keys.clear();
        assert!(selected.validate_install_credentials().is_err());
        selected.ssh_keys = vec!["ssh-ed25519 not-a-key".into()];
        assert!(!rustaller::shared::configure::valid_public_key(
            "ssh-ed25519 not-a-key"
        ));
        selected.ssh_keys = vec![TEST_PUBLIC_KEY.into()];
        selected.username = Some("alice".into());
        selected.validate_install_credentials().unwrap();
        assert_eq!(selected.account_name(), "alice");
    }
}

#[test]
fn target_disk_and_partition_limits_are_validated() {
    let mut selected = plan(Target::Debian);
    selected.target_disk = Some("/dev/vda".into());
    selected.system.boot_size_mib = Some(1024);
    selected.system.root_size_mib = Some(4096);
    selected.system.root_filesystem = RootFilesystem::Ext4;
    selected.validate().unwrap();
    selected.system.boot_size_mib = Some(511);
    assert!(selected.validate().is_err());
    selected.system.boot_size_mib = Some(1024);
    selected.system.root_size_mib = Some(511);
    assert!(selected.validate().is_err());
    selected.target_disk = Some("/dev/vda1".into());
    assert!(selected.validate().is_err());
}

#[test]
fn explicit_network_preserves_independent_family_policy() {
    let mut selected = plan(Target::Debian);
    selected.system.explicit_network = Some(ExplicitNetwork {
        mac: "52:54:00:11:22:33".into(),
        ipv4_address: None,
        ipv4_gateway: None,
        ipv6_address: Some("2001:db8::2/64".into()),
        ipv6_gateway: Some("fe80::1".into()),
        dhcp4: true,
        dhcp6: false,
        accept_ra: false,
    });
    selected.validate().unwrap();
    selected.system.network.ipv6 = Ipv6Policy::Disable;
    assert!(selected.validate().is_err());
    selected
        .system
        .explicit_network
        .as_mut()
        .unwrap()
        .ipv6_address = None;
    selected
        .system
        .explicit_network
        .as_mut()
        .unwrap()
        .ipv6_gateway = None;
    selected.validate().unwrap();
}

#[test]
fn rescue_allows_only_live_network_settings_and_hold_three_roundtrips() {
    let mut selected = plan(Target::Alpine);
    selected.hold = Some(1);
    selected.system.explicit_network = Some(ExplicitNetwork {
        mac: "52:54:00:11:22:33".into(),
        ipv4_address: Some("192.0.2.42/24".into()),
        ipv4_gateway: Some("192.0.2.1".into()),
        ..Default::default()
    });
    selected.system.network.mtu = Some(1450);
    selected.system.network.ipv6 = Ipv6Policy::Disable;
    selected.system.dns.mode = DnsMode::Static;
    selected.system.dns.servers = vec!["192.0.2.53".parse().unwrap()];
    assert_eq!(
        decode_plan(&encode_plan(&selected).unwrap()).unwrap(),
        selected
    );
    let mut invalid = selected.clone();
    invalid.system.swap.size_mib = Some(128);
    assert!(invalid.validate().is_err());
    invalid = selected.clone();
    invalid.system.network.fastopen = Some(3);
    assert!(invalid.validate().is_err());
    invalid = selected.clone();
    invalid.system.root_filesystem = RootFilesystem::Ext4;
    assert!(invalid.validate().is_err());
    selected.hold = Some(3);
    let decoded = decode_plan(&encode_plan(&selected).unwrap()).unwrap();
    assert!(decoded.requires_live_approval() && !decoded.is_rescue());
    selected.hold = Some(4);
    assert_eq!(selected.validate(), Err(PlanError::InvalidHold));
}

#[test]
fn dns_and_tcp_policies_are_bounded() {
    let mut selected = plan(Target::Debian);
    selected.system.dns.mode = DnsMode::Static;
    selected.system.dns.servers = vec!["1.1.1.1".parse().unwrap()];
    selected.system.dns.search_domains = vec!["example.test".into()];
    selected.system.network.mtu = Some(1500);
    selected.system.network.congestion = "bbr".parse().unwrap();
    selected.system.network.qdisc = "fq".parse().unwrap();
    selected.validate().unwrap();
    selected
        .system
        .dns
        .servers
        .push("127.0.0.1".parse().unwrap());
    assert!(selected.validate().is_err());
    selected.system.dns.servers.pop();
    selected.system.network.mtu = Some(1200);
    assert!(selected.validate().is_err());
}

#[test]
fn swap_and_frp_are_opt_in_and_bounded() {
    let mut selected = plan(Target::Debian);
    selected.system.swap.size_mib = Some(2048);
    selected.system.swap.swappiness = Some(10);
    selected.validate().unwrap();
    selected.system.swap.swappiness = Some(201);
    assert!(selected.validate().is_err());
    assert!(matches!(
        selected.validate(),
        Err(PlanError::SystemConfig(_))
    ));
}
