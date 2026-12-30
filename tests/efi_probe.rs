mod support;

use rustaller::command::{CommandOutput, MockRunner};
use rustaller::deployment::DiskIdentity;
use rustaller::host::boot_facts::{BootCompatibility, BootFacts, BootPlan, StorageTransport};
use rustaller::host::efi_probe::{
    BootDeviceKind, BootloaderTarget, CompatibilityLevel, EfiBitness, EfiCompatibilityReport,
    EfivarfsState, FallbackBinaryStatus, FirmwareProfile, ObservedLoader, SecureBootState,
    SetupModeState, SourceBootContract, parse_efi_load_option,
};
use rustaller::model::{BootMode, InstallPlan, Target};
use std::fs;
use support::Scratch;

const GLOBAL_GUID: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";

fn utf16le_nul(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for u in text.encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn dp_node(dp_type: u8, subtype: u8, payload: &[u8]) -> Vec<u8> {
    let len = (4 + payload.len()) as u16;
    let mut node = Vec::with_capacity(usize::from(len));
    node.push(dp_type);
    node.push(subtype);
    node.extend_from_slice(&len.to_le_bytes());
    node.extend_from_slice(payload);
    node
}

fn dp_harddrive(part_num: u32, format: u8) -> Vec<u8> {
    let mut payload = vec![0u8; 38];
    payload[0..4].copy_from_slice(&part_num.to_le_bytes());
    // partition start & size
    payload[4..12].copy_from_slice(&2048u64.to_le_bytes());
    payload[12..20].copy_from_slice(&1048576u64.to_le_bytes());
    // GPT partition signature (must not leak into rendered summary)
    payload[20..36].copy_from_slice(b"SECRET-PART-GUID");
    payload[36] = format; // 1 = MBR, 2 = GPT
    payload[37] = 2; // GUID signature
    dp_node(0x04, 0x01, &payload)
}

fn dp_filepath(path: &str) -> Vec<u8> {
    dp_node(0x04, 0x04, &utf16le_nul(path))
}

fn dp_end() -> Vec<u8> {
    vec![0x7f, 0xff, 0x04, 0x00]
}

fn build_load_option(active: bool, description: &str, nodes: &[Vec<u8>]) -> Vec<u8> {
    let mut fp = Vec::new();
    for n in nodes {
        fp.extend_from_slice(n);
    }
    fp.extend_from_slice(&dp_end());

    let mut raw = Vec::new();
    // Linux efivarfs 4-byte attribute prefix (NV|BS|RT = 7)
    raw.extend_from_slice(&7u32.to_le_bytes());
    // EFI_LOAD_OPTION.Attributes
    let attrs: u32 = if active { 1 } else { 0 };
    raw.extend_from_slice(&attrs.to_le_bytes());
    // EFI_LOAD_OPTION.FilePathListLength
    raw.extend_from_slice(&(fp.len() as u16).to_le_bytes());
    // Description
    raw.extend_from_slice(&utf16le_nul(description));
    // FilePathList
    raw.extend_from_slice(&fp);
    raw
}

fn write_bytes(root: &Scratch, rel: &str, bytes: &[u8]) {
    let path = root.0.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn write_efivar(root: &Scratch, name: &str, bytes: &[u8]) {
    write_bytes(
        root,
        &format!("sys/firmware/efi/efivars/{name}-{GLOBAL_GUID}"),
        bytes,
    );
}

fn write_valid_x64_efi(root: &Scratch, rel: &str) {
    let mut bytes = vec![0u8; 4608];
    bytes[0..2].copy_from_slice(b"MZ");
    bytes[60..64].copy_from_slice(&64u32.to_le_bytes());
    bytes[64..70].copy_from_slice(b"PE\0\0\x64\x86");
    bytes[70..72].copy_from_slice(&1u16.to_le_bytes());
    bytes[84..86].copy_from_slice(&240u16.to_le_bytes());
    bytes[86..88].copy_from_slice(&2u16.to_le_bytes());
    bytes[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
    bytes[104..108].copy_from_slice(&4096u32.to_le_bytes());
    bytes[132] = 1;
    bytes[144..148].copy_from_slice(&8192u32.to_le_bytes());
    bytes[148..152].copy_from_slice(&4096u32.to_le_bytes());
    bytes[156] = 10;
    bytes[340..344].copy_from_slice(&4096u32.to_le_bytes());
    bytes[344..348].copy_from_slice(&512u32.to_le_bytes());
    bytes[348..352].copy_from_slice(&4096u32.to_le_bytes());
    bytes[364..368].copy_from_slice(&0x2000_0000u32.to_le_bytes());
    write_bytes(root, rel, &bytes);
}

fn write_valid_ia32_efi(root: &Scratch, rel: &str) {
    let mut bytes = vec![0u8; 512];
    bytes[0..2].copy_from_slice(b"MZ");
    bytes[0x3c..0x40].copy_from_slice(&64u32.to_le_bytes());
    bytes[64..70].copy_from_slice(b"PE\0\0\x4c\x01");
    bytes[88..90].copy_from_slice(&0x10bu16.to_le_bytes());
    bytes[88 + 68..88 + 70].copy_from_slice(&10u16.to_le_bytes());
    write_bytes(root, rel, &bytes);
}

fn setup_uefi_base(root: &Scratch, efivarfs_opts: &str, secure_boot: Option<u8>) {
    write_bytes(root, "sys/firmware/efi/fw_platform_size", b"64\n");
    write_bytes(
        root,
        "sys/firmware/efi/systab",
        b"ACPI20=0x7f000000\nSMBIOS3=0x7e000000\n",
    );
    fs::create_dir_all(root.0.join("sys/firmware/efi/efivars")).unwrap();
    write_bytes(
        root,
        "proc/self/mountinfo",
        format!(
            "30 20 0:5 / /sys/firmware/efi/efivars {efivarfs_opts} - efivarfs efivarfs {efivarfs_opts}\n"
        )
        .as_bytes(),
    );
    if let Some(sb) = secure_boot {
        write_efivar(root, "SecureBoot", &[7, 0, 0, 0, sb]);
    }
    write_efivar(root, "SetupMode", &[7, 0, 0, 0, 0]);
}

#[test]
fn efi_load_option_parser_handles_vendor_fallback_pxe_iscsi_and_malformed_inputs() {
    // Named vendor NVRAM entry (Debian shim)
    let debian = build_load_option(
        true,
        "debian",
        &[
            dp_harddrive(1, 2),
            dp_filepath("\\EFI\\debian\\shimx64.efi"),
        ],
    );
    let entry = parse_efi_load_option(0x0002, &debian).unwrap();
    assert_eq!(entry.boot_num, 2);
    assert!(entry.active);
    assert_eq!(entry.description, "debian");
    assert_eq!(
        entry.file_path.as_deref(),
        Some("\\EFI\\debian\\shimx64.efi")
    );
    assert_eq!(entry.device_kind, BootDeviceKind::LocalDisk);
    assert_eq!(entry.partition_format, Some(2));
    assert_eq!(entry.partition_number, Some(1));
    assert!(!entry.is_removable_fallback);

    // Removable fallback via explicit BOOTX64.EFI (case-insensitive)
    let fallback = build_load_option(
        true,
        "UEFI OS",
        &[dp_harddrive(1, 2), dp_filepath("\\efi\\boot\\bootx64.efi")],
    );
    assert!(
        parse_efi_load_option(1, &fallback)
            .unwrap()
            .is_removable_fallback
    );

    // Firmware disk-only fallback entry (no FilePath node)
    let disk_only = build_load_option(true, "UEFI QEMU HARDDISK", &[dp_harddrive(1, 2)]);
    let entry = parse_efi_load_option(0, &disk_only).unwrap();
    assert!(entry.is_removable_fallback);
    assert_eq!(entry.file_path, None);
    assert_eq!(entry.device_kind, BootDeviceKind::LocalDisk);

    // PXE / HTTP network boot entry
    let pxe = build_load_option(
        true,
        "UEFI PXEv4",
        &[
            dp_node(0x03, 0x0b, &[0u8; 32]),
            dp_node(0x03, 0x0c, &[0u8; 20]),
        ],
    );
    assert_eq!(
        parse_efi_load_option(3, &pxe).unwrap().device_kind,
        BootDeviceKind::NetworkPxeOrHttp
    );

    // iSCSI SAN boot entry (e.g. Oracle Cloud iSCSI boot volume)
    let iscsi = build_load_option(
        true,
        "Oracle iSCSI",
        &[
            dp_node(0x03, 0x0b, &[0u8; 32]),
            dp_node(0x03, 0x13, &[0u8; 16]),
        ],
    );
    assert_eq!(
        parse_efi_load_option(4, &iscsi).unwrap().device_kind,
        BootDeviceKind::Iscsi
    );

    // Malformed / truncated / unterminated / zero-length DP inputs must not panic
    for bad in [
        &[][..],
        &[7, 0, 0, 0, 1, 0],
        &[7, 0, 0, 0, 1, 0, 0, 0, 10, 0, b'A', 0], // unterminated UTF-16
        &[7, 0, 0, 0, 1, 0, 0, 0, 200, 0, 0, 0],   // FilePathListLength out of bounds
    ] {
        assert!(parse_efi_load_option(0, bad).is_none());
    }
    // Zero-length device path node stops cleanly without looping
    let mut zero_node = vec![7, 0, 0, 0, 1, 0, 0, 0, 4, 0, 0, 0];
    zero_node.extend_from_slice(&[0x04, 0x01, 0x00, 0x00]);
    let parsed = parse_efi_load_option(0, &zero_node).unwrap();
    assert_eq!(parsed.device_kind, BootDeviceKind::Unknown);
}

#[test]
fn kvm_ovmf_fallback_supports_grub_limine_and_rushb() {
    let root = Scratch::new("efi-ovmf-fallback");
    setup_uefi_base(&root, "rw", Some(0));
    write_bytes(
        &root,
        "sys/class/dmi/id/bios_vendor",
        b"EFI Development Kit II / OVMF\n",
    );
    write_efivar(&root, "BootCurrent", &[7, 0, 0, 0, 1, 0]);
    write_efivar(&root, "BootOrder", &[7, 0, 0, 0, 1, 0]);
    write_efivar(
        &root,
        "Boot0001",
        &build_load_option(
            true,
            "UEFI QEMU HARDDISK",
            &[dp_harddrive(1, 2), dp_filepath("\\EFI\\BOOT\\BOOTX64.EFI")],
        ),
    );
    // Append ESP mount and valid x64 BOOTX64.EFI + rushb/config.toml
    let mut mounts = fs::read_to_string(root.0.join("proc/self/mountinfo")).unwrap();
    mounts.push_str("31 20 8:1 / /boot rw - vfat /dev/vda1 rw\n");
    write_bytes(&root, "proc/self/mountinfo", mounts.as_bytes());
    write_valid_x64_efi(&root, "boot/EFI/BOOT/BOOTX64.EFI");
    write_bytes(&root, "boot/rushb/config.toml", b"schema_version = 1\n");

    let report = EfiCompatibilityReport::probe(&root.0, "gpt", 4096, StorageTransport::Nvme);
    assert_eq!(report.firmware_profile, FirmwareProfile::OvmfEdk2);
    assert_eq!(
        report.boot_contract,
        SourceBootContract::UefiRemovableFallback
    );
    assert_eq!(report.efi_bitness, EfiBitness::Bits64);
    assert_eq!(report.secure_boot, SecureBootState::Disabled);
    assert_eq!(report.setup_mode, SetupModeState::UserMode);
    assert_eq!(report.efivarfs, EfivarfsState::ReadWrite);
    assert_eq!(report.esp.fallback_x64, FallbackBinaryStatus::ValidX64);
    assert!(report.esp.observed_loaders.contains(&ObservedLoader::Rushb));
    for target in BootloaderTarget::ALL {
        assert_eq!(
            report.assessment(target).level,
            CompatibilityLevel::Supported,
            "unexpected verdict for {target:?}: {:?}",
            report.assessment(target)
        );
    }
    let summary = report.render_summary();
    assert!(!summary.contains("SECRET-PART-GUID"));
    assert!(summary.contains("GRUB: supported"));
    assert!(summary.contains("Limine: supported"));
    assert!(summary.contains("rushb: supported"));
}

#[test]
fn aws_nitro_stateless_nvram_recommends_removable_fallback_for_all_three_loaders() {
    let root = Scratch::new("efi-aws-nitro");
    setup_uefi_base(&root, "ro", None);
    write_bytes(&root, "sys/class/dmi/id/sys_vendor", b"Amazon EC2\n");
    write_bytes(&root, "sys/class/dmi/id/bios_vendor", b"Amazon EC2\n");

    let report = EfiCompatibilityReport::probe(&root.0, "gpt", 512, StorageTransport::Nvme);
    assert_eq!(report.firmware_profile, FirmwareProfile::AwsNitroUefi);
    assert_eq!(report.efivarfs, EfivarfsState::ReadOnly);
    assert_eq!(report.secure_boot, SecureBootState::Absent);
    assert_eq!(
        report.boot_contract,
        SourceBootContract::UefiRemovableFallback
    );
    assert!(
        report
            .assessment(BootloaderTarget::Grub)
            .strategy
            .contains("--removable --no-nvram")
    );
    for target in BootloaderTarget::ALL {
        assert_eq!(
            report.assessment(target).level,
            CompatibilityLevel::Supported
        );
    }
}

#[test]
fn gce_shielded_secure_boot_blocks_limine_and_rustaller_but_warns_grub_shim() {
    let root = Scratch::new("efi-gce-sb");
    setup_uefi_base(&root, "rw", Some(1));
    write_bytes(&root, "sys/class/dmi/id/bios_vendor", b"Google\n");
    write_bytes(
        &root,
        "sys/class/dmi/id/product_name",
        b"Google Compute Engine\n",
    );

    let report = EfiCompatibilityReport::probe(&root.0, "gpt", 4096, StorageTransport::VirtioScsi);
    assert_eq!(report.firmware_profile, FirmwareProfile::GoogleComputeUefi);
    assert_eq!(report.secure_boot, SecureBootState::Enabled);
    assert_eq!(
        report.assessment(BootloaderTarget::Grub).level,
        CompatibilityLevel::Warning
    );
    assert!(
        report
            .assessment(BootloaderTarget::Grub)
            .strategy
            .contains("shimx64")
    );
    assert_eq!(
        report.assessment(BootloaderTarget::Limine).level,
        CompatibilityLevel::Unsupported
    );
    assert_eq!(
        report.assessment(BootloaderTarget::Rushb).level,
        CompatibilityLevel::Unsupported
    );
}

#[test]
fn hyperv_gen2_vendor_nvram_entry_warns_fallback_only_loaders_and_boot_plan() {
    let root = Scratch::new("efi-hyperv-gen2");
    setup_uefi_base(&root, "rw", Some(0));
    write_bytes(
        &root,
        "sys/class/dmi/id/sys_vendor",
        b"Microsoft Corporation\n",
    );
    write_bytes(&root, "sys/class/dmi/id/product_name", b"Virtual Machine\n");
    write_bytes(
        &root,
        "sys/class/dmi/id/bios_vendor",
        b"Microsoft Corporation\n",
    );
    write_bytes(
        &root,
        "sys/class/dmi/id/bios_version",
        b"Hyper-V UEFI Release v4.1\n",
    );
    write_efivar(&root, "BootCurrent", &[7, 0, 0, 0, 2, 0]);
    write_efivar(&root, "BootOrder", &[7, 0, 0, 0, 2, 0, 1, 0]);
    write_efivar(
        &root,
        "Boot0002",
        &build_load_option(
            true,
            "ubuntu",
            &[
                dp_harddrive(1, 2),
                dp_filepath("\\EFI\\ubuntu\\shimx64.efi"),
            ],
        ),
    );

    let report = EfiCompatibilityReport::probe(&root.0, "gpt", 512, StorageTransport::HyperV);
    assert_eq!(report.firmware_profile, FirmwareProfile::HyperVGen2);
    assert_eq!(report.boot_contract, SourceBootContract::UefiVendorNvram);
    assert_eq!(
        report.assessment(BootloaderTarget::Grub).level,
        CompatibilityLevel::Supported
    );
    assert_eq!(
        report.assessment(BootloaderTarget::Limine).level,
        CompatibilityLevel::Warning
    );
    assert_eq!(
        report.assessment(BootloaderTarget::Rushb).level,
        CompatibilityLevel::Warning
    );
    assert!(
        report
            .assessment(BootloaderTarget::Rushb)
            .reasons
            .iter()
            .any(|r| r.contains("Hyper-V Gen2"))
    );

    // BootPlan should allow installation with an explicit NVRAM fallback warning
    let disk = DiskIdentity {
        device: "/dev/sda".into(),
        size_bytes: 32 * 1024_u64.pow(3),
        serial: "hv-disk".into(),
        wwn: String::new(),
        partition_table_id: String::new(),
        namespace_id: String::new(),
        topology: "vmbus/f8b3781a-1e82-4818-a1c3-63d806ec15bb/scsi:0:0:0".into(),
        logical_sector_size: 512,
        kernel_stamp: (0, 0),
        partitions: vec![],
    };
    let mut runner = MockRunner::new([CommandOutput::new(Some(0), b"gpt\n".to_vec(), vec![])]);
    let facts = BootFacts::collect(&mut runner, &root.0, &disk).unwrap();
    let plan = InstallPlan::new(Target::Debian);
    assert_eq!(facts.compatibility(&plan), BootCompatibility::Warning);
    let boot_plan = BootPlan::new(&plan, facts).unwrap();
    assert!(boot_plan.warnings.iter().any(|w| w.contains("NVRAM")));
}

#[test]
fn uefi_32bit_mixed_mode_blocks_rustaller_but_guides_grub_and_limine_to_ia32() {
    let root = Scratch::new("efi-ia32");
    setup_uefi_base(&root, "rw", Some(0));
    write_bytes(&root, "sys/firmware/efi/fw_platform_size", b"32\n");
    write_bytes(
        &root,
        "sys/class/dmi/id/bios_vendor",
        b"American Megatrends\n",
    );
    let mut mounts = fs::read_to_string(root.0.join("proc/self/mountinfo")).unwrap();
    mounts.push_str("31 20 8:1 / /boot/efi rw - vfat /dev/sda1 rw\n");
    write_bytes(&root, "proc/self/mountinfo", mounts.as_bytes());
    write_valid_ia32_efi(&root, "boot/efi/EFI/BOOT/BOOTIA32.EFI");

    let report = EfiCompatibilityReport::probe(&root.0, "gpt", 512, StorageTransport::SataAhci);
    assert_eq!(report.efi_bitness, EfiBitness::Bits32);
    assert_eq!(report.boot_contract, SourceBootContract::Uefi32BitMixed);
    assert_eq!(report.esp.fallback_ia32, FallbackBinaryStatus::ValidIa32);
    assert_eq!(
        report.assessment(BootloaderTarget::Grub).level,
        CompatibilityLevel::Warning
    );
    assert_eq!(
        report.assessment(BootloaderTarget::Limine).level,
        CompatibilityLevel::Warning
    );
    assert_eq!(
        report.assessment(BootloaderTarget::Rushb).level,
        CompatibilityLevel::Unsupported
    );
}

#[test]
fn uefi_pxe_network_boot_blocks_all_local_loaders_and_iscsi_warns() {
    let pxe_root = Scratch::new("efi-pxe");
    setup_uefi_base(&pxe_root, "rw", Some(0));
    write_bytes(&pxe_root, "sys/class/dmi/id/bios_vendor", b"OVMF\n");
    write_efivar(&pxe_root, "BootCurrent", &[7, 0, 0, 0, 5, 0]);
    write_efivar(
        &pxe_root,
        "Boot0005",
        &build_load_option(
            true,
            "UEFI HTTPv4",
            &[
                dp_node(0x03, 0x0b, &[0u8; 32]),
                dp_node(0x03, 0x18, b"http://boot"),
            ],
        ),
    );
    let report =
        EfiCompatibilityReport::probe(&pxe_root.0, "gpt", 512, StorageTransport::VirtioBlk);
    assert_eq!(report.boot_contract, SourceBootContract::UefiNetworkBoot);
    for target in BootloaderTarget::ALL {
        assert_eq!(
            report.assessment(target).level,
            CompatibilityLevel::Unsupported
        );
    }

    let iscsi_root = Scratch::new("efi-iscsi");
    setup_uefi_base(&iscsi_root, "rw", Some(0));
    write_bytes(&iscsi_root, "sys/class/dmi/id/bios_vendor", b"OVMF\n");
    write_efivar(&iscsi_root, "BootCurrent", &[7, 0, 0, 0, 6, 0]);
    write_efivar(
        &iscsi_root,
        "Boot0006",
        &build_load_option(
            true,
            "OCI iSCSI Boot",
            &[dp_node(0x03, 0x13, &[0u8; 16]), dp_harddrive(1, 2)],
        ),
    );
    let report =
        EfiCompatibilityReport::probe(&iscsi_root.0, "gpt", 512, StorageTransport::VirtioScsi);
    assert_eq!(report.boot_contract, SourceBootContract::UefiIscsiBoot);
    for target in BootloaderTarget::ALL {
        assert_eq!(report.assessment(target).level, CompatibilityLevel::Warning);
    }
}

#[test]
fn bios_hybrid_gpt_esp_cloud_image_stays_bios_and_reports_observed_esp_loaders() {
    let root = Scratch::new("bios-hybrid-cloud");
    fs::create_dir_all(root.0.join("sys/firmware")).unwrap();
    write_bytes(&root, "sys/class/dmi/id/bios_vendor", b"SeaBIOS\n");
    write_bytes(
        &root,
        "proc/self/mountinfo",
        b"25 1 8:15 / /boot/efi rw - vfat /dev/vda15 rw\n",
    );
    write_valid_x64_efi(&root, "boot/efi/EFI/BOOT/BOOTX64.EFI");
    write_bytes(&root, "boot/efi/EFI/debian/grubx64.efi", b"stub");
    write_bytes(&root, "boot/efi/EFI/debian/shimx64.efi", b"stub");
    write_bytes(&root, "boot/efi/EFI/limine/limine.conf", b"timeout: 3\n");
    write_bytes(&root, "boot/efi/loader/loader.conf", b"timeout 3\n");
    write_bytes(&root, "boot/efi/EFI/Linux/arch-linux.efi", b"stub");

    let report = EfiCompatibilityReport::probe(&root.0, "gpt", 512, StorageTransport::VirtioBlk);
    assert_eq!(report.running_mode, Some(BootMode::Bios));
    assert_eq!(report.firmware_profile, FirmwareProfile::SeaBios);
    assert_eq!(report.boot_contract, SourceBootContract::BiosHybridGptEsp);
    assert_eq!(report.esp.fallback_x64, FallbackBinaryStatus::ValidX64);
    for loader in [
        ObservedLoader::Grub,
        ObservedLoader::Shim,
        ObservedLoader::Limine,
        ObservedLoader::SystemdBoot,
        ObservedLoader::LinuxUki,
    ] {
        assert!(
            report.esp.observed_loaders.contains(&loader),
            "missing observed loader {loader:?}"
        );
    }
    for target in BootloaderTarget::ALL {
        assert_eq!(
            report.assessment(target).level,
            CompatibilityLevel::Supported
        );
        assert!(
            report
                .assessment(target)
                .reasons
                .iter()
                .any(|r| r.contains("Legacy BIOS"))
        );
    }
}

#[test]
fn uefi_unmounted_efivarfs_warns_in_live_boot_plan_without_crashing_post_kexec() {
    let root = Scratch::new("efi-live-no-efivarfs");
    write_bytes(&root, "sys/firmware/efi/fw_platform_size", b"64\n");
    write_bytes(&root, "sys/class/dmi/id/bios_vendor", b"OVMF\n");
    write_bytes(&root, "proc/cmdline", b"rustaller_live=1 efi=noruntime\n");

    let disk = DiskIdentity {
        device: "/dev/vda".into(),
        size_bytes: 16 * 1024_u64.pow(3),
        serial: "live-disk".into(),
        wwn: String::new(),
        partition_table_id: String::new(),
        namespace_id: String::new(),
        topology: "pci0000:00/0000:00:04.0/virtio-blk".into(),
        logical_sector_size: 512,
        kernel_stamp: (0, 0),
        partitions: vec![],
    };
    let mut runner = MockRunner::new([CommandOutput::new(Some(0), b"gpt\n".to_vec(), vec![])]);
    let facts = BootFacts::collect(&mut runner, &root.0, &disk).unwrap();
    assert!(facts.efi.runtime_services_disabled);
    assert_eq!(facts.efi.efivarfs, EfivarfsState::Unmounted);
    assert_eq!(facts.efi.secure_boot, SecureBootState::Unreadable);
    assert_eq!(
        facts.efi.boot_contract,
        SourceBootContract::UefiRuntimeUnavailable
    );
    // Source EFI probe marks unsigned loaders unsupported when Secure Boot is unreadable...
    assert_eq!(
        facts.efi.assessment(BootloaderTarget::Limine).level,
        CompatibilityLevel::Unsupported
    );
    assert_eq!(
        facts.efi.assessment(BootloaderTarget::Rushb).level,
        CompatibilityLevel::Unsupported
    );
    // ...while BootPlan in Live (after source-side validate_source_boot already passed)
    // stays Warning rather than aborting post-kexec installation.
    let plan = InstallPlan::new(Target::Alpine);
    assert_eq!(facts.compatibility(&plan), BootCompatibility::Warning);
    assert!(BootPlan::new(&plan, facts).is_ok());
}

#[test]
fn uefi_on_mbr_warns_and_xen_pv_and_firecracker_block_all_bootloaders() {
    let mbr_uefi = Scratch::new("efi-on-mbr");
    setup_uefi_base(&mbr_uefi, "rw", Some(0));
    write_bytes(&mbr_uefi, "sys/class/dmi/id/bios_vendor", b"VMware, Inc.\n");
    let report = EfiCompatibilityReport::probe(&mbr_uefi.0, "dos", 512, StorageTransport::Pvscsi);
    assert_eq!(report.firmware_profile, FirmwareProfile::VmwareEfi);
    for target in BootloaderTarget::ALL {
        assert_eq!(report.assessment(target).level, CompatibilityLevel::Warning);
        assert!(
            report
                .assessment(target)
                .reasons
                .iter()
                .any(|r| r.contains("MBR"))
        );
    }

    let xen_pv = Scratch::new("xen-pv");
    write_bytes(&xen_pv, "sys/hypervisor/type", b"xen\n");
    write_bytes(&xen_pv, "sys/hypervisor/guest_type", b"PVH\n");
    let report = EfiCompatibilityReport::probe(&xen_pv.0, "gpt", 512, StorageTransport::XenBlk);
    assert_eq!(
        report.boot_contract,
        SourceBootContract::ProviderDirectKernel
    );
    for target in BootloaderTarget::ALL {
        assert_eq!(
            report.assessment(target).level,
            CompatibilityLevel::Unsupported
        );
    }

    let fc = Scratch::new("firecracker");
    write_bytes(&fc, "sys/class/dmi/id/sys_vendor", b"Firecracker\n");
    let report = EfiCompatibilityReport::probe(&fc.0, "gpt", 512, StorageTransport::VirtioBlk);
    assert_eq!(
        report.firmware_profile,
        FirmwareProfile::DirectKernelMicroVm
    );
    assert_eq!(
        report.boot_contract,
        SourceBootContract::ProviderDirectKernel
    );
    for target in BootloaderTarget::ALL {
        assert_eq!(
            report.assessment(target).level,
            CompatibilityLevel::Unsupported
        );
    }
}
