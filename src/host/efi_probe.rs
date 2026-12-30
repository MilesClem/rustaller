//! Read-only source EFI and VPS firmware boot compatibility probe.
//!
//! Inspects sysfs/procfs firmware state, pure-Rust `EFI_LOAD_OPTION` / Device
//! Path NVRAM entries, and mounted ESP artifacts without requiring external
//! utilities such as `efibootmgr`. Evaluates compatibility across GRUB,
//! Limine, and Rustaller's self-developed EFI-stub/BIOS bootloader while
//! accounting for common VPS hypervisor and provider boot contracts.
//!
//! Privacy: Never reads Secure Boot key databases (`PK`/`KEK`/`db`/`dbx`) and
//! never exposes disk serials, WWNs, or raw partition GUIDs in rendered summaries.
use crate::host::boot_facts::StorageTransport;
use crate::host::preflight;
use crate::model::BootMode;
use std::fs;
use std::io::Read;
use std::path::Path;

const GLOBAL_EFI_GUID: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
const MAX_EFIVAR_BYTES: usize = 16 * 1024;
const MAX_EFI_HEADER_BYTES: usize = 64 * 1024;
const MAX_SCAN_ENTRIES: usize = 64;
const MAX_DEVICE_PATH_NODES: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootloaderTarget {
    Grub,
    Limine,
    Rushb,
}

impl BootloaderTarget {
    pub const ALL: [Self; 3] = [Self::Grub, Self::Limine, Self::Rushb];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grub => "GRUB",
            Self::Limine => "Limine",
            Self::Rushb => "rushb",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompatibilityLevel {
    Supported,
    Warning,
    Unsupported,
}

impl CompatibilityLevel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Supported => "supported",
            Self::Warning => "warning",
            Self::Unsupported => "unsupported",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EfiBitness {
    Bits64,
    Bits32,
    NotApplicable,
    Unknown,
}

impl EfiBitness {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bits64 => "64-bit",
            Self::Bits32 => "32-bit (IA32)",
            Self::NotApplicable => "not applicable",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SecureBootState {
    Disabled,
    Enabled,
    Absent,
    Unreadable,
    Invalid,
    NotApplicable,
}

impl SecureBootState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Enabled => "enabled",
            Self::Absent => "absent (firmware without Secure Boot)",
            Self::Unreadable => "unreadable",
            Self::Invalid => "invalid",
            Self::NotApplicable => "not applicable",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SetupModeState {
    UserMode,
    SetupMode,
    Absent,
    Unknown,
    NotApplicable,
}

impl SetupModeState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UserMode => "user mode",
            Self::SetupMode => "setup mode",
            Self::Absent => "absent",
            Self::Unknown => "unknown",
            Self::NotApplicable => "not applicable",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EfivarfsState {
    NotApplicable,
    Unmounted,
    ReadOnly,
    ReadWrite,
    Unreadable,
}

impl EfivarfsState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotApplicable => "not applicable",
            Self::Unmounted => "unmounted",
            Self::ReadOnly => "mounted read-only",
            Self::ReadWrite => "mounted read-write",
            Self::Unreadable => "mounted but unreadable",
        }
    }

    pub const fn is_readable(self) -> bool {
        matches!(self, Self::ReadOnly | Self::ReadWrite)
    }

    pub const fn is_writable(self) -> bool {
        matches!(self, Self::ReadWrite)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FirmwareProfile {
    OvmfEdk2,
    AwsNitroUefi,
    GoogleComputeUefi,
    HyperVGen2,
    VmwareEfi,
    XenHvmUefi,
    CustomOrBareMetalUefi,
    SeaBios,
    HyperVGen1,
    VmwareBios,
    XenHvmBios,
    CustomOrBareMetalBios,
    DirectKernelMicroVm,
    Unknown,
}

impl FirmwareProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OvmfEdk2 => "OVMF / EDK II UEFI",
            Self::AwsNitroUefi => "AWS EC2 / Nitro UEFI",
            Self::GoogleComputeUefi => "Google Compute Engine UEFI",
            Self::HyperVGen2 => "Microsoft Hyper-V Gen2 / Azure UEFI",
            Self::VmwareEfi => "VMware EFI",
            Self::XenHvmUefi => "Xen HVM UEFI (OVMF)",
            Self::CustomOrBareMetalUefi => "Generic / Bare-metal UEFI",
            Self::SeaBios => "SeaBIOS / QEMU PC BIOS",
            Self::HyperVGen1 => "Microsoft Hyper-V Gen1 BIOS",
            Self::VmwareBios => "VMware BIOS",
            Self::XenHvmBios => "Xen HVM BIOS",
            Self::CustomOrBareMetalBios => "Generic / Bare-metal PC BIOS",
            Self::DirectKernelMicroVm => "Direct-kernel MicroVM / Paravirt",
            Self::Unknown => "Unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BootDeviceKind {
    LocalDisk,
    NetworkPxeOrHttp,
    Iscsi,
    FirmwareApp,
    Unknown,
}

