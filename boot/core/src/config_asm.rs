//! x86_64 assembly `config.toml` parser FFI and layout verification.
//! Shared between the pure-assembly UEFI loader and host unit tests.
#![cfg(target_arch = "x86_64")]

use core::arch::global_asm;
use core::mem::{offset_of, size_of};

global_asm!(include_str!("config_x86_64.S"));

#[repr(C)]
pub struct RawEntry {
    pub name: [u8; 84],
    pub version: [u8; 132],
    pub kernel: [u8; 244],
    pub initrd_count: u32,
    pub initrds: [[u8; 244]; 3],
    pub cmdline: [u8; 2048],
    pub _pad: [u8; 0x354],
}

#[repr(C)]
pub struct RawBootConfig {
    pub default_name: [u8; 84],
    pub timeout: u32,
    pub serial: u32,
    pub baudrate: u32,
    pub entry_count: u32,
    pub default_index: u32,
    pub previous_index: i32,
    pub has_consoles: u32,
    pub console_count: u32,
    pub has_rootflags: u32,
    pub has_cmdline_override: u32,
    pub _pad0: u32,
    pub root: [u8; 80],
    pub rootfstype: [u8; 16],
    pub mode: [u8; 8],
    pub rootflags: [u8; 264],
    pub consoles: [[u8; 68]; 4],
    pub cmdline: [u8; 2048],
    pub cmdline_override: [u8; 2048],
    pub _pad1: [u8; 0x0d00],
    pub entries: [RawEntry; 16],
}

const _: () = {
    assert!(size_of::<RawEntry>() == 0x1000);
    assert!(offset_of!(RawEntry, name) == 0x000);
    assert!(offset_of!(RawEntry, version) == 0x054);
    assert!(offset_of!(RawEntry, kernel) == 0x0d8);
    assert!(offset_of!(RawEntry, initrd_count) == 0x1cc);
    assert!(offset_of!(RawEntry, initrds) == 0x1d0);
    assert!(offset_of!(RawEntry, cmdline) == 0x4ac);

    assert!(size_of::<RawBootConfig>() == 0x12000);
    assert!(offset_of!(RawBootConfig, default_name) == 0x0000);
    assert!(offset_of!(RawBootConfig, timeout) == 0x0054);
    assert!(offset_of!(RawBootConfig, serial) == 0x0058);
    assert!(offset_of!(RawBootConfig, baudrate) == 0x005c);
    assert!(offset_of!(RawBootConfig, entry_count) == 0x0060);
    assert!(offset_of!(RawBootConfig, default_index) == 0x0064);
    assert!(offset_of!(RawBootConfig, previous_index) == 0x0068);
    assert!(offset_of!(RawBootConfig, has_consoles) == 0x006c);
    assert!(offset_of!(RawBootConfig, console_count) == 0x0070);
    assert!(offset_of!(RawBootConfig, has_rootflags) == 0x0074);
    assert!(offset_of!(RawBootConfig, has_cmdline_override) == 0x0078);
    assert!(offset_of!(RawBootConfig, root) == 0x0080);
    assert!(offset_of!(RawBootConfig, rootfstype) == 0x00d0);
    assert!(offset_of!(RawBootConfig, mode) == 0x00e0);
    assert!(offset_of!(RawBootConfig, rootflags) == 0x00e8);
    assert!(offset_of!(RawBootConfig, consoles) == 0x01f0);
    assert!(offset_of!(RawBootConfig, cmdline) == 0x0300);
    assert!(offset_of!(RawBootConfig, cmdline_override) == 0x0b00);
    assert!(offset_of!(RawBootConfig, entries) == 0x2000);
};

