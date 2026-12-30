//! Typed firmware and boot-path facts. Detection never authorizes erasure.
use crate::command::{CommandInput, CommandRunner, CommandSpec, OutputMode};
use crate::deployment::DiskIdentity;
use crate::host::efi_probe::{
    BootloaderTarget, CompatibilityLevel, EfiCompatibilityReport, SecureBootState,
    SourceBootContract,
};
use crate::host::preflight;
use crate::model::{BootMode, InstallPlan};
use std::fs;
use std::path::Path;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StorageTransport {
    VirtioBlk,
    VirtioScsi,
    SataAhci,
    Nvme,
    Pvscsi,
    XenBlk,
    HyperV,
    Ide,
    Usb,
    Unknown,
}

impl StorageTransport {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::VirtioBlk => "virtio-blk",
            Self::VirtioScsi => "virtio-scsi",
            Self::SataAhci => "sata/ahci",
            Self::Nvme => "nvme",
            Self::Pvscsi => "vmware-pvscsi",
            Self::XenBlk => "xen-block",
            Self::HyperV => "hyper-v-storvsc",
            Self::Ide => "ide",
            Self::Usb => "usb-storage",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootCompatibility {
    Supported,
    Warning,
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BootFacts {
    pub firmware: BootMode,
    pub bios_vendor: String,
    pub bios_version: String,
    pub logical_sector_size: u32,
    pub transport: StorageTransport,
    pub partition_table: String,
    pub efi: EfiCompatibilityReport,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BootPlan {
    pub facts: BootFacts,
    pub loader: &'static str,
    pub boot_size_mib: u32,
    pub rescue: bool,
    pub warnings: Vec<String>,
}

fn text(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

fn collect_sysfs_drivers(start: &Path) -> Vec<String> {
    let mut drivers = Vec::new();
    let mut current = Some(start);
    for _ in 0..8 {
        let Some(dir) = current else { break };
        for link in [dir.join("driver"), dir.join("device/driver")] {
            if let Ok(target) = fs::read_link(&link)
                && let Some(name) = target.file_name().and_then(|s| s.to_str())
            {
                let lower = name.to_ascii_lowercase();
                if !drivers.contains(&lower) {
                    drivers.push(lower);
                }
            }
        }
        current = dir.parent();
    }
    drivers
}

pub(crate) fn detect_transport(disk: &DiskIdentity, root: &Path) -> StorageTransport {
    let name = disk.device.strip_prefix("/dev/").unwrap_or(&disk.device);
    let block_path = root.join("sys/class/block").join(name);
    let canonical = fs::canonicalize(&block_path).ok();
    let sys = canonical
        .as_ref()
        .map(|path| path.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let drivers = canonical
        .as_deref()
        .map(collect_sysfs_drivers)
        .unwrap_or_else(|| collect_sysfs_drivers(&block_path));
    let has_driver = |needle: &str| drivers.iter().any(|d| d == needle);
    let topology = disk.topology.to_ascii_lowercase();
    let all = format!("{sys} {topology}");

    if has_driver("nvme") || all.contains("nvme") || name.starts_with("nvme") {
        StorageTransport::Nvme
    } else if has_driver("virtio_scsi")
        || (all.contains("virtio")
            && (all.contains("scsi") || (all.contains("/host") && all.contains("/target"))))
    {
        StorageTransport::VirtioScsi
    } else if has_driver("virtio_blk") || all.contains("virtio") || name.starts_with("vd") {
        StorageTransport::VirtioBlk
    } else if has_driver("vmw_pvscsi") || all.contains("pvscsi") {
        StorageTransport::Pvscsi
    } else if has_driver("vbd")
        || has_driver("xen-blkfront")
        || has_driver("xen_blkfront")
        || all.contains("/vbd-")
        || all.contains("xen/")
        || name.starts_with("xvd")
    {
        StorageTransport::XenBlk
    } else if has_driver("hv_storvsc")
        || has_driver("storvsc")
        || has_driver("vmbus")
        || all.contains("vmbus")
        || all.contains("hyperv")
    {
        StorageTransport::HyperV
    } else if has_driver("ahci")
        || has_driver("ata_piix")
        || has_driver("ata_generic")
        || all.contains("/ata")
        || all.contains("ahci")
    {
        StorageTransport::SataAhci
    } else if has_driver("usb-storage") || has_driver("uas") || all.contains("/usb") {
        StorageTransport::Usb
    } else if has_driver("ide-gd") || name.starts_with("hd") {
        StorageTransport::Ide
    } else {
        StorageTransport::Unknown
    }
}

fn probe_partition_table<R: CommandRunner>(
    runner: &mut R,
    device: &str,
) -> Result<String, &'static str> {
    let command = CommandSpec::new("blkid", ["-p", "-s", "PTTYPE", "-o", "value", "--", device])
        .phase("boot-partition-table")
        .env("LC_ALL", "C")
        .stdin(CommandInput::Null)
        .stdout_mode(OutputMode::Capture)
        .stderr_mode(OutputMode::Discard);
    let output = runner
        .run(&command)
        .map_err(|_| "cannot read disk partition-table type")?;
    // blkid returns exit status 2 when no partition table signature is found.
    if matches!(output.status, Some(0 | 2)) {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err("cannot read disk partition-table type")
    }
}

impl BootFacts {
    pub fn from_parts(
        firmware: BootMode,
        bios_vendor: String,
        bios_version: String,
        logical_sector_size: u32,
        transport: StorageTransport,
        partition_table: String,
    ) -> Self {
        let efi = EfiCompatibilityReport::from_synthetic_facts(
            firmware,
            &bios_vendor,
            &bios_version,
            logical_sector_size,
            transport,
            &partition_table,
        );
        Self {
            firmware,
            bios_vendor,
            bios_version,
            logical_sector_size,
            transport,
            partition_table,
            efi,
        }
    }

    pub fn collect<R: CommandRunner>(
        runner: &mut R,
        root: &Path,
        disk: &DiskIdentity,
    ) -> Result<Self, &'static str> {
        let firmware = preflight::inspect_firmware(root)?;
        let partition_table = probe_partition_table(runner, &disk.device)?;
        let transport = detect_transport(disk, root);
        let efi = EfiCompatibilityReport::probe(
            root,
            &partition_table,
            disk.logical_sector_size,
            transport,
        );
        Ok(Self {
            firmware,
            bios_vendor: text(&root.join("sys/class/dmi/id/bios_vendor")),
            bios_version: text(&root.join("sys/class/dmi/id/bios_version")),
            logical_sector_size: disk.logical_sector_size,
            transport,
            partition_table,
            efi,
        })
    }

    pub fn compatibility(&self, plan: &InstallPlan) -> BootCompatibility {
        if self.efi.virtualization_error.is_some()
            || matches!(
                self.efi.boot_contract,
                SourceBootContract::ProviderDirectKernel
                    | SourceBootContract::UnsupportedEnvironment
                    | SourceBootContract::UefiNetworkBoot
                    | SourceBootContract::Uefi32BitMixed
            )
        {
            return BootCompatibility::Unsupported;
        }
        if self.firmware == BootMode::Efi && self.efi.secure_boot == SecureBootState::Enabled {
            return BootCompatibility::Unsupported;
        }
        if self.firmware == BootMode::Bios && self.logical_sector_size != 512 {
            return BootCompatibility::Unsupported;
        }
        if self.firmware == BootMode::Efi
            && (self.bios_vendor.is_empty()
                || matches!(
                    self.efi.boot_contract,
                    SourceBootContract::UefiVendorNvram | SourceBootContract::UefiIscsiBoot
                )
                || self.partition_table.eq_ignore_ascii_case("dos"))
        {
            return BootCompatibility::Warning;
        }
        if self.firmware == BootMode::Bios
            && matches!(
                self.transport,
                StorageTransport::Nvme | StorageTransport::Pvscsi | StorageTransport::VirtioScsi
            )
        {
            return BootCompatibility::Warning;
        }
        if plan.is_rescue() {
            return BootCompatibility::Supported;
        }
        // Preserve compatibility when efivarfs is unmounted inside Alpine Live
        // after kexec; source-side validate_source_boot already gated Secure Boot.
        let assessment = self.efi.assessment(BootloaderTarget::Rushb);
        match assessment.level {
            CompatibilityLevel::Supported => BootCompatibility::Supported,
            CompatibilityLevel::Warning => BootCompatibility::Warning,
            CompatibilityLevel::Unsupported
                if self.firmware == BootMode::Efi
                    && matches!(
                        self.efi.secure_boot,
                        SecureBootState::Unreadable | SecureBootState::Invalid
                    ) =>
            {
                BootCompatibility::Warning
            }
            CompatibilityLevel::Unsupported => BootCompatibility::Unsupported,
        }
    }

    pub fn summary(&self) -> String {
        format!(
            "Firmware: {} ({})\nBIOS: {} {}\nStorage transport: {}\nLogical sector: {} bytes\nPartition table: {}\n{}",
            self.firmware.as_str(),
            if self.firmware == BootMode::Bios {
                "SeaBIOS-compatible path"
            } else {
                "x86_64 UEFI"
            },
            if self.bios_vendor.is_empty() {
                "unknown"
            } else {
                &self.bios_vendor
            },
            if self.bios_version.is_empty() {
                "unknown"
            } else {
                &self.bios_version
            },
            self.transport.as_str(),
            self.logical_sector_size,
            if self.partition_table.is_empty() {
                "unknown"
            } else {
                &self.partition_table
            },
            self.efi.render_summary().trim_end(),
        )
    }
}

impl BootPlan {
    pub fn new(plan: &InstallPlan, facts: BootFacts) -> Result<Self, &'static str> {
        let compatibility = facts.compatibility(plan);
        if compatibility == BootCompatibility::Unsupported {
            return Err(if let Some(err) = facts.efi.virtualization_error {
                err
            } else if facts.efi.boot_contract == SourceBootContract::UefiNetworkBoot {
                "current UEFI boot path is network (PXE/HTTP); local disk reinstall cannot override network boot automatically"
            } else if facts.efi.boot_contract == SourceBootContract::Uefi32BitMixed {
                "the x86_64 EFI loader requires 64-bit firmware"
            } else if facts.firmware == BootMode::Efi
                && facts.efi.secure_boot == SecureBootState::Enabled
            {
                "Secure Boot is enabled; the installer does not provide a signed target boot chain"
            } else if facts.firmware == BootMode::Bios {
                "BIOS boot requires a 512-byte logical-sector disk; use UEFI for 4Kn storage"
            } else {
                "firmware boot facts are incomplete"
            });
        }
        let mut warnings = Vec::new();
        if facts.firmware == BootMode::Bios
            && matches!(
                facts.transport,
                StorageTransport::Nvme | StorageTransport::Pvscsi | StorageTransport::VirtioScsi
            )
        {
            warnings.push(
                "Firmware boot from this storage controller has not been proven; UEFI is recommended when available"
                    .into(),
            );
        }
        if facts.firmware == BootMode::Bios && facts.transport == StorageTransport::Unknown {
            warnings.push(
                "Storage transport is unknown; verify the firmware option ROM can boot the selected disk"
                    .into(),
            );
        }
        if facts.firmware == BootMode::Bios
            && facts.efi.boot_contract == SourceBootContract::BiosHybridGptEsp
        {
            warnings.push(
                "Source disk contains an ESP, but firmware booted in Legacy BIOS mode; installation will remain BIOS"
                    .into(),
            );
        }
        if facts.firmware == BootMode::Efi && facts.bios_vendor.is_empty() {
            warnings.push(
                "Firmware vendor is unknown; verify the x86_64 UEFI boot path before relying on this installation"
                    .into(),
            );
        }
        if facts.firmware == BootMode::Efi
            && facts.efi.boot_contract == SourceBootContract::UefiVendorNvram
        {
            warnings.push(
                "Current host booted via a vendor NVRAM entry; rushb uses EFI/BOOT/BOOTX64.EFI without writing NVRAM — verify firmware fallback"
                    .into(),
            );
        }
        if facts.firmware == BootMode::Efi
            && facts.efi.boot_contract == SourceBootContract::UefiIscsiBoot
        {
            warnings.push(
                "Current UEFI BootCurrent is an iSCSI volume; verify firmware LoadFile2 and target iSCSI boot support"
                    .into(),
            );
        }
        if facts.firmware == BootMode::Efi && facts.partition_table.eq_ignore_ascii_case("dos") {
            warnings.push(
                "Source disk uses MBR under UEFI; installation will initialize a standard GPT FAT32 ESP"
                    .into(),
            );
        }
        Ok(Self {
            loader: match facts.firmware {
                BootMode::Bios => "rushb-bios",
                BootMode::Efi => "rushb-uefi",
            },
            boot_size_mib: plan.system.boot_size_mib.unwrap_or(512),
            rescue: true,
            facts,
            warnings,
        })
    }

    pub fn summary(&self) -> String {
        let mut text = format!(
            "Bootloader: {}\nRescue entry: {}\n{}",
            self.loader,
            if self.rescue { "enabled" } else { "disabled" },
            self.facts.summary()
        );
        for warning in &self.warnings {
            text.push_str("\nWarning: ");
            text.push_str(warning);
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(firmware: BootMode, sector: u32, transport: StorageTransport) -> BootFacts {
        BootFacts::from_parts(
            firmware,
            if firmware == BootMode::Efi {
                "EFI Development Kit II / OVMF".into()
            } else {
                "SeaBIOS".into()
            },
            "1.16.3".into(),
            sector,
            transport,
            "gpt".into(),
        )
    }

    #[test]
    fn bios_4kn_is_rejected_before_erasure() {
        let plan = InstallPlan::new(crate::model::Target::Debian);
        assert_eq!(
            facts(BootMode::Bios, 4096, StorageTransport::VirtioBlk).compatibility(&plan),
            BootCompatibility::Unsupported
        );
        assert!(
            BootPlan::new(
                &plan,
                facts(BootMode::Bios, 4096, StorageTransport::VirtioBlk)
            )
            .is_err()
        );
    }

    #[test]
    fn uefi_4kn_and_bios_firmware_risks_are_distinguished() {
        let plan = InstallPlan::new(crate::model::Target::Debian);
        assert!(
            BootPlan::new(&plan, facts(BootMode::Efi, 4096, StorageTransport::Nvme))
                .unwrap()
                .warnings
                .is_empty()
        );
        let warning =
            BootPlan::new(&plan, facts(BootMode::Bios, 512, StorageTransport::Nvme)).unwrap();
        assert_eq!(
            warning.facts.compatibility(&plan),
            BootCompatibility::Warning
        );
        assert!(!warning.warnings.is_empty());
    }

    #[test]
    fn transport_detection_handles_hyperv_xen_pvscsi_virtioscsi_and_avoids_hv_false_positive() {
        use crate::test_support::Scratch;
        use std::os::unix::fs::symlink;

        let make_disk = |device: &str, topology: &str| DiskIdentity {
            device: device.into(),
            size_bytes: 8 * 1024_u64.pow(3),
            serial: "s".into(),
            wwn: String::new(),
            partition_table_id: String::new(),
            namespace_id: String::new(),
            topology: topology.into(),
            logical_sector_size: 512,
            kernel_stamp: (0, 0),
            partitions: vec![],
        };

        // Ensure path containing "hv" in parent directory name does not falsely detect Hyper-V
        let scratch = Scratch::new("archive-hv-check");
        let blk = scratch.0.join("sys/class/block/sda");
        fs::create_dir_all(&blk).unwrap();
        assert_eq!(
            detect_transport(&make_disk("/dev/sda", ""), &scratch.0),
            StorageTransport::Unknown
        );

        // Hyper-V VMBus path
        let hv = Scratch::new("transport-hyperv");
        let hv_real = hv.0.join("sys/devices/LNXSYSTM:00/VMBUS:00/f8b3781a-1e82-4818-a1c3-63d806ec15bb/host0/target0:0:0/0:0:0:0/block/sda");
        fs::create_dir_all(&hv_real).unwrap();
        fs::create_dir_all(hv.0.join("sys/class/block")).unwrap();
        symlink(&hv_real, hv.0.join("sys/class/block/sda")).unwrap();
        assert_eq!(
            detect_transport(&make_disk("/dev/sda", ""), &hv.0),
            StorageTransport::HyperV
        );

        // Xen HVM VBD
        let xen = Scratch::new("transport-xen");
        let xen_real = xen.0.join("sys/devices/vbd-51712/block/xvda");
        fs::create_dir_all(&xen_real).unwrap();
        fs::create_dir_all(xen.0.join("sys/class/block")).unwrap();
        symlink(&xen_real, xen.0.join("sys/class/block/xvda")).unwrap();
        assert_eq!(
            detect_transport(&make_disk("/dev/xvda", ""), &xen.0),
            StorageTransport::XenBlk
        );

        // VMware PVSCSI via sysfs driver symlink (path itself does not contain "pvscsi")
        let vmw = Scratch::new("transport-pvscsi");
        let pci = vmw
            .0
            .join("sys/devices/pci0000:00/0000:00:15.0/0000:03:00.0");
        let sda = pci.join("host0/target0:0:0/0:0:0:0/block/sda");
        let drv = vmw.0.join("sys/bus/pci/drivers/vmw_pvscsi");
        fs::create_dir_all(&sda).unwrap();
        fs::create_dir_all(&drv).unwrap();
        fs::create_dir_all(vmw.0.join("sys/class/block")).unwrap();
        symlink(&drv, pci.join("driver")).unwrap();
        symlink(&sda, vmw.0.join("sys/class/block/sda")).unwrap();
        assert_eq!(
            detect_transport(&make_disk("/dev/sda", ""), &vmw.0),
            StorageTransport::Pvscsi
        );

        // VirtIO-SCSI without "scsi" in topology (must NOT misclassify as VirtioBlk)
        let vscsi = Scratch::new("transport-vscsi");
        let vreal = vscsi.0.join(
            "sys/devices/pci0000:00/0000:00:05.0/virtio2/host0/target0:0:0/0:0:0:0/block/sda",
        );
        fs::create_dir_all(&vreal).unwrap();
        fs::create_dir_all(vscsi.0.join("sys/class/block")).unwrap();
        symlink(&vreal, vscsi.0.join("sys/class/block/sda")).unwrap();
        assert_eq!(
            detect_transport(&make_disk("/dev/sda", ""), &vscsi.0),
            StorageTransport::VirtioScsi
        );
    }

    #[test]
    fn blkid_exit_code_2_is_treated_as_unknown_partition_table() {
        use crate::command::{CommandOutput, MockRunner};
        use crate::test_support::Scratch;

        let scratch = Scratch::new("blkid-empty");
        let disk = DiskIdentity {
            device: "/dev/vda".into(),
            size_bytes: 8 * 1024_u64.pow(3),
            serial: "s".into(),
            wwn: String::new(),
            partition_table_id: String::new(),
            namespace_id: String::new(),
            topology: "pci0000:00/0000:00:04.0/virtio-blk".into(),
            logical_sector_size: 512,
            kernel_stamp: (0, 0),
            partitions: vec![],
        };
        let mut runner = MockRunner::new([CommandOutput::new(Some(2), vec![], vec![])]);
        let facts = BootFacts::collect(&mut runner, &scratch.0, &disk).unwrap();
        assert_eq!(facts.partition_table, "");
        assert_eq!(facts.transport, StorageTransport::VirtioBlk);
    }
}
