mod support;
use rustaller::command::{CommandOutput, MockRunner};
use rustaller::worker::firstboot::{
    apply_network_fixes_from_links, cleanup_firstboot, eth_names_by_mac, install_firstboot_service,
    lookup_ethx_by_mac, render_firstboot_service, run_firstboot,
};
use std::fs;
use std::os::unix::fs::PermissionsExt;

use crate::support::Scratch;

const IP_LINKS: &str = "2: ens3: <UP> link/ether 00:11:22:33:44:55\n3: enp5s0: <UP> link/ether 00:11:22:33:44:66\n4: ens7: <UP> master ens3 link/ether 00:11:22:33:44:55\n";

#[test]
fn planned_mac_must_reappear_and_settle_even_when_other_links_flap() {
    let scratch = Scratch::new("firstboot-stabilize");
    scratch.write(
        "etc/dhcpcd.conf",
        "# mac 00:11:22:33:44:55\ninterface eth0\n",
    );
    fs::create_dir_all(scratch.0.join("run")).unwrap();
    let samples = [
        "2: ens2: <UP,LOWER_UP> link/ether 00:11:22:33:44:55\n",
        "1: lo: <LOOPBACK>\n",
        "3: ens3: <BROADCAST> link/ether 00:11:22:33:44:55\n",
        "3: ens3: <UP,NO-CARRIER> link/ether 00:11:22:33:44:55\n9: other: <UP> link/ether 00:11:22:33:44:99\n",
        "3: ens3: <BROADCAST> link/ether 00:11:22:33:44:55\n",
    ];
    let mut runner = MockRunner::new(
        samples.map(|sample| CommandOutput::new(Some(0), sample.as_bytes().to_vec(), vec![])),
    );
    run_firstboot(&mut runner, &scratch.0).unwrap();
    assert_eq!(runner.calls().len(), samples.len());
    assert_eq!(
        scratch.read("etc/dhcpcd.conf"),
        "# mac 00:11:22:33:44:55\ninterface ens3\n"
    );
    assert!(
        scratch
            .0
            .join("run/rustaller-firstboot-network-ready")
            .is_file()
    );
}

#[test]
fn mac_lookup_preserves_master_and_azure_slave_rules() {
    assert_eq!(
        eth_names_by_mac(IP_LINKS, "00:11:22:33:44:55", false),
        ["ens3"]
    );
    assert_eq!(
        eth_names_by_mac(IP_LINKS, "00:11:22:33:44:55", true),
        ["ens7"]
    );
    assert_eq!(
        eth_names_by_mac(IP_LINKS, "AA:BB:CC:DD:EE:FF", false),
        Vec::<String>::new()
    );
}

#[test]
fn mac_lookup_uses_native_rust_parsing_and_checks_ip_failures_and_ambiguity() {
    let mut runner = MockRunner::new([CommandOutput::new(
        Some(0),
        IP_LINKS.as_bytes().to_vec(),
        Vec::new(),
    )]);
    assert_eq!(
        lookup_ethx_by_mac(&mut runner, "00:11:22:33:44:55", false).unwrap(),
        Some("ens3".into())
    );
    assert_eq!(runner.calls().len(), 1);
    assert_eq!(runner.calls()[0].program, "ip");
    let mut failed = MockRunner::new([CommandOutput::new(Some(1), Vec::new(), Vec::new())]);
    assert!(lookup_ethx_by_mac(&mut failed, "00:11:22:33:44:55", false).is_err());
    let duplicate = format!("{IP_LINKS}5: eth9: <UP> link/ether 00:11:22:33:44:55\n");
    let mut ambiguous = MockRunner::new([CommandOutput::new(
        Some(0),
        duplicate.into_bytes(),
        Vec::new(),
    )]);
    assert!(lookup_ethx_by_mac(&mut ambiguous, "00:11:22:33:44:55", false).is_err());
}

#[test]
fn dhcpcd_rewrite_matches_existing_firstboot_fixture_byte_for_byte() {
    let input = "# mac 00:11:22:33:44:55\ninterface eth0\nstatic ip_address=192.0.2.1/32\n# mac 00:11:22:33:44:66\ninterface eth1\n";
    let expected = "# mac 00:11:22:33:44:55\ninterface ens3\nstatic ip_address=192.0.2.1/32\n# mac 00:11:22:33:44:66\ninterface enp5s0\n";
    let scratch = Scratch::new("dhcpcd-rewrite");
    fs::create_dir_all(scratch.0.join("etc")).unwrap();
    fs::write(scratch.0.join("etc/dhcpcd.conf"), input).unwrap();
    apply_network_fixes_from_links(&scratch.0, IP_LINKS).unwrap();
    assert_eq!(
        fs::read(scratch.0.join("etc/dhcpcd.conf")).unwrap(),
        expected.as_bytes()
    );
    apply_network_fixes_from_links(&scratch.0, IP_LINKS).unwrap();
    assert_eq!(
        fs::read(scratch.0.join("etc/dhcpcd.conf")).unwrap(),
        expected.as_bytes()
    );
}