unsafe extern "sysv64" {
    pub fn rushb_parse_config(text: *const u8, len: usize, out: *mut RawBootConfig) -> u32;
    pub fn rushb_build_cmdline(
        cfg: *const RawBootConfig,
        entry_idx: u32,
        out_buf: *mut u8,
        out_cap: usize,
    ) -> i64;
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::{boxed::Box, format};

    fn cstr(buf: &[u8]) -> &str {
        let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        core::str::from_utf8(&buf[..len]).unwrap()
    }

    fn parse_asm(text: &str) -> Result<Box<RawBootConfig>, u32> {
        let mut cfg = Box::new(core::mem::MaybeUninit::<RawBootConfig>::uninit());
        let rc = unsafe { rushb_parse_config(text.as_ptr(), text.len(), cfg.as_mut_ptr()) };
        if rc == 0 {
            Ok(unsafe { cfg.assume_init() })
        } else {
            Err(rc)
        }
    }

    fn build_cmdline_asm(cfg: &RawBootConfig, idx: u32) -> Option<alloc::string::String> {
        let mut buf = [0u8; 2048];
        let len = unsafe { rushb_build_cmdline(cfg, idx, buf.as_mut_ptr(), buf.len()) };
        if len < 0 {
            None
        } else {
            Some(core::str::from_utf8(&buf[..len as usize]).unwrap().into())
        }
    }

    #[test]
    fn asm_parses_simplified_grub_style_config_toml() {
        let text = r#"
# Rushb GRUB-style configuration
default = "current"
timeout = 5
serial = true
baudrate = 115200

[linux]
root = "UUID=01234567-89ab-cdef-0123-456789abcdef"
rootfstype = "xfs"
mode = "rw"
cmdline = "quiet splash intel_iommu=on" # user kernel args

[entries.current]
version = "6.12.0"
kernel = "/rushb-1-1/kernel-0"
initrds = [
    "/rushb-1-1/microcode-0", # early microcode
    "/rushb-1-1/initrd-0",
]

[entries.previous]
version = "6.11.9"
kernel = "/rushb-1-0/kernel-0"
initrds = ['/rushb-1-0/initrd-0']
cmdline = "single"
"#;
        let cfg = parse_asm(text).expect("valid config.toml");
        assert_eq!(cfg.timeout, 5);
        assert_eq!(cfg.serial, 1);
        assert_eq!(cfg.baudrate, 115200);
        assert_eq!(cfg.entry_count, 2);
        assert_eq!(cfg.default_index, 0);
        assert_eq!(cfg.previous_index, 1);
        assert_eq!(cstr(&cfg.entries[0].name), "current");
        assert_eq!(cstr(&cfg.entries[0].version), "6.12.0");
        assert_eq!(cstr(&cfg.entries[0].kernel), "/rushb-1-1/kernel-0");
        assert_eq!(cfg.entries[0].initrd_count, 2);
        assert_eq!(cstr(&cfg.entries[0].initrds[0]), "/rushb-1-1/microcode-0");
        assert_eq!(cstr(&cfg.entries[0].initrds[1]), "/rushb-1-1/initrd-0");

        assert_eq!(
            build_cmdline_asm(&cfg, 0).as_deref(),
            Some(
                "root=UUID=01234567-89ab-cdef-0123-456789abcdef rootfstype=xfs rw console=ttyS0,115200n8 console=tty0 quiet splash intel_iommu=on"
            )
        );
        assert_eq!(
            build_cmdline_asm(&cfg, 1).as_deref(),
            Some(
                "root=UUID=01234567-89ab-cdef-0123-456789abcdef rootfstype=xfs rw console=ttyS0,115200n8 console=tty0 quiet splash intel_iommu=on single"
            )
        );
    }

    #[test]
    fn asm_supports_btrfs_defaults_override_and_legacy_boot_section() {
        let text = r#"
schema_version = 1
[boot]
default = 'rescue'
timeout_seconds = 10
serial = false
serial_baudrate = 38400

[linux]
root = "UUID=1234-abcd"
rootfstype = "btrfs"
cmdline_override = "root=/dev/nvme0n1p2 ro panic=5"

[entries.current]
kernel = "/rushb-1-1/kernel-0"
initrds = ["/rushb-1-1/initrd-0"]

[entries.rescue]
kernel = "/rushb-1-1/kernel-0"
initrds = ["/rushb-1-1/initrd-0"]
extra_cmdline = "systemd.unit=rescue.target"
"#;
        let cfg = parse_asm(text).expect("legacy + override config.toml");
        assert_eq!(cfg.timeout, 10);
        assert_eq!(cfg.serial, 0);
        assert_eq!(cfg.baudrate, 38400);
        assert_eq!(cfg.default_index, 1);
        assert_eq!(cfg.previous_index, -1);
        assert_eq!(cstr(&cfg.rootflags), "subvol=@");
        assert_eq!(
            build_cmdline_asm(&cfg, 1).as_deref(),
            Some("root=/dev/nvme0n1p2 ro panic=5 systemd.unit=rescue.target")
        );
    }

    #[test]
    fn asm_rejects_malformed_and_unsafe_configs() {
        let base = r#"
default = "current"
[linux]
root = "UUID=1234-abcd"
rootfstype = "ext4"
[entries.current]
kernel = "/rushb-1-1/kernel-0"
initrds = ["/rushb-1-1/initrd-0"]
"#;
        assert!(parse_asm(base).is_ok());
        for bad in [
            format!("schema_version = 2\n{base}"),
            base.replace("default = \"current\"", "default = \"missing\""),
            base.replace("ext4", "ntfs"),
            base.replace("/rushb-1-1/kernel-0", "/rushb-1-1/../kernel"),
            base.replace("/rushb-1-1/initrd-0", "relative/path"),
            format!("timeout = 99\n{base}"),
            format!("baudrate = 12345\n{base}"),
            format!("unknown_key = 1\n{base}"),
            base.repeat(200),
        ] {
            assert!(parse_asm(&bad).is_err(), "expected failure for: {bad}");
        }
    }
}
