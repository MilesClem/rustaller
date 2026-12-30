//! The Linux boot policy shared by the installer and firmware.
//! Users configure kernel arguments directly in `/boot/rushb/config.toml` (similar to GRUB).
#![no_std]

extern crate alloc;
use alloc::{collections::BTreeMap, format, string::String, vec::Vec};
use core::fmt;

pub const MAX_CONFIG_BYTES: usize = 32 * 1024;
pub const MAX_CMDLINE_BYTES: usize = 2047;
pub const MAX_BOOT_PAYLOAD_BYTES: u32 = 512 * 1024 * 1024;
pub const MAX_INITRD_PAYLOADS: usize = 3;
pub const BOOT_MENU_KEYS: &[u8] = b"123456789abcdefg";
pub const CONFIG_PATH: &str = "/rushb/config.toml";
pub const RECOVERY_CONFIG_PATH: &str = "/rushb/config.toml.previous";

#[derive(Debug, PartialEq, Eq)]
pub struct Error(&'static str);
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl core::error::Error for Error {}
impl Error {
    pub const fn message(&self) -> &'static str {
        self.0
    }
}

pub fn boot_payload_size(size: u64) -> Result<u32, Error> {
    if !(1..=u64::from(MAX_BOOT_PAYLOAD_BYTES)).contains(&size) {
        return Err(Error("boot payload must be between 1 byte and 512 MiB"));
    }
    Ok(size as u32)
}

/// Linux consumes the ordered initrd components as one byte stream. Align
/// each new component to a four-byte CPIO boundary and leave the end unpadded.
#[derive(Default)]
pub struct InitrdLayout {
    size: u32,
}

impl InitrdLayout {
    pub fn append(&mut self, size: u64) -> Result<core::ops::Range<u32>, Error> {
        let size = boot_payload_size(size)?;
        let start = self
            .size
            .checked_next_multiple_of(4)
            .ok_or(Error("initrd alignment overflow"))?;
        let end = start
            .checked_add(size)
            .filter(|end| *end <= MAX_BOOT_PAYLOAD_BYTES)
            .ok_or(Error(
                "aggregate initrd including alignment exceeds 512 MiB",
            ))?;
        self.size = end;
        Ok(start..end)
    }

    pub fn size(&self) -> u32 {
        self.size
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub version: Option<String>,
    pub kernel: String,
    /// Ordered Linux external initrd stream: early microcode first, main initramfs last.
    pub initrds: Vec<String>,
    /// Entry-only arguments appended after the shared Linux command line.
    pub extra_cmdline: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Boot {
    pub default: String,
    pub timeout_seconds: u8,
    pub serial: bool,
    pub serial_baudrate: u32,
}
impl Default for Boot {
    fn default() -> Self {
        Self {
            default: "current".into(),
            timeout_seconds: 3,
            serial: true,
            serial_baudrate: 115200,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Linux {
    pub root: String,
    pub rootfstype: String,
    pub rootflags: Option<String>,
    pub mode: String,
    pub consoles: Vec<String>,
    pub extra_cmdline: String,
    pub cmdline_override: Option<String>,
}

fn default_consoles() -> Vec<String> {
    alloc::vec!["ttyS0,115200n8".into(), "tty0".into()]
}

#[derive(Debug)]
pub struct Config {
    pub boot: Boot,
    pub linux: Linux,
    pub entries: Vec<Entry>,
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn syntax_err() -> Error {
        Error("invalid config.toml syntax, field or type")
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_hws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
    }

    fn skip_ws_and_comments(&mut self) {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => self.pos += 1,
                Some(b'#') => {
                    while let Some(b) = self.peek() {
                        self.pos += 1;
                        if b == b'\n' {
                            break;
                        }
                    }
                }
                _ => break,
            }
        }
    }

    fn expect_eol(&mut self) -> Result<(), Error> {
        self.skip_hws();
        if self.peek() == Some(b'#') {
            while let Some(b) = self.peek() {
                self.pos += 1;
                if b == b'\n' {
                    return Ok(());
                }
            }
            return Ok(());
        }
        match self.peek() {
            None => Ok(()),
            Some(b'\n') => {
                self.pos += 1;
                Ok(())
            }
            Some(b'\r') => {
                self.pos += 1;
                if self.peek() == Some(b'\n') {
                    self.pos += 1;
                }
                Ok(())
            }
            Some(_) => Err(Self::syntax_err()),
        }
    }

    fn parse_bare_key(&mut self) -> Result<&'a str, Error> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if b.is_ascii_alphanumeric() || b == b'_' || b == b'-' {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(Self::syntax_err());
        }
        core::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| Self::syntax_err())
    }