impl BootDeviceKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LocalDisk => "local-disk",
            Self::NetworkPxeOrHttp => "network-pxe/http",
            Self::Iscsi => "iscsi",
            Self::FirmwareApp => "firmware-app",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EfiBootEntry {
    pub boot_num: u16,
    pub active: bool,
    pub description: String,
    pub file_path: Option<String>,
    pub device_kind: BootDeviceKind,
    pub partition_format: Option<u8>,
    pub partition_number: Option<u32>,
    pub is_removable_fallback: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceBootContract {
    UefiRemovableFallback,
    UefiVendorNvram,
    UefiNetworkBoot,
    UefiIscsiBoot,
    UefiRuntimeUnavailable,
    Uefi32BitMixed,
    BiosHybridGptEsp,
    BiosDisk,
    ProviderDirectKernel,
    UnsupportedEnvironment,
}

impl SourceBootContract {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UefiRemovableFallback => "UEFI removable/fallback path (EFI/BOOT/BOOTX64.EFI)",
            Self::UefiVendorNvram => "UEFI vendor NVRAM boot entry",
            Self::UefiNetworkBoot => "UEFI network boot (PXE / HTTP)",
            Self::UefiIscsiBoot => "UEFI iSCSI SAN boot",
            Self::UefiRuntimeUnavailable => "UEFI with unavailable/stateless runtime variables",
            Self::Uefi32BitMixed => "32-bit IA32 UEFI running 64-bit Linux",
            Self::BiosHybridGptEsp => "Legacy BIOS on hybrid GPT+ESP cloud image",
            Self::BiosDisk => "Legacy PC BIOS disk boot",
            Self::ProviderDirectKernel => "Provider direct-kernel boot (no disk firmware)",
            Self::UnsupportedEnvironment => "Unsupported virtualization / container / CVM",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum ObservedLoader {
    Grub,
    Shim,
    Limine,
    SystemdBoot,
    Rushb,
    LinuxUki,
}

impl ObservedLoader {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grub => "GRUB",
            Self::Shim => "UEFI shim",
            Self::Limine => "Limine",
            Self::SystemdBoot => "systemd-boot",
            Self::Rushb => "rushb",
            Self::LinuxUki => "Linux UKI",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FallbackBinaryStatus {
    NotInspected,
    Absent,
    ValidX64,
    ValidIa32,
    InvalidOrUnreadable,
}

impl FallbackBinaryStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotInspected => "not inspected (no mounted ESP)",
            Self::Absent => "absent",
            Self::ValidX64 => "valid PE32+ x86_64 EFI app",
            Self::ValidIa32 => "valid PE32 IA32 EFI app",
            Self::InvalidOrUnreadable => "invalid or unreadable",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EspObservation {
    pub mount_point: Option<String>,
    pub filesystem: Option<String>,
    pub fallback_x64: FallbackBinaryStatus,
    pub fallback_ia32: FallbackBinaryStatus,
    pub observed_loaders: Vec<ObservedLoader>,
}

impl Default for EspObservation {
    fn default() -> Self {
        Self {
            mount_point: None,
            filesystem: None,
            fallback_x64: FallbackBinaryStatus::NotInspected,
            fallback_ia32: FallbackBinaryStatus::NotInspected,
            observed_loaders: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BootloaderAssessment {
    pub target: BootloaderTarget,
    pub level: CompatibilityLevel,
    pub strategy: &'static str,
    pub reasons: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EfiCompatibilityReport {
    pub running_mode: Option<BootMode>,
    pub virtualization_error: Option<&'static str>,
    pub efi_bitness: EfiBitness,
    pub runtime_services_disabled: bool,
    pub systab_present: bool,
    pub efivarfs: EfivarfsState,
    pub secure_boot: SecureBootState,
    pub setup_mode: SetupModeState,
    pub nvram_boot_entries_count: usize,
    pub boot_current: Option<EfiBootEntry>,
    pub boot_order_len: usize,
    pub firmware_profile: FirmwareProfile,
    pub boot_contract: SourceBootContract,
    pub partition_table: String,
    pub logical_sector_size: u32,
    pub transport: StorageTransport,
    pub esp: EspObservation,
    pub assessments: [BootloaderAssessment; 3],
}

impl EfiCompatibilityReport {
    /// Collect a complete read-only EFI and firmware compatibility report from `root`.
    pub fn probe(
        root: &Path,
        partition_table: &str,
        logical_sector_size: u32,
        transport: StorageTransport,
    ) -> Self {
        Self::probe_with_context(root, false, partition_table, logical_sector_size, transport)
    }

    /// Collect a read-only EFI and firmware compatibility report when the caller
    /// already detected a container via an external probe (e.g. `systemd-detect-virt`).
    pub fn probe_with_context(
        root: &Path,
        external_container: bool,
        partition_table: &str,
        logical_sector_size: u32,
        transport: StorageTransport,
    ) -> Self {
        let virtualization_error = if external_container {
            Some("containers cannot replace the host kernel or boot disk")
        } else {
            preflight::validate_virtualization(root).err()
        };
        let efi_dir = fs::symlink_metadata(root.join("sys/firmware/efi")).is_ok_and(|m| m.is_dir());
        let sys_firmware_dir = root.join("sys/firmware").is_dir();

        let bios_vendor = read_trimmed(root, "sys/class/dmi/id/bios_vendor");
        let bios_version = read_trimmed(root, "sys/class/dmi/id/bios_version");
        let sys_vendor = read_trimmed(root, "sys/class/dmi/id/sys_vendor");
        let product_name = read_trimmed(root, "sys/class/dmi/id/product_name");
        let cmdline = read_bounded_string(&root.join("proc/cmdline"), 65536).unwrap_or_default();

        let runtime_services_disabled = cmdline
            .split_whitespace()
            .any(|arg| matches!(arg, "efi=noruntime" | "noefi"));

        let running_mode = if virtualization_error.is_some() {
            None
        } else if efi_dir {
            Some(BootMode::Efi)
        } else if sys_firmware_dir || !bios_vendor.is_empty() || !sys_vendor.is_empty() {
            Some(BootMode::Bios)
        } else {
            // Minimal test roots or unusual sysfs trees default to BIOS unless
            // virtualization_error blocked them, matching preflight::inspect_firmware.
            Some(BootMode::Bios)
        };

        let efi_bitness = if efi_dir {
            match read_trimmed(root, "sys/firmware/efi/fw_platform_size").as_str() {
                "64" => EfiBitness::Bits64,
                "32" => EfiBitness::Bits32,
                _ => EfiBitness::Unknown,
            }
        } else {
            EfiBitness::NotApplicable
        };

        let systab_present = efi_dir && root.join("sys/firmware/efi/systab").is_file();
        let efivarfs = if efi_dir {
            probe_efivarfs(root)
        } else {
            EfivarfsState::NotApplicable
        };

        let secure_boot = if efi_dir {
            probe_secure_boot(root, efivarfs)
        } else {
            SecureBootState::NotApplicable
        };

        let setup_mode = if efi_dir {
            probe_setup_mode(root, efivarfs)
        } else {
            SetupModeState::NotApplicable
        };

        let (boot_current, boot_order_len, nvram_boot_entries_count) = if efi_dir {
            probe_nvram_boot_state(root)
        } else {
            (None, 0, 0)
        };

        let esp = probe_esp(root);

        let is_xen =
            read_trimmed(root, "sys/hypervisor/type") == "xen" || root.join("proc/xen").exists();

        let firmware_profile = classify_firmware_profile(
            efi_dir,
            virtualization_error,
            is_xen,
            &bios_vendor,
            &bios_version,
            &sys_vendor,
            &product_name,
        );

        let boot_contract = classify_boot_contract(
            virtualization_error,
            efi_dir,
            efi_bitness,
            runtime_services_disabled,
            efivarfs,
            boot_current.as_ref(),
            nvram_boot_entries_count,
            firmware_profile,
            partition_table,
            &esp,
        );

        let mut report = Self {
            running_mode,
            virtualization_error,
            efi_bitness,
            runtime_services_disabled,
            systab_present,
            efivarfs,
            secure_boot,
            setup_mode,
            nvram_boot_entries_count,
            boot_current,
            boot_order_len,
            firmware_profile,
            boot_contract,
            partition_table: partition_table.to_owned(),
            logical_sector_size,
            transport,
            esp,
            assessments: [
                BootloaderAssessment {
                    target: BootloaderTarget::Grub,
                    level: CompatibilityLevel::Unsupported,
                    strategy: "",
                    reasons: Vec::new(),
                },
                BootloaderAssessment {
                    target: BootloaderTarget::Limine,
                    level: CompatibilityLevel::Unsupported,
                    strategy: "",
                    reasons: Vec::new(),
                },
                BootloaderAssessment {
                    target: BootloaderTarget::Rushb,
                    level: CompatibilityLevel::Unsupported,
                    strategy: "",
                    reasons: Vec::new(),
                },
            ],
        };
        report.assessments = [
            assess_grub(&report),
            assess_limine(&report),
            assess_rushb(&report),
        ];
        report
    }

    /// Synthesize a report directly from typed facts (used by callers and tests
    /// that construct `BootFacts` without a mounted host root).
    pub fn from_synthetic_facts(
        firmware: BootMode,
        bios_vendor: &str,
        bios_version: &str,
        logical_sector_size: u32,
        transport: StorageTransport,
        partition_table: &str,
    ) -> Self {
        let efi_dir = firmware == BootMode::Efi;
        let firmware_profile =
            classify_firmware_profile(efi_dir, None, false, bios_vendor, bios_version, "", "");
        let boot_contract = if efi_dir {
            SourceBootContract::UefiRemovableFallback
        } else {
            SourceBootContract::BiosDisk
        };
        let mut report = Self {
            running_mode: Some(firmware),
            virtualization_error: None,
            efi_bitness: if efi_dir {
                EfiBitness::Bits64
            } else {
                EfiBitness::NotApplicable
            },
            runtime_services_disabled: false,
            systab_present: efi_dir,
            efivarfs: if efi_dir {
                EfivarfsState::ReadWrite
            } else {
                EfivarfsState::NotApplicable
            },
            secure_boot: if efi_dir {
                SecureBootState::Disabled
            } else {
                SecureBootState::NotApplicable
            },
            setup_mode: if efi_dir {
                SetupModeState::UserMode
            } else {
                SetupModeState::NotApplicable
            },
            nvram_boot_entries_count: 0,
            boot_current: None,
            boot_order_len: 0,
            firmware_profile,
            boot_contract,
            partition_table: partition_table.to_owned(),
            logical_sector_size,
            transport,
            esp: EspObservation::default(),
            assessments: [
                BootloaderAssessment {
                    target: BootloaderTarget::Grub,
                    level: CompatibilityLevel::Supported,
                    strategy: "",
                    reasons: Vec::new(),
                },
                BootloaderAssessment {
                    target: BootloaderTarget::Limine,
                    level: CompatibilityLevel::Supported,
                    strategy: "",
                    reasons: Vec::new(),
                },
                BootloaderAssessment {
                    target: BootloaderTarget::Rushb,
                    level: CompatibilityLevel::Supported,
                    strategy: "",
                    reasons: Vec::new(),
                },
            ],
        };
        report.assessments = [
            assess_grub(&report),
            assess_limine(&report),
            assess_rushb(&report),
        ];
        report
    }

    pub fn assessment(&self, target: BootloaderTarget) -> &BootloaderAssessment {
        match target {
            BootloaderTarget::Grub => &self.assessments[0],
            BootloaderTarget::Limine => &self.assessments[1],
            BootloaderTarget::Rushb => &self.assessments[2],
        }
    }

    /// Render a privacy-safe diagnostic summary suitable for TUI and CLI reports.
    pub fn render_summary(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!(
            "Firmware profile: {}\nSource boot contract: {}\n",
            self.firmware_profile.as_str(),
            self.boot_contract.as_str(),
        ));
        if self.running_mode == Some(BootMode::Efi) || self.efi_bitness != EfiBitness::NotApplicable
        {
            out.push_str(&format!(
                "EFI bitness: {}; Secure Boot: {}; Setup Mode: {}\n",
                self.efi_bitness.as_str(),
                self.secure_boot.as_str(),
                self.setup_mode.as_str(),
            ));
            out.push_str(&format!(
                "efivarfs: {}; runtime services disabled: {}; NVRAM BootOrder entries: {} (total BootXXXX: {})\n",
                self.efivarfs.as_str(),
                if self.runtime_services_disabled {
                    "yes"
                } else {
                    "no"
                },
                self.boot_order_len,
                self.nvram_boot_entries_count,
            ));
            if let Some(current) = &self.boot_current {
                let path = current
                    .file_path
                    .as_deref()
                    .unwrap_or("(firmware device fallback)");
                out.push_str(&format!(
                    "BootCurrent: Boot{:04X} ({}) [{}]; path: {}\n",
                    current.boot_num,
                    if current.description.is_empty() {
                        "unnamed"
                    } else {
                        &current.description
                    },
                    current.device_kind.as_str(),
                    path,
                ));
            }
        }
        if let Some(mount) = &self.esp.mount_point {
            let loaders = if self.esp.observed_loaders.is_empty() {
                "none identified".to_owned()
            } else {
                self.esp
                    .observed_loaders
                    .iter()
                    .map(|l| l.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            out.push_str(&format!(
                "Source ESP ({mount}, {}): BOOTX64.EFI={}; observed files: {loaders}\n",
                self.esp.filesystem.as_deref().unwrap_or("unknown"),
                self.esp.fallback_x64.as_str(),
            ));
        }
        out.push_str("Bootloader compatibility:\n");
        for item in &self.assessments {
            out.push_str(&format!(
                "  - {}: {} ({})\n",
                item.target.as_str(),
                item.level.as_str(),
                item.strategy,
            ));
            for reason in &item.reasons {
                out.push_str(&format!("      * {reason}\n"));
            }
        }
        out
    }
}

fn read_bounded_bytes(path: &Path, max_bytes: usize) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut buf = Vec::new();
    fs::File::open(path)
        .ok()?
        .take((max_bytes + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() <= max_bytes).then_some(buf)
}

fn read_bounded_string(path: &Path, max_bytes: usize) -> Option<String> {
    let bytes = read_bounded_bytes(path, max_bytes)?;
    String::from_utf8(bytes).ok()
}

fn read_trimmed(root: &Path, rel: &str) -> String {
    read_bounded_string(&root.join(rel), 4096)
        .map(|s| sanitize_line(&s))
        .unwrap_or_default()
}

fn sanitize_line(value: &str) -> String {
    value
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn probe_efivarfs(root: &Path) -> EfivarfsState {
    let Ok(mounts) = fs::read_to_string(root.join("proc/self/mountinfo")) else {
        return EfivarfsState::Unmounted;
    };
    let mut found_rw = None;
    for line in mounts.lines().take(2048) {
        let Some((left, right)) = line.split_once(" - ") else {
            continue;
        };
        let left_fields: Vec<_> = left.split_whitespace().collect();
        let right_fields: Vec<_> = right.split_whitespace().collect();
        if left_fields.get(4).copied() == Some("/sys/firmware/efi/efivars")
            && right_fields.first().copied() == Some("efivarfs")
        {
            let mount_opts = left_fields.get(5).copied().unwrap_or("");
            let sb_opts = right_fields.get(2).copied().unwrap_or("");
            let is_ro =
                mount_opts.split(',').any(|o| o == "ro") || sb_opts.split(',').any(|o| o == "ro");
            found_rw = Some(!is_ro);
        }
    }
    let Some(writable) = found_rw else {
        return EfivarfsState::Unmounted;
    };
    if fs::read_dir(root.join("sys/firmware/efi/efivars")).is_err() {
        return EfivarfsState::Unreadable;
    }
    if writable {
        EfivarfsState::ReadWrite
    } else {
        EfivarfsState::ReadOnly
    }
}

fn read_efivar(root: &Path, name: &str) -> std::io::Result<Vec<u8>> {
    let path = root.join(format!("sys/firmware/efi/efivars/{name}-{GLOBAL_EFI_GUID}"));
    let mut buf = Vec::new();
    let mut file = fs::File::open(path)?;
    file.by_ref()
        .take((MAX_EFIVAR_BYTES + 1) as u64)
        .read_to_end(&mut buf)?;
    if buf.len() > MAX_EFIVAR_BYTES {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "efivar exceeds size limit",
        ));
    }
    Ok(buf)
}

fn probe_secure_boot(root: &Path, efivarfs: EfivarfsState) -> SecureBootState {
    match read_efivar(root, "SecureBoot") {
        Ok(bytes) => match bytes.as_slice() {
            [_, _, _, _, 0] => SecureBootState::Disabled,
            [_, _, _, _, 1] => SecureBootState::Enabled,
            _ => SecureBootState::Invalid,
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && efivarfs.is_readable() => {
            SecureBootState::Absent
        }
        Err(_) => SecureBootState::Unreadable,
    }
}

fn probe_setup_mode(root: &Path, efivarfs: EfivarfsState) -> SetupModeState {
    match read_efivar(root, "SetupMode") {
        Ok(bytes) => match bytes.as_slice() {
            [_, _, _, _, 0] => SetupModeState::UserMode,
            [_, _, _, _, 1] => SetupModeState::SetupMode,
            _ => SetupModeState::Unknown,
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && efivarfs.is_readable() => {
            SetupModeState::Absent
        }
        Err(_) => SetupModeState::Unknown,
    }
}

fn probe_nvram_boot_state(root: &Path) -> (Option<EfiBootEntry>, usize, usize) {
    let boot_order_len = read_efivar(root, "BootOrder")
        .ok()
        .filter(|b| b.len() >= 4 && (b.len() - 4).is_multiple_of(2))
        .map(|b| (b.len() - 4) / 2)
        .unwrap_or(0);

    let nvram_count = fs::read_dir(root.join("sys/firmware/efi/efivars"))
        .ok()
        .map(|entries| {
            entries
                .take(1024)
                .filter_map(Result::ok)
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|name| is_boot_entry_var(name))
                .count()
        })
        .unwrap_or(0);

    let current_num =
        read_efivar(root, "BootCurrent")
            .ok()
            .and_then(|bytes| match bytes.as_slice() {
                [_, _, _, _, lo, hi] => Some(u16::from_le_bytes([*lo, *hi])),
                _ => None,
            });

    let boot_current = current_num.and_then(|num| {
        let var_name = format!("Boot{num:04X}");
        let bytes = read_efivar(root, &var_name).ok()?;
        parse_efi_load_option(num, &bytes)
    });

    (boot_current, boot_order_len, nvram_count)
}

fn is_boot_entry_var(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("Boot") else {
        return false;
    };
    let Some((hex, guid)) = rest.split_once('-') else {
        return false;
    };
    hex.len() == 4
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
        && guid.eq_ignore_ascii_case(GLOBAL_EFI_GUID)
}

/// Pure-Rust parser for Linux `efivarfs` `BootXXXX` (`4-byte attributes` + `EFI_LOAD_OPTION`).
pub fn parse_efi_load_option(boot_num: u16, raw: &[u8]) -> Option<EfiBootEntry> {
    // 4-byte efivarfs attribute header + 4-byte Attributes + 2-byte FilePathListLength + >= 2-byte NUL desc.
    if raw.len() < 12 || raw.len() > MAX_EFIVAR_BYTES {
        return None;
    }
    let body = &raw[4..];
    let attributes = u32::from_le_bytes(body[0..4].try_into().ok()?);
    let active = attributes & 1 != 0;
    let fp_len = usize::from(u16::from_le_bytes(body[4..6].try_into().ok()?));

    // Read NUL-terminated UTF-16LE description.
    let mut pos = 6usize;
    let mut units = Vec::new();
    let mut terminated = false;
    while pos + 2 <= body.len() && units.len() < 256 {
        let unit = u16::from_le_bytes([body[pos], body[pos + 1]]);
        pos += 2;
        if unit == 0 {
            terminated = true;
            break;
        }
        units.push(unit);
    }
    if !terminated {
        return None;
    }
    let description = sanitize_line(&String::from_utf16_lossy(&units));

    let fp_end = pos.checked_add(fp_len)?;
    if fp_end > body.len() {
        return None;
    }
    let fp = &body[pos..fp_end];
    let parsed_dp = parse_device_path_list(fp);

    let is_removable_fallback = match parsed_dp.file_path.as_deref() {
        Some(path) => is_efi_fallback_path(path),
        None => parsed_dp.device_kind == BootDeviceKind::LocalDisk,
    };

    Some(EfiBootEntry {
        boot_num,
        active,
        description,
        file_path: parsed_dp.file_path,
        device_kind: parsed_dp.device_kind,
        partition_format: parsed_dp.partition_format,
        partition_number: parsed_dp.partition_number,
        is_removable_fallback,
    })
}

struct ParsedDevicePath {
    file_path: Option<String>,
    device_kind: BootDeviceKind,
    partition_format: Option<u8>,
    partition_number: Option<u32>,
}

fn parse_device_path_list(bytes: &[u8]) -> ParsedDevicePath {
    let mut result = ParsedDevicePath {
        file_path: None,
        device_kind: BootDeviceKind::Unknown,
        partition_format: None,
        partition_number: None,
    };
    let mut offset = 0usize;
    let mut nodes = 0usize;
    while offset + 4 <= bytes.len() && nodes < MAX_DEVICE_PATH_NODES {
        let dp_type = bytes[offset];
        let dp_subtype = bytes[offset + 1];
        let dp_len = usize::from(u16::from_le_bytes([bytes[offset + 2], bytes[offset + 3]]));
        if dp_len < 4 || offset + dp_len > bytes.len() {
            break;
        }
        let payload = &bytes[offset + 4..offset + dp_len];
        offset += dp_len;
        nodes += 1;

        // End of Hardware Device Path (0x7F): 0xFF = Entire, 0x01 = New Instance.
        if dp_type == 0x7f && dp_subtype == 0xff {
            break;
        }
        match (dp_type, dp_subtype) {
            // Media: Hard Drive (Type 4, SubType 1, length >= 42 bytes => payload >= 38 bytes).
            (0x04, 0x01) if payload.len() >= 38 => {
                result.partition_number =
                    Some(u32::from_le_bytes(payload[0..4].try_into().unwrap()));
                result.partition_format = Some(payload[36]);
                if result.device_kind == BootDeviceKind::Unknown {
                    result.device_kind = BootDeviceKind::LocalDisk;
                }
            }
            // Media: File Path (Type 4, SubType 4).
            (0x04, 0x04) if payload.len() >= 2 => {
                let mut u16s = Vec::with_capacity(payload.len() / 2);
                for &[lo, hi] in payload.as_chunks::<2>().0 {
                    let val = u16::from_le_bytes([lo, hi]);
                    if val == 0 {
                        break;
                    }
                    u16s.push(val);
                }
                let text = sanitize_line(&String::from_utf16_lossy(&u16s));
                if !text.is_empty() {
                    result.file_path = Some(match result.file_path.take() {
                        Some(prev) => format!("{prev}{text}"),
                        None => text,
                    });
                }
            }
            // Media: PIWG Firmware File / Volume (Type 4, SubType 6 or 7).
            (0x04, 0x06 | 0x07) if result.device_kind == BootDeviceKind::Unknown => {
                result.device_kind = BootDeviceKind::FirmwareApp;
            }
            // Messaging: iSCSI (Type 3, SubType 0x13).
            (0x03, 0x13) => {
                result.device_kind = BootDeviceKind::Iscsi;
            }
            // Messaging: MAC / IPv4 / IPv6 / URI (HTTP Boot) (Type 3, SubType 0x0B/0x0C/0x0D/0x18).
            (0x03, 0x0b | 0x0c | 0x0d | 0x18) if result.device_kind != BootDeviceKind::Iscsi => {
                result.device_kind = BootDeviceKind::NetworkPxeOrHttp;
            }
            // Messaging: ATAPI (0x01), SCSI (0x02), SATA (0x12), NVMe (0x17).
            (0x03, 0x01 | 0x02 | 0x12 | 0x17) if result.device_kind == BootDeviceKind::Unknown => {
                result.device_kind = BootDeviceKind::LocalDisk;
            }
            _ => {}
        }
    }
    result
}

fn is_efi_fallback_path(path: &str) -> bool {
    let normalized = path.replace('/', "\\").to_ascii_uppercase();
    let trimmed = normalized.trim_start_matches('\\');
    matches!(
        trimmed,
        "EFI\\BOOT\\BOOTX64.EFI" | "EFI\\BOOT\\BOOTIA32.EFI"
    )
}

fn probe_esp(root: &Path) -> EspObservation {
    let mut obs = EspObservation::default();
    let Ok(mounts) = fs::read_to_string(root.join("proc/self/mountinfo")) else {
        return obs;
    };
    let candidates = ["/boot/efi", "/efi", "/boot"];
    let mut selected: Option<(String, String)> = None;
    for target in candidates {
        for line in mounts.lines().take(2048) {
            let Some((left, right)) = line.split_once(" - ") else {
                continue;
            };
            let mount_path = left.split_whitespace().nth(4);
            let fs_type = right.split_whitespace().next();
            if mount_path == Some(target)
                && matches!(fs_type, Some("vfat" | "fat" | "fat32" | "msdos"))
            {
                selected = Some((target.to_owned(), fs_type.unwrap().to_owned()));
                break;
            }
        }
        if selected.is_some() {
            break;
        }
    }
    let Some((mount_point, filesystem)) = selected else {
        return obs;
    };
    let esp_root = root.join(mount_point.trim_start_matches('/'));
    if !esp_root.is_dir() {
        return obs;
    }
    obs.mount_point = Some(mount_point);
    obs.filesystem = Some(filesystem);

    // Case-insensitive lookup for EFI/BOOT/BOOTX64.EFI & BOOTIA32.EFI (FAT is case-insensitive,
    // while test fixtures on ext4/tmpfs are case-sensitive).
    let efi_dir = find_child_ci(&esp_root, "EFI");
    let boot_dir = efi_dir.as_deref().and_then(|d| find_child_ci(d, "BOOT"));

    obs.fallback_x64 = match boot_dir
        .as_deref()
        .and_then(|d| find_child_ci(d, "BOOTX64.EFI"))
    {
        Some(path) => classify_pe_efi(&path),
        None => FallbackBinaryStatus::Absent,
    };
    obs.fallback_ia32 = match boot_dir
        .as_deref()
        .and_then(|d| find_child_ci(d, "BOOTIA32.EFI"))
    {
        Some(path) => classify_pe_efi(&path),
        None => FallbackBinaryStatus::Absent,
    };

    let mut loaders = std::collections::BTreeSet::new();
    if find_child_ci(&esp_root, "rushb")
        .and_then(|d| find_child_ci(&d, "config.toml"))
        .is_some()
    {
        loaders.insert(ObservedLoader::Rushb);
    }
    if find_child_ci(&esp_root, "limine.conf").is_some()
        || find_child_ci(&esp_root, "limine.cfg").is_some()
        || find_child_ci(&esp_root, "limine")
            .and_then(|d| {
                find_child_ci(&d, "limine.conf").or_else(|| find_child_ci(&d, "limine.cfg"))
            })
            .is_some()
    {
        loaders.insert(ObservedLoader::Limine);
    }
    if find_child_ci(&esp_root, "loader")
        .and_then(|d| find_child_ci(&d, "loader.conf"))
        .is_some()
    {
        loaders.insert(ObservedLoader::SystemdBoot);
    }
    if let Some(efi) = efi_dir {
        scan_efi_directory(&efi, &mut loaders);
    }
    obs.observed_loaders = loaders.into_iter().collect();
    obs
}

fn find_child_ci(dir: &Path, target: &str) -> Option<std::path::PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.take(MAX_SCAN_ENTRIES).flatten() {
        if let Some(name) = entry.file_name().to_str()
            && name.eq_ignore_ascii_case(target)
        {
            return Some(entry.path());
        }
    }
    None
}

fn scan_efi_directory(efi_dir: &Path, loaders: &mut std::collections::BTreeSet<ObservedLoader>) {
    let Ok(subdirs) = fs::read_dir(efi_dir) else {
        return;
    };
    for sub in subdirs.take(MAX_SCAN_ENTRIES).flatten() {
        let Ok(meta) = fs::symlink_metadata(sub.path()) else {
            continue;
        };
        if !meta.is_dir() {
            continue;
        }
        let dir_name = sub.file_name().to_string_lossy().to_ascii_lowercase();
        if dir_name == "limine" {
            loaders.insert(ObservedLoader::Limine);
        } else if dir_name == "systemd" {
            loaders.insert(ObservedLoader::SystemdBoot);
        } else if dir_name == "linux"
            && let Ok(files) = fs::read_dir(sub.path())
            && files.take(MAX_SCAN_ENTRIES).flatten().any(|f| {
                f.file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .ends_with(".efi")
            })
        {
            loaders.insert(ObservedLoader::LinuxUki);
        }
        let Ok(files) = fs::read_dir(sub.path()) else {
            continue;
        };
        for file in files.take(MAX_SCAN_ENTRIES).flatten() {
            let fname = file.file_name().to_string_lossy().to_ascii_lowercase();
            if fname.starts_with("grub") && (fname.ends_with(".efi") || fname == "grub.cfg") {
                loaders.insert(ObservedLoader::Grub);
            } else if fname.starts_with("shim") && fname.ends_with(".efi") {
                loaders.insert(ObservedLoader::Shim);
            } else if fname.starts_with("systemd-boot") && fname.ends_with(".efi") {
                loaders.insert(ObservedLoader::SystemdBoot);
            } else if fname.starts_with("limine") {
                loaders.insert(ObservedLoader::Limine);
            }
        }
    }
}

fn classify_pe_efi(path: &Path) -> FallbackBinaryStatus {
    let Some(meta) = fs::symlink_metadata(path).ok() else {
        return FallbackBinaryStatus::InvalidOrUnreadable;
    };
    if !meta.is_file() || meta.len() < 128 {
        return FallbackBinaryStatus::InvalidOrUnreadable;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return FallbackBinaryStatus::InvalidOrUnreadable;
    };
    let mut header = Vec::new();
    if file
        .by_ref()
        .take(MAX_EFI_HEADER_BYTES as u64)
        .read_to_end(&mut header)
        .is_err()
    {
        return FallbackBinaryStatus::InvalidOrUnreadable;
    }
    if rushb_core::verify_efi_application(&header, meta.len()).is_ok() {
        return FallbackBinaryStatus::ValidX64;
    }
    if is_valid_ia32_efi(&header) {
        return FallbackBinaryStatus::ValidIa32;
    }
    FallbackBinaryStatus::InvalidOrUnreadable
}

fn is_valid_ia32_efi(header: &[u8]) -> bool {
    if !header.starts_with(b"MZ") || header.len() < 0x40 {
        return false;
    }
    let pe_off = u32::from_le_bytes(header[0x3c..0x40].try_into().unwrap()) as usize;
    let Some(pe) = header.get(pe_off..) else {
        return false;
    };
    if pe_off < 64 || pe.len() < 24 + 96 {
        return false;
    }
    // PE\0\0 + IMAGE_FILE_MACHINE_I386 (0x014c) + PE32 optional magic (0x10b) + EFI Application (10).
    let opt = &pe[24..];
    pe.starts_with(b"PE\0\0\x4c\x01")
        && u16::from_le_bytes([opt[0], opt[1]]) == 0x010b
        && u16::from_le_bytes([opt[68], opt[69]]) == 10
}

fn classify_firmware_profile(
    efi_dir: bool,
    virtualization_error: Option<&'static str>,
    is_xen: bool,
    bios_vendor: &str,
    bios_version: &str,
    sys_vendor: &str,
    product_name: &str,
) -> FirmwareProfile {
    if let Some(err) = virtualization_error
        && (err.contains("Firecracker") || err.contains("Xen PV/PVH"))
    {
        return FirmwareProfile::DirectKernelMicroVm;
    }
    let all =
        format!("{bios_vendor} {bios_version} {sys_vendor} {product_name}").to_ascii_lowercase();
    if all.contains("firecracker") || all.contains("cloud-hypervisor") {
        return FirmwareProfile::DirectKernelMicroVm;
    }
    if efi_dir {
        if all.contains("amazon ec2") || all.contains("amazon.com") {
            FirmwareProfile::AwsNitroUefi
        } else if all.contains("google") {
            FirmwareProfile::GoogleComputeUefi
        } else if all.contains("hyper-v")
            || (all.contains("microsoft") && all.contains("virtual machine"))
        {
            FirmwareProfile::HyperVGen2
        } else if all.contains("vmware") {
            FirmwareProfile::VmwareEfi
        } else if is_xen {
            FirmwareProfile::XenHvmUefi
        } else if all.contains("edk ii")
            || all.contains("ovmf")
            || all.contains("tianocore")
            || all.contains("efi development kit")
            || all.contains("qemu")
        {
            FirmwareProfile::OvmfEdk2
        } else if !bios_vendor.is_empty() || !sys_vendor.is_empty() {
            FirmwareProfile::CustomOrBareMetalUefi
        } else {
            FirmwareProfile::Unknown
        }
    } else if all.contains("seabios") || all.contains("bochs") {
        FirmwareProfile::SeaBios
    } else if all.contains("hyper-v")
        || (all.contains("microsoft") && all.contains("virtual machine"))
    {
        FirmwareProfile::HyperVGen1
    } else if all.contains("vmware") {
        FirmwareProfile::VmwareBios
    } else if is_xen {
        FirmwareProfile::XenHvmBios
    } else if !bios_vendor.is_empty() || !sys_vendor.is_empty() {
        FirmwareProfile::CustomOrBareMetalBios
    } else {
        FirmwareProfile::Unknown
    }
}

#[allow(clippy::too_many_arguments)]
fn classify_boot_contract(
    virtualization_error: Option<&'static str>,
    efi_dir: bool,
    efi_bitness: EfiBitness,
    runtime_services_disabled: bool,
    efivarfs: EfivarfsState,
    boot_current: Option<&EfiBootEntry>,
    nvram_boot_entries_count: usize,
    firmware_profile: FirmwareProfile,
    partition_table: &str,
    esp: &EspObservation,
) -> SourceBootContract {
    if let Some(err) = virtualization_error {
        if err.contains("Xen PV/PVH") || err.contains("Firecracker") {
            return SourceBootContract::ProviderDirectKernel;
        }
        return SourceBootContract::UnsupportedEnvironment;
    }
    if firmware_profile == FirmwareProfile::DirectKernelMicroVm {
        return SourceBootContract::ProviderDirectKernel;
    }
    if efi_dir {
        if efi_bitness == EfiBitness::Bits32 {
            return SourceBootContract::Uefi32BitMixed;
        }
        if let Some(current) = boot_current {
            return match current.device_kind {
                BootDeviceKind::NetworkPxeOrHttp => SourceBootContract::UefiNetworkBoot,
                BootDeviceKind::Iscsi => SourceBootContract::UefiIscsiBoot,
                _ if current.is_removable_fallback => SourceBootContract::UefiRemovableFallback,
                _ if current.file_path.is_some() => SourceBootContract::UefiVendorNvram,
                _ => SourceBootContract::UefiRemovableFallback,
            };
        }
        if runtime_services_disabled || !efivarfs.is_readable() {
            return SourceBootContract::UefiRuntimeUnavailable;
        }
        if firmware_profile == FirmwareProfile::AwsNitroUefi || nvram_boot_entries_count == 0 {
            return SourceBootContract::UefiRemovableFallback;
        }
        return SourceBootContract::UefiRemovableFallback;
    }
    if partition_table.eq_ignore_ascii_case("gpt") && esp.mount_point.is_some() {
        SourceBootContract::BiosHybridGptEsp
    } else {
        SourceBootContract::BiosDisk
    }
}

fn push_common_blockers(
    report: &EfiCompatibilityReport,
    level: &mut CompatibilityLevel,
    reasons: &mut Vec<String>,
) -> bool {
    if let Some(err) = report.virtualization_error {
        *level = CompatibilityLevel::Unsupported;
        reasons.push(err.to_owned());
        return true;
    }
    if report.boot_contract == SourceBootContract::ProviderDirectKernel {
        *level = CompatibilityLevel::Unsupported;
        reasons.push(
            "Provider boots an external/direct kernel without executing a disk bootloader".into(),
        );
        return true;
    }
    if report.boot_contract == SourceBootContract::UefiNetworkBoot {
        *level = CompatibilityLevel::Unsupported;
        reasons.push(
            "Current UEFI BootCurrent is a network (PXE/HTTP) entry; local disk reinstallation will not override network boot order automatically".into(),
        );
        return true;
    }
    false
}

fn raise_level(current: &mut CompatibilityLevel, next: CompatibilityLevel) {
    match (*current, next) {
        (CompatibilityLevel::Unsupported, _) => {}
        (_, CompatibilityLevel::Unsupported) => *current = CompatibilityLevel::Unsupported,
        (CompatibilityLevel::Supported, CompatibilityLevel::Warning) => {
            *current = CompatibilityLevel::Warning;
        }
        _ => {}
    }
}

fn assess_grub(report: &EfiCompatibilityReport) -> BootloaderAssessment {
    let mut level = CompatibilityLevel::Supported;
    let mut reasons = Vec::new();
    if push_common_blockers(report, &mut level, &mut reasons) {
        return BootloaderAssessment {
            target: BootloaderTarget::Grub,
            level,
            strategy: "unsupported on this host boot contract",
            reasons,
        };
    }
    match report.running_mode {
        Some(BootMode::Efi) => {
            let mut strategy = if report.efivarfs.is_writable()
                && report.firmware_profile != FirmwareProfile::AwsNitroUefi
            {
                "grub-efi-amd64 with NVRAM registration plus --removable fallback"
            } else {
                "grub-efi-amd64 --removable --no-nvram (EFI/BOOT/BOOTX64.EFI)"
            };
            match report.efi_bitness {
                EfiBitness::Bits32 => {
                    raise_level(&mut level, CompatibilityLevel::Warning);
                    strategy = "grub-efi-ia32 --removable (EFI/BOOT/BOOTIA32.EFI)";
                    reasons.push(
                        "32-bit IA32 UEFI firmware requires grub-efi-ia32 instead of x86_64 EFI"
                            .into(),
                    );
                }
                EfiBitness::Unknown => {
                    raise_level(&mut level, CompatibilityLevel::Warning);
                    reasons.push("EFI firmware bitness could not be established from sysfs".into());
                }
                _ => {}
            }
            match report.secure_boot {
                SecureBootState::Enabled => {
                    raise_level(&mut level, CompatibilityLevel::Warning);
                    strategy = "signed shimx64.efi + signed GRUB + signed distro kernel";
                    reasons.push(
                        "Secure Boot is enabled; GRUB requires a distributor-signed shim and signed kernel chain"
                            .into(),
                    );
                }
                SecureBootState::Unreadable | SecureBootState::Invalid => {
                    raise_level(&mut level, CompatibilityLevel::Warning);
                    reasons.push(
                        "Secure Boot state is unreadable; prefer signed shim or verify efivarfs before relying on unsigned GRUB"
                            .into(),
                    );
                }
                _ => {}
            }
            if report.boot_contract == SourceBootContract::UefiIscsiBoot {
                raise_level(&mut level, CompatibilityLevel::Warning);
                reasons.push(
                    "Current UEFI BootCurrent is iSCSI; ensure target initramfs includes iSCSI boot support"
                        .into(),
                );
            }
            if report.runtime_services_disabled || !report.efivarfs.is_writable() {
                reasons.push(
                    "NVRAM is read-only or unavailable; use --removable --no-nvram to populate EFI/BOOT/BOOTX64.EFI"
                        .into(),
                );
            }
            if report.partition_table.eq_ignore_ascii_case("dos") {
                raise_level(&mut level, CompatibilityLevel::Warning);
                reasons.push(
                    "Source disk uses MBR under UEFI; reinstall should initialize a GPT ESP".into(),
                );
            }
            BootloaderAssessment {
                target: BootloaderTarget::Grub,
                level,
                strategy,
                reasons,
            }
        }
        Some(BootMode::Bios) => {
            if report.logical_sector_size != 512 {
                return BootloaderAssessment {
                    target: BootloaderTarget::Grub,
                    level: CompatibilityLevel::Unsupported,
                    strategy: "BIOS requires 512-byte logical sectors",
                    reasons: vec![
                        "BIOS boot on 4Kn disks is unsupported; switch VPS firmware to UEFI".into(),
                    ],
                };
            }
            if report.boot_contract == SourceBootContract::BiosHybridGptEsp {
                reasons.push(
                    "Source disk has an ESP, but firmware booted in Legacy BIOS mode; keep grub-pc BIOS installation"
                        .into(),
                );
            }
            if matches!(
                report.transport,
                StorageTransport::Nvme
                    | StorageTransport::Pvscsi
                    | StorageTransport::VirtioScsi
                    | StorageTransport::Unknown
            ) {
                raise_level(&mut level, CompatibilityLevel::Warning);
                reasons.push(format!(
                    "BIOS firmware boot from {} controller depends on provider option ROM support",
                    report.transport.as_str()
                ));
            }
            BootloaderAssessment {
                target: BootloaderTarget::Grub,
                level,
                strategy: "grub-pc (MBR gap or GPT bios_grub partition)",
                reasons,
            }
        }
        None => BootloaderAssessment {
            target: BootloaderTarget::Grub,
            level: CompatibilityLevel::Unsupported,
            strategy: "firmware mode unknown",
            reasons: vec!["Cannot establish firmware boot mode".into()],
        },
    }
}

fn assess_limine(report: &EfiCompatibilityReport) -> BootloaderAssessment {
    let mut level = CompatibilityLevel::Supported;
    let mut reasons = Vec::new();
    if push_common_blockers(report, &mut level, &mut reasons) {
        return BootloaderAssessment {
            target: BootloaderTarget::Limine,
            level,
            strategy: "unsupported on this host boot contract",
            reasons,
        };
    }
    match report.running_mode {
        Some(BootMode::Efi) => {
            let mut strategy = "Limine UEFI fallback (EFI/BOOT/BOOTX64.EFI)";
            match report.efi_bitness {
                EfiBitness::Bits32 => {
                    raise_level(&mut level, CompatibilityLevel::Warning);
                    strategy = "Limine IA32 UEFI fallback (EFI/BOOT/BOOTIA32.EFI)";
                    reasons.push(
                        "32-bit IA32 UEFI firmware requires BOOTIA32.EFI instead of BOOTX64.EFI"
                            .into(),
                    );
                }
                EfiBitness::Unknown => {
                    raise_level(&mut level, CompatibilityLevel::Unsupported);
                    reasons.push("Cannot establish EFI firmware bitness".into());
                }
                _ => {}
            }
            match report.secure_boot {
                SecureBootState::Enabled => {
                    raise_level(&mut level, CompatibilityLevel::Unsupported);
                    reasons.push(
                        "Secure Boot is enabled; upstream Limine is unsigned and requires disabling Secure Boot or custom key enrollment"
                            .into(),
                    );
                }
                SecureBootState::Unreadable | SecureBootState::Invalid => {
                    raise_level(&mut level, CompatibilityLevel::Unsupported);
                    reasons.push(
                        "Cannot confirm Secure Boot is disabled; mount efivarfs or disable Secure Boot before installing unsigned Limine"
                            .into(),
                    );
                }
                _ => {}
            }
            if report.boot_contract == SourceBootContract::UefiVendorNvram {
                raise_level(&mut level, CompatibilityLevel::Warning);
                reasons.push(
                    "Current host booted via a vendor NVRAM entry; after wiping the ESP, verify firmware falls back to EFI/BOOT/BOOTX64.EFI or register a Limine NVRAM entry"
                        .into(),
                );
            }
            if report.boot_contract == SourceBootContract::UefiIscsiBoot {
                raise_level(&mut level, CompatibilityLevel::Warning);
                reasons.push(
                    "Current UEFI BootCurrent is iSCSI; verify Limine and target initramfs support the iSCSI boot volume"
                        .into(),
                );
            }
            if report.partition_table.eq_ignore_ascii_case("dos") {
                raise_level(&mut level, CompatibilityLevel::Warning);
                reasons.push(
                    "Source disk uses MBR under UEFI; reinstall should create a GPT FAT32 ESP"
                        .into(),
                );
            }
            BootloaderAssessment {
                target: BootloaderTarget::Limine,
                level,
                strategy,
                reasons,
            }
        }
        Some(BootMode::Bios) => {
            if report.logical_sector_size != 512 {
                return BootloaderAssessment {
                    target: BootloaderTarget::Limine,
                    level: CompatibilityLevel::Unsupported,
                    strategy: "BIOS requires 512-byte logical sectors",
                    reasons: vec![
                        "BIOS boot on 4Kn disks is unsupported; switch VPS firmware to UEFI".into(),
                    ],
                };
            }
            if report.boot_contract == SourceBootContract::BiosHybridGptEsp {
                reasons.push(
                    "Source disk has an ESP, but firmware booted in Legacy BIOS mode; install Limine BIOS stage"
                        .into(),
                );
            }
            if matches!(
                report.transport,
                StorageTransport::Nvme
                    | StorageTransport::Pvscsi
                    | StorageTransport::VirtioScsi
                    | StorageTransport::Unknown
            ) {
                raise_level(&mut level, CompatibilityLevel::Warning);
                reasons.push(format!(
                    "BIOS firmware boot from {} controller depends on provider option ROM support",
                    report.transport.as_str()
                ));
            }
            BootloaderAssessment {
                target: BootloaderTarget::Limine,
                level,
                strategy: "Limine BIOS (limine bios-install + limine-bios.sys)",
                reasons,
            }
        }
        None => BootloaderAssessment {
            target: BootloaderTarget::Limine,
            level: CompatibilityLevel::Unsupported,
            strategy: "firmware mode unknown",
            reasons: vec!["Cannot establish firmware boot mode".into()],
        },
    }
}

fn assess_rushb(report: &EfiCompatibilityReport) -> BootloaderAssessment {
    let mut level = CompatibilityLevel::Supported;
    let mut reasons = Vec::new();
    if push_common_blockers(report, &mut level, &mut reasons) {
        return BootloaderAssessment {
            target: BootloaderTarget::Rushb,
            level,
            strategy: "unsupported on this host boot contract",
            reasons,
        };
    }
    match report.running_mode {
        Some(BootMode::Efi) => {
            match report.efi_bitness {
                EfiBitness::Bits64 => {}
                EfiBitness::Bits32 => {
                    raise_level(&mut level, CompatibilityLevel::Unsupported);
                    reasons.push(
                        "rushb-uefi is an x86_64 PE32+ application and cannot run on 32-bit IA32 UEFI"
                            .into(),
                    );
                }
                _ => {
                    raise_level(&mut level, CompatibilityLevel::Unsupported);
                    reasons.push("Cannot establish 64-bit EFI firmware bitness".into());
                }
            }
            match report.secure_boot {
                SecureBootState::Disabled | SecureBootState::Absent => {}
                SecureBootState::Enabled => {
                    raise_level(&mut level, CompatibilityLevel::Unsupported);
                    reasons.push(
                        "Secure Boot is enabled; rushb-uefi is unsigned and requires disabling Secure Boot"
                            .into(),
                    );
                }
                SecureBootState::Unreadable | SecureBootState::Invalid => {
                    raise_level(&mut level, CompatibilityLevel::Unsupported);
                    reasons.push(
                        "Cannot verify Secure Boot is disabled; expose efivarfs read-only before retrying"
                            .into(),
                    );
                }
                SecureBootState::NotApplicable => {}
            }
            if report.boot_contract == SourceBootContract::UefiVendorNvram {
                raise_level(&mut level, CompatibilityLevel::Warning);
                let extra = match report.firmware_profile {
                    FirmwareProfile::HyperVGen2
                    | FirmwareProfile::VmwareEfi
                    | FirmwareProfile::CustomOrBareMetalUefi => {
                        " On Hyper-V Gen2, VMware, or bare-metal UEFI, verify firmware falls back to EFI/BOOT/BOOTX64.EFI when the old GPT partition GUID disappears."
                    }
                    _ => "",
                };
                reasons.push(format!(
                    "Current host booted via a vendor NVRAM entry and rushb does not write NVRAM; it relies on the UEFI fallback path EFI/BOOT/BOOTX64.EFI.{extra}"
                ));
            }
            if report.boot_contract == SourceBootContract::UefiIscsiBoot {
                raise_level(&mut level, CompatibilityLevel::Warning);
                reasons.push(
                    "Current UEFI BootCurrent is iSCSI; verify firmware LoadImage/LoadFile2 and target initramfs over iSCSI"
                        .into(),
                );
            }
            if report.firmware_profile == FirmwareProfile::Unknown {
                raise_level(&mut level, CompatibilityLevel::Warning);
                reasons.push(
                    "Firmware vendor is unknown; verify x86_64 UEFI fallback path and Linux EFI stub LoadFile2 support"
                        .into(),
                );
            }
            if report.partition_table.eq_ignore_ascii_case("dos") {
                raise_level(&mut level, CompatibilityLevel::Warning);
                reasons.push(
                    "Source disk uses MBR under UEFI; installation will recreate a standard GPT FAT32 ESP"
                        .into(),
                );
            }
            BootloaderAssessment {
                target: BootloaderTarget::Rushb,
                level,
                strategy: "rushb-uefi fallback EFI/BOOT/BOOTX64.EFI (Linux EFI stub LoadFile2, no NVRAM)",
                reasons,
            }
        }
        Some(BootMode::Bios) => {
            if report.logical_sector_size != 512 {
                return BootloaderAssessment {
                    target: BootloaderTarget::Rushb,
                    level: CompatibilityLevel::Unsupported,
                    strategy: "BIOS requires 512-byte logical sectors",
                    reasons: vec![
                        "BIOS boot requires a 512-byte logical-sector disk; use UEFI for 4Kn storage"
                            .into(),
                    ],
                };
            }
            if report.boot_contract == SourceBootContract::BiosHybridGptEsp {
                reasons.push(
                    "Source disk has an ESP, but firmware booted in Legacy BIOS mode; installation will use rushb-bios"
                        .into(),
                );
            }
            if matches!(
                report.transport,
                StorageTransport::Nvme | StorageTransport::Pvscsi | StorageTransport::VirtioScsi
            ) {
                raise_level(&mut level, CompatibilityLevel::Warning);
                reasons.push(
                    "Firmware boot from this storage controller has not been proven under BIOS; UEFI is recommended when available"
                        .into(),
                );
            }
            if report.transport == StorageTransport::Unknown {
                raise_level(&mut level, CompatibilityLevel::Warning);
                reasons.push(
                    "Storage transport is unknown; verify the firmware option ROM can boot the selected disk"
                        .into(),
                );
            }
            BootloaderAssessment {
                target: BootloaderTarget::Rushb,
                level,
                strategy: "rushb-bios (MBR < 2 TiB, GPT BIOS Boot partition >= 2 TiB)",
                reasons,
            }
        }
        None => BootloaderAssessment {
            target: BootloaderTarget::Rushb,
            level: CompatibilityLevel::Unsupported,
            strategy: "firmware mode unknown",
            reasons: vec!["Cannot establish firmware boot mode".into()],
        },
    }
}
