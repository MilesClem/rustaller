//! Typed firmware and boot-path facts. Detection never authorizes erasure.
use crate::command::{CommandRunner, CommandSpec, capture_checked};
use crate::deployment::DiskIdentity;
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

fn transport(disk: &DiskIdentity, root: &Path) -> StorageTransport {
    let name = disk.device.strip_prefix("/dev/").unwrap_or(&disk.device);
    let sys = fs::canonicalize(root.join("sys/class/block").join(name))
        .map(|path| path.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let topology = disk.topology.to_ascii_lowercase();
    let all = format!("{sys} {topology}");
    if all.contains("nvme") {
        StorageTransport::Nvme
    } else if all.contains("virtio") && all.contains("scsi") {
        StorageTransport::VirtioScsi
    } else if all.contains("virtio") {
        StorageTransport::VirtioBlk
    } else if all.contains("pvscsi") {
        StorageTransport::Pvscsi
    } else if all.contains("xen") {
        StorageTransport::XenBlk
    } else if all.contains("hv") || all.contains("hyperv") {
        StorageTransport::HyperV
    } else if all.contains("ata") || all.contains("ahci") {
        StorageTransport::SataAhci
    } else if all.contains("usb") {
        StorageTransport::Usb
    } else if name.starts_with("hd") {
        StorageTransport::Ide
    } else {
        StorageTransport::Unknown
    }
}

impl BootFacts {
    pub fn collect<R: CommandRunner>(
        runner: &mut R,
        root: &Path,
        disk: &DiskIdentity,
    ) -> Result<Self, &'static str> {
        let firmware = preflight::inspect_firmware(root)?;
        let output = capture_checked(
            runner,
            &CommandSpec::new("blkid", ["-p", "-s", "PTTYPE", "-o", "value", &disk.device])
                .phase("boot-partition-table")
                .env("LC_ALL", "C"),
        )
        .map_err(|_| "cannot read disk partition-table type")?;
        let partition_table = String::from_utf8_lossy(&output).trim().to_owned();
        Ok(Self {
            firmware,
            bios_vendor: text(&root.join("sys/class/dmi/id/bios_vendor")),
            bios_version: text(&root.join("sys/class/dmi/id/bios_version")),
            logical_sector_size: disk.logical_sector_size,
            transport: transport(disk, root),
            partition_table,
        })
    }

    pub fn compatibility(&self, plan: &InstallPlan) -> BootCompatibility {
        if self.firmware == BootMode::Bios && self.logical_sector_size != 512 {
            return BootCompatibility::Unsupported;
        }
        if self.firmware == BootMode::Efi && self.bios_vendor.is_empty() {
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
        if plan.hold == Some(1) {
            return BootCompatibility::Supported;
        }
        BootCompatibility::Supported
    }

    pub fn summary(&self) -> String {
        format!(
            "Firmware: {} ({})\nBIOS: {} {}\nStorage transport: {}\nLogical sector: {} bytes\nPartition table: {}",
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
        )
    }
}

impl BootPlan {
    pub fn new(plan: &InstallPlan, facts: BootFacts) -> Result<Self, &'static str> {
        let compatibility = facts.compatibility(plan);
        if compatibility == BootCompatibility::Unsupported {
            return Err(if facts.firmware == BootMode::Bios {
                "BIOS boot requires a 512-byte logical-sector disk; use UEFI for 4Kn storage"
            } else {
                "firmware boot facts are incomplete"
            });
        }
        let mut warnings = Vec::new();
        if compatibility == BootCompatibility::Warning {
            warnings.push(if facts.firmware == BootMode::Bios {
                "Firmware boot from this storage controller has not been proven; UEFI is recommended when available".into()
            } else {
                "Firmware vendor is unknown; verify the x86_64 UEFI boot path before relying on this installation".into()
            });
        }
        if facts.firmware == BootMode::Bios && facts.transport == StorageTransport::Unknown {
            warnings.push("Storage transport is unknown; verify the firmware option ROM can boot the selected disk".into());
        }
        Ok(Self {
            loader: match facts.firmware {
                BootMode::Bios => "rustaller-boot-bios",
                BootMode::Efi => "rustaller-boot-uefi",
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
        BootFacts {
            firmware,
            bios_vendor: "SeaBIOS".into(),
            bios_version: "1.16.3".into(),
            logical_sector_size: sector,
            transport,
            partition_table: "gpt".into(),
        }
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
}