    fn parse_string(&mut self) -> Result<String, Error> {
        let quote = self.peek().ok_or_else(Self::syntax_err)?;
        if quote != b'"' && quote != b'\'' {
            return Err(Self::syntax_err());
        }
        self.pos += 1;
        let mut out = String::new();
        while let Some(b) = self.peek() {
            self.pos += 1;
            if b == quote {
                return Ok(out);
            }
            if b == b'\n' || b == b'\r' {
                return Err(Self::syntax_err());
            }
            if quote == b'"' && b == b'\\' {
                let esc = self.peek().ok_or_else(Self::syntax_err)?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    _ => return Err(Self::syntax_err()),
                }
            } else if b.is_ascii() {
                out.push(char::from(b));
            } else {
                return Err(Self::syntax_err());
            }
        }
        Err(Self::syntax_err())
    }

    fn parse_u32(&mut self) -> Result<u32, Error> {
        let start = self.pos;
        let mut value: u32 = 0;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                self.pos += 1;
                value = value
                    .checked_mul(10)
                    .and_then(|v| v.checked_add(u32::from(b - b'0')))
                    .ok_or_else(Self::syntax_err)?;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(Self::syntax_err());
        }
        Ok(value)
    }

    fn parse_bool(&mut self) -> Result<bool, Error> {
        let rest = &self.bytes[self.pos..];
        if rest.starts_with(b"true") {
            self.pos += 4;
            Ok(true)
        } else if rest.starts_with(b"false") {
            self.pos += 5;
            Ok(false)
        } else {
            Err(Self::syntax_err())
        }
    }

    fn parse_string_array(&mut self) -> Result<Vec<String>, Error> {
        if self.peek() != Some(b'[') {
            return Err(Self::syntax_err());
        }
        self.pos += 1;
        let mut items = Vec::new();
        loop {
            self.skip_ws_and_comments();
            if self.peek() == Some(b']') {
                self.pos += 1;
                return Ok(items);
            }
            items.push(self.parse_string()?);
            self.skip_ws_and_comments();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(items);
                }
                _ => return Err(Self::syntax_err()),
            }
        }
    }
}

#[derive(Default)]
struct RawEntryFields {
    version: Option<String>,
    kernel: Option<String>,
    initrds: Option<Vec<String>>,
    extra_cmdline: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Top,
    Boot,
    Linux,
    Entry,
}