#[test]
fn openrc_service_installs_matching_worker_and_only_native_integration_glue() {
    let scratch = Scratch::new("service-openrc");
    fs::create_dir_all(&scratch.0).unwrap();
    let mut runner = MockRunner::new([CommandOutput::new(Some(0), vec![], vec![])]);
    let worker = format!("ELF {}", rustaller::RUNTIME_VERSION);
    install_firstboot_service(&mut runner, &scratch.0, worker.as_bytes()).unwrap();
    let path = scratch.0.join("etc/init.d/fix-eth-name");
    let service = fs::read_to_string(&path).unwrap();
    assert_eq!(service, render_firstboot_service());
    assert!(service.starts_with("#!/sbin/openrc-run\n"));
    assert!(service.contains("before dhcpcd"));
    assert!(service.contains("/usr/local/bin/rustaller-worker firstboot-fix"));
    assert!(service.contains("/usr/local/bin/rustaller-worker cleanup-openrc"));
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(
        fs::read(scratch.0.join("usr/local/bin/rustaller-worker")).unwrap(),
        worker.as_bytes()
    );
    assert_eq!(runner.calls().len(), 1);
    assert_eq!(runner.calls()[0].program, "chroot");
    assert_eq!(
        runner.calls()[0].args[1..],
        ["rc-update", "add", "fix-eth-name", "boot"]
    );
}

#[test]
fn mismatched_worker_version_is_rejected_before_writing_service_files() {
    let scratch = Scratch::new("mismatched-worker");
    let mut runner = MockRunner::empty();
    assert!(
        install_firstboot_service(&mut runner, &scratch.0, b"ELF without the current version",)
            .is_err()
    );
    assert!(!scratch.0.join("usr/local/bin/rustaller-worker").exists());
    assert!(runner.calls().is_empty());
}

#[test]
fn openrc_cleanup_runs_service_commands_then_removes_the_one_shot_worker() {
    let scratch = Scratch::new("cleanup-openrc");
    let root = &scratch.0;
    fs::create_dir_all(root.join("etc/init.d")).unwrap();
    fs::create_dir_all(root.join("usr/local/bin")).unwrap();
    fs::write(root.join("etc/init.d/fix-eth-name"), "service").unwrap();
    fs::write(root.join("usr/local/bin/rustaller-worker"), "worker").unwrap();
    let mut runner = MockRunner::new([CommandOutput::new(Some(0), Vec::new(), Vec::new())]);

    assert!(cleanup_firstboot(&mut runner, root).is_err());
    assert!(runner.calls().is_empty());
    scratch.write("run/rustaller-firstboot-network-ready", "ready\n");

    cleanup_firstboot(&mut runner, root).expect("cleanup one-shot service");

    assert_eq!(runner.calls().len(), 1);
    assert_eq!(runner.calls()[0].program, "rc-update");
    assert_eq!(runner.calls()[0].args, ["del", "fix-eth-name", "boot"]);
    assert!(!root.join("etc/init.d/fix-eth-name").exists());
    assert!(!root.join("usr/local/bin/rustaller-worker").exists());
}

#[test]
fn firstboot_rejects_symlinks_hardlinks_and_missing_macs_without_publication() {
    use std::os::unix::fs::symlink;
    for scenario in ["symlink", "hardlink", "missing", "absent"] {
        let scratch = Scratch::new(scenario);
        fs::create_dir_all(scratch.0.join("etc")).unwrap();
        let outside = scratch.0.join("outside");
        fs::write(&outside, "unchanged\n").unwrap();
        let interfaces = scratch.0.join("etc/dhcpcd.conf");
        match scenario {
            "symlink" => symlink(&outside, &interfaces).unwrap(),
            "hardlink" => fs::hard_link(&outside, &interfaces).unwrap(),
            "absent" => {}
            _ => fs::write(&interfaces, "# mac 52:54:00:99:99:99\ninterface eth0\n").unwrap(),
        }
        assert!(
            apply_network_fixes_from_links(&scratch.0, IP_LINKS).is_err(),
            "{scenario}"
        );
        assert_eq!(fs::read_to_string(&outside).unwrap(), "unchanged\n");
        if scenario == "missing" {
            assert!(fs::read_to_string(&interfaces).unwrap().contains("# mac "));
        }
    }
}