fn set_once<T>(slot: &mut Option<T>, value: T) -> Result<(), Error> {
    if slot.is_some() {
        return Err(Parser::syntax_err());
    }
    *slot = Some(value);
    Ok(())
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, Error> {
        if text.len() > MAX_CONFIG_BYTES {
            return Err(Error("config.toml exceeds 32 KiB"));
        }
        let mut parser = Parser::new(text);
        let mut section = Section::Top;
        let mut seen_boot = false;
        let mut seen_linux = false;

        let mut schema_version: Option<u32> = None;
        let mut top_default: Option<String> = None;
        let mut top_timeout: Option<u32> = None;
        let mut top_serial: Option<bool> = None;
        let mut top_baudrate: Option<u32> = None;

        let mut boot_default: Option<String> = None;
        let mut boot_timeout: Option<u32> = None;
        let mut boot_serial: Option<bool> = None;
        let mut boot_baudrate: Option<u32> = None;

        let mut root: Option<String> = None;
        let mut rootfstype: Option<String> = None;
        let mut rootflags: Option<String> = None;
        let mut mode: Option<String> = None;
        let mut consoles: Option<Vec<String>> = None;
        let mut extra_cmdline: Option<String> = None;
        let mut cmdline_override: Option<String> = None;

        let mut entry_map: BTreeMap<String, RawEntryFields> = BTreeMap::new();
        let mut current_entry: Option<String> = None;

        loop {
            parser.skip_ws_and_comments();
            let Some(ch) = parser.peek() else {
                break;
            };
            if ch == b'[' {
                parser.pos += 1;
                let start = parser.pos;
                while let Some(b) = parser.peek() {
                    if b == b']' || b == b'\n' || b == b'\r' {
                        break;
                    }
                    parser.pos += 1;
                }
                if parser.peek() != Some(b']') {
                    return Err(Parser::syntax_err());
                }
                let header = core::str::from_utf8(&parser.bytes[start..parser.pos])
                    .map_err(|_| Parser::syntax_err())?
                    .trim();
                parser.pos += 1;
                parser.expect_eol()?;
                if header == "boot" {
                    if seen_boot {
                        return Err(Parser::syntax_err());
                    }
                    seen_boot = true;
                    section = Section::Boot;
                    current_entry = None;
                } else if header == "linux" {
                    if seen_linux {
                        return Err(Parser::syntax_err());
                    }
                    seen_linux = true;
                    section = Section::Linux;
                    current_entry = None;
                } else if let Some(name) = header.strip_prefix("entries.") {
                    if name.is_empty()
                        || !name
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                        || entry_map.contains_key(name)
                    {
                        return Err(Parser::syntax_err());
                    }
                    let owned = String::from(name);
                    entry_map.insert(owned.clone(), RawEntryFields::default());
                    current_entry = Some(owned);
                    section = Section::Entry;
                } else {
                    return Err(Parser::syntax_err());
                }
                continue;
            }

            let key = parser.parse_bare_key()?;
            parser.skip_hws();
            if parser.peek() != Some(b'=') {
                return Err(Parser::syntax_err());
            }
            parser.pos += 1;
            parser.skip_hws();

            match section {
                Section::Top => match key {
                    "schema_version" => set_once(&mut schema_version, parser.parse_u32()?)?,
                    "default" => set_once(&mut top_default, parser.parse_string()?)?,
                    "timeout" => set_once(&mut top_timeout, parser.parse_u32()?)?,
                    "serial" => set_once(&mut top_serial, parser.parse_bool()?)?,
                    "baudrate" => set_once(&mut top_baudrate, parser.parse_u32()?)?,
                    _ => return Err(Parser::syntax_err()),
                },
                Section::Boot => match key {
                    "default" => set_once(&mut boot_default, parser.parse_string()?)?,
                    "timeout" | "timeout_seconds" => {
                        set_once(&mut boot_timeout, parser.parse_u32()?)?
                    }
                    "serial" => set_once(&mut boot_serial, parser.parse_bool()?)?,
                    "baudrate" | "serial_baudrate" => {
                        set_once(&mut boot_baudrate, parser.parse_u32()?)?
                    }
                    _ => return Err(Parser::syntax_err()),
                },
                Section::Linux => match key {
                    "root" => set_once(&mut root, parser.parse_string()?)?,
                    "rootfstype" => set_once(&mut rootfstype, parser.parse_string()?)?,
                    "rootflags" => set_once(&mut rootflags, parser.parse_string()?)?,
                    "mode" => set_once(&mut mode, parser.parse_string()?)?,
                    "consoles" => set_once(&mut consoles, parser.parse_string_array()?)?,
                    "cmdline" | "extra_cmdline" => {
                        set_once(&mut extra_cmdline, parser.parse_string()?)?
                    }
                    "cmdline_override" => set_once(&mut cmdline_override, parser.parse_string()?)?,
                    _ => return Err(Parser::syntax_err()),
                },
                Section::Entry => {
                    let name = current_entry.as_deref().ok_or_else(Parser::syntax_err)?;
                    let fields = entry_map.get_mut(name).ok_or_else(Parser::syntax_err)?;
                    match key {
                        "version" => set_once(&mut fields.version, parser.parse_string()?)?,
                        "kernel" => set_once(&mut fields.kernel, parser.parse_string()?)?,
                        "initrds" => set_once(&mut fields.initrds, parser.parse_string_array()?)?,
                        "cmdline" | "extra_cmdline" => {
                            set_once(&mut fields.extra_cmdline, parser.parse_string()?)?
                        }
                        _ => return Err(Parser::syntax_err()),
                    }
                }
            }
            parser.expect_eol()?;
        }

        if schema_version.is_some_and(|v| v != 1) {
            return Err(Error("unsupported config.toml schema_version"));
        }
        let mut boot = Boot::default();
        if let Some(v) = top_default.or(boot_default) {
            boot.default = v;
        }
        if let Some(v) = top_timeout.or(boot_timeout) {
            boot.timeout_seconds =
                u8::try_from(v).map_err(|_| Error("invalid boot timeout or serial baudrate"))?;
        }
        if let Some(v) = top_serial.or(boot_serial) {
            boot.serial = v;
        }
        if let Some(v) = top_baudrate.or(boot_baudrate) {
            boot.serial_baudrate = v;
        }
        if boot.timeout_seconds > 60
            || !matches!(boot.serial_baudrate, 9600 | 19200 | 38400 | 57600 | 115200)
        {
            return Err(Error("invalid boot timeout or serial baudrate"));
        }

        let linux = Linux {
            root: root.ok_or_else(Parser::syntax_err)?,
            rootfstype: rootfstype.ok_or_else(Parser::syntax_err)?,
            rootflags,
            mode: mode.unwrap_or_else(|| "rw".into()),
            consoles: consoles.unwrap_or_else(default_consoles),
            extra_cmdline: extra_cmdline.unwrap_or_default(),
            cmdline_override,
        };

        let mut entries = Vec::with_capacity(entry_map.len());
        for (name, fields) in entry_map {
            entries.push(Entry {
                name,
                version: fields.version,
                kernel: fields.kernel.ok_or_else(Parser::syntax_err)?,
                initrds: fields.initrds.ok_or_else(Parser::syntax_err)?,
                extra_cmdline: fields.extra_cmdline,
            });
        }

        let config = Self {
            boot,
            linux,
            entries,
        };
        validate_entries(&config.entries)?;
        if config.entry(&config.boot.default).is_none() {
            return Err(Error("configured default boot entry is absent"));
        }
        config.cmdline()?;
        for entry in &config.entries {
            config.cmdline_for_entry(entry)?;
        }
        Ok(config)
    }

    pub fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    pub fn default_entry(&self) -> &Entry {
        self.entry(&self.boot.default)
            .expect("default entry validated on parse")
    }

    /// Only one older generation is eligible after a recoverable load error.
    /// Do not retry a manually selected previous entry or identical payloads.
    pub fn fallback_entry(&self, selected: &Entry) -> Option<&Entry> {
        self.entry("previous").filter(|previous| {
            selected.name != "previous"
                && (previous.kernel != selected.kernel || previous.initrds != selected.initrds)
        })
    }

    pub fn cmdline_for_entry(&self, entry: &Entry) -> Result<String, Error> {
        let mut args = self.cmdline()?;
        if let Some(extra) = &entry.extra_cmdline {
            if !valid_cmdline(extra) || extra.trim().is_empty() {
                return Err(Error("invalid entry command line"));
            }
            for token in extra.split_ascii_whitespace() {
                let key = token.split('=').next().unwrap_or("").trim_matches('"');
                if matches!(
                    key,
                    "root" | "rootfstype" | "rootflags" | "ro" | "rw" | "console" | "initrd"
                ) {
                    return Err(Error(
                        "entry command line cannot override managed arguments",
                    ));
                }
            }
            args.push(' ');
            args.push_str(extra.trim());
        }
        if args.len() > MAX_CMDLINE_BYTES {
            return Err(Error("Linux command line exceeds 2047 bytes"));
        }
        Ok(args)
    }

    pub fn cmdline(&self) -> Result<String, Error> {
        let linux = &self.linux;
        let uuid = linux
            .root
            .strip_prefix("UUID=")
            .ok_or(Error("root must be UUID=..."))?;
        if uuid.is_empty()
            || uuid.len() > 64
            || !uuid.bytes().any(|c| c.is_ascii_hexdigit())
            || !uuid.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
            || !matches!(linux.rootfstype.as_str(), "ext4" | "btrfs" | "xfs")
            || !matches!(linux.mode.as_str(), "ro" | "rw")
        {
            return Err(Error("invalid root, rootfstype or mode"));
        }
        let rootflags = linux
            .rootflags
            .as_deref()
            .unwrap_or(if linux.rootfstype == "btrfs" {
                "subvol=@"
            } else {
                ""
            });
        if rootflags.len() > 256
            || !rootflags
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b",=_:@./+-".contains(&c))
        {
            return Err(Error("invalid rootflags"));
        }
        if linux.consoles.len() > 4 {
            return Err(Error("too many console arguments"));
        }
        let mut args = format!("root={} rootfstype={}", linux.root, linux.rootfstype);
        if !rootflags.is_empty() {
            args.push_str(" rootflags=");
            args.push_str(rootflags);
        }
        args.push(' ');
        args.push_str(&linux.mode);
        for (i, console) in linux.consoles.iter().enumerate() {
            let device = console.split(',').next().unwrap_or_default();
            if device.is_empty()
                || console.len() > 64
                || !console
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b',')
                || linux.consoles[..i]
                    .iter()
                    .any(|v| v.split(',').next() == Some(device))
            {
                return Err(Error("invalid or repeated Linux console"));
            }
            args.push_str(" console=");
            args.push_str(console);
        }
        // A full override must be explicit. Both paths are passed as literal ASCII
        // to the kernel; no shell quoting or expansion occurs.
        if let Some(line) = &linux.cmdline_override {
            if !valid_cmdline(line) || line.trim().is_empty() {
                return Err(Error("invalid full Linux command-line override"));
            }
            return Ok(line.clone());
        }
        if !valid_cmdline(&linux.extra_cmdline) {
            return Err(Error("invalid extra kernel command line"));
        }
        // Linux permits double quotes around parameters (including around the
        // whole token). Reject attempts to override managed keys even if quoted.
        for token in linux.extra_cmdline.split_ascii_whitespace() {
            let key = token.split('=').next().unwrap_or("").trim_matches('"');
            if matches!(
                key,
                "root" | "rootfstype" | "rootflags" | "ro" | "rw" | "console" | "initrd"
            ) {
                return Err(Error(
                    "use the corresponding Linux field or cmdline_override for managed arguments",
                ));
            }
        }
        if !linux.extra_cmdline.trim().is_empty() {
            args.push(' ');
            args.push_str(linux.extra_cmdline.trim());
        }
        if args.len() > MAX_CMDLINE_BYTES {
            return Err(Error("Linux command line exceeds 2047 bytes"));
        }
        Ok(args)
    }
}
fn valid_cmdline(value: &str) -> bool {
    value.len() <= MAX_CMDLINE_BYTES && value.bytes().all(|c| (0x20..=0x7e).contains(&c))
}

pub fn valid_boot_path(path: &str) -> bool {
    path.len() <= 240
        && path.strip_prefix('/').is_some_and(|p| {
            p.split('/').all(|part| {
                !part.is_empty()
                    && part.len() <= 128
                    && !part.ends_with('.')
                    && part
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_-.+".contains(&c))
            })
        })
}

fn validate_entries(entries: &[Entry]) -> Result<(), Error> {
    if entries.is_empty()
        || entries.len() > BOOT_MENU_KEYS.len()
        || !entries.iter().any(|e| e.name == "current")
    {
        return Err(Error(
            "require a current generation and at most 16 kernel entries",
        ));
    }
    for (index, entry) in entries.iter().enumerate() {
        if entry.name.is_empty()
            || entry.name.len() > 80
            || !entry
                .name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            || entries[..index].iter().any(|e| e.name == entry.name)
            || entry.version.as_ref().is_some_and(|v| {
                v.is_empty()
                    || v.len() > 128
                    || !v
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"_.+-".contains(&c))
            })
            || !valid_boot_path(&entry.kernel)
            || !(1..=MAX_INITRD_PAYLOADS).contains(&entry.initrds.len())
        {
            return Err(Error(
                "invalid boot entry name, kernel path or initrd count",
            ));
        }
        for (i, initrd) in entry.initrds.iter().enumerate() {
            if !valid_boot_path(initrd)
                || initrd.eq_ignore_ascii_case(&entry.kernel)
                || entry.initrds[..i]
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case(initrd))
            {
                return Err(Error("invalid or repeated initrd path"));
            }
        }
    }
    Ok(())
}

#[cfg(feature = "edit")]
mod edit;
#[cfg(feature = "edit")]
pub use edit::{
    create, replace_entries, replace_entries_for_root, replace_entries_for_root_and_default,
};

mod efi;
pub use efi::{
    BIOS_LOAD_LIMIT, BIOS_PROTECTED_BASE, KERNEL_HEADER_BYTES, KernelMode, LinuxKernel,
    verify_efi_application, verify_linux_kernel,
};

#[cfg(target_arch = "x86_64")]
pub mod config_asm;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn initrd_layout_checks_padding_and_aggregate_limit() {
        let mut stream = InitrdLayout::default();
        assert_eq!(stream.append(3).unwrap(), 0..3);
        assert!(stream.append(0).is_err());
        assert!(
            stream
                .append(u64::from(MAX_BOOT_PAYLOAD_BYTES - 3))
                .is_err()
        );
        assert_eq!(
            stream
                .append(u64::from(MAX_BOOT_PAYLOAD_BYTES - 4))
                .unwrap(),
            4..MAX_BOOT_PAYLOAD_BYTES
        );
        assert!(stream.append(1).is_err());
        assert!(InitrdLayout::default().append(u64::MAX).is_err());
    }
    const POLICY: &str = r#"default = "current"
timeout = 3
[linux]
root = "UUID=1234-abcd"
rootfstype = "btrfs"
[entries.current]
kernel = "/generation/vmlinuz"
initrds = ["/generation/early", "/generation/initramfs"]
"#;
    #[test]
    fn generated_arguments_and_explicit_override() {
        let cfg = Config::parse(POLICY).unwrap();
        assert_eq!(
            cfg.cmdline().unwrap(),
            "root=UUID=1234-abcd rootfstype=btrfs rootflags=subvol=@ rw console=ttyS0,115200n8 console=tty0"
        );
        assert_eq!(cfg.default_entry().initrds[0], "/generation/early");
        let advanced = POLICY.replace(
            "[entries.current]",
            "cmdline_override='root=/dev/test ro panic=9'\n[entries.current]",
        );
        assert_eq!(
            Config::parse(&advanced).unwrap().cmdline().unwrap(),
            "root=/dev/test ro panic=9"
        );
        for extra in [
            "rw",
            "ro",
            "root=/dev/x",
            "console=tty2",
            "rootflags=x",
            "initrd=/x",
            "\"root=/dev/x\"",
        ] {
            assert!(
                Config::parse(&POLICY.replace(
                    "[entries.current]",
                    &format!("cmdline='{extra}'\n[entries.current]")
                ))
                .is_err()
            );
        }
    }
    #[test]
    fn only_a_distinct_previous_payload_is_eligible_for_one_fallback() {
        let text = format!(
            "{POLICY}\n[entries.previous]\nkernel='/older/kernel'\ninitrds=['/older/initrd']\n"
        );
        let cfg = Config::parse(&text).unwrap();
        let previous = cfg.fallback_entry(cfg.entry("current").unwrap()).unwrap();
        assert_eq!(previous.name, "previous");
        assert!(cfg.fallback_entry(previous).is_none());
        let identical = text
            .replace("/older/kernel", "/generation/vmlinuz")
            .replace(
                "initrds=['/older/initrd']",
                "initrds=['/generation/early','/generation/initramfs']",
            );
        let cfg = Config::parse(&identical).unwrap();
        assert!(cfg.fallback_entry(cfg.entry("current").unwrap()).is_none());
        assert!(
            Config::parse(POLICY)
                .unwrap()
                .fallback_entry(&Entry::default())
                .is_none()
        );
    }
    #[cfg(feature = "edit")]
    #[test]
    fn identity_refresh_retains_custom_entry_comments_default_and_explicit_override() {
        let text = POLICY
            .replace(
                "default = \"current\"",
                "default = \"rescue\" # chosen entry",
            )
            .replace(
                "[linux]",
                "[linux]\ncmdline_override='root=/dev/custom ro' # explicit override",
            )
            .replace(
                "root = \"UUID=1234-abcd\"",
                "root = \"UUID=1234-abcd\" # recorded root",
            )
            + "\n[entries.rescue] # custom menu\nkernel='/custom/kernel' # custom image\ninitrds=['/custom/initrd'] # custom stream\n";
        let cfg = Config::parse(&text).unwrap();
        let updated =
            replace_entries_for_root(&text, &cfg.entries, "UUID=abcd-5678", "xfs").unwrap();
        for comment in [
            "# chosen entry",
            "# explicit override",
            "# recorded root",
            "# custom menu",
            "# custom image",
            "# custom stream",
        ] {
            assert!(updated.contains(comment), "{comment}: {updated}");
        }
        let cfg = Config::parse(&updated).unwrap();
        assert_eq!(cfg.boot.default, "rescue");
        assert_eq!(cfg.linux.root, "UUID=abcd-5678");
        assert_eq!(cfg.linux.rootfstype, "xfs");
        assert_eq!(cfg.cmdline().unwrap(), "root=/dev/custom ro");
    }
    #[test]
    fn parser_bounds_ambiguity_and_paths() {
        for bad in [
            format!("schema_version = 2\n{POLICY}"),
            format!("schema_version = 1\nschema_version = 1\n{POLICY}"),
            POLICY.replace("default = \"current\"", "default = \"missing\""),
            POLICY.replace("timeout = 3", "timeout = 200"),
            POLICY.replace("[linux]", "unknown=4\n[linux]"),
            POLICY.replace("/generation/vmlinuz", "/generation/../kernel"),
            POLICY.replace("/generation/early", "/GENERATION/INITRAMFS"),
            POLICY.repeat(300),
        ] {
            assert!(Config::parse(&bad).is_err());
        }
    }
    #[cfg(feature = "edit")]
    #[test]
    fn publication_preserves_comments_and_user_policy() {
        let text = POLICY
            .replace("timeout = 3", "timeout = 12 # slow serial console")
            .replace("[linux]", "[linux]\ncmdline = 'panic=3' # keep");
        let mut current = Config::parse(&text).unwrap().default_entry().clone();
        current.kernel = "/new/kernel".into();
        let updated = replace_entries(&text, &[current]).unwrap();
        assert!(updated.contains("timeout = 12 # slow serial console"));
        assert!(updated.contains("cmdline = 'panic=3' # keep"));
        assert!(
            Config::parse(&updated)
                .unwrap()
                .cmdline()
                .unwrap()
                .ends_with("panic=3")
        );
    }
}
