//! Static x86 Linux and EFI image checks shared by the issuer and both loaders.
//! Firmware still validates executable loading and allocates runtime memory.
//! On x86_64 and x86 targets the binary header checks execute in native assembly.
use crate::{Error, boot_payload_size};

pub const KERNEL_HEADER_BYTES: usize = 4096;
pub const BIOS_PROTECTED_BASE: u64 = 1024 * 1024;
pub const BIOS_LOAD_LIMIT: u64 = 0xfffff000; // Exclusive, below the 32-bit address limit.

#[derive(Clone, Copy)]
pub enum KernelMode {
    Bios,
    Efi,
}

pub struct LinuxKernel {
    pub header_end: usize,
    pub protected_offset: u32,
    pub protected_size: u32,
    pub alignment: u32,
    pub workspace: u32,
    pub preferred_address: u64,
    pub initrd_limit: u64,
}

impl LinuxKernel {
    pub fn bios_minimum_address(&self) -> u64 {
        BIOS_PROTECTED_BASE.max(self.preferred_address)
    }

    pub fn verify_bios_initrd(&self, length: u32) -> Result<(), Error> {
        if u64::from(length)
            > self
                .initrd_limit
                .min(BIOS_LOAD_LIMIT)
                .saturating_sub(BIOS_PROTECTED_BASE)
        {
            return Err(Error(
                "initrd exceeds the BIOS address range advertised by the kernel",
            ));
        }
        Ok(())
    }
}

#[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
#[repr(C)]
struct RawLinuxKernel {
    header_end: u64,
    preferred_address: u64,
    initrd_limit: u64,
    protected_offset: u32,
    protected_size: u32,
    alignment: u32,
    workspace: u32,
}

#[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
const _: () = {
    assert!(core::mem::offset_of!(RawLinuxKernel, header_end) == 0);
    assert!(core::mem::offset_of!(RawLinuxKernel, preferred_address) == 8);
    assert!(core::mem::offset_of!(RawLinuxKernel, initrd_limit) == 16);
    assert!(core::mem::offset_of!(RawLinuxKernel, protected_offset) == 24);
    assert!(core::mem::offset_of!(RawLinuxKernel, protected_size) == 28);
    assert!(core::mem::offset_of!(RawLinuxKernel, alignment) == 32);
    assert!(core::mem::offset_of!(RawLinuxKernel, workspace) == 36);
};

#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(include_str!("verify_x86_64.S"));

#[cfg(target_arch = "x86")]
core::arch::global_asm!(include_str!("verify_x86.S"));

#[cfg(target_arch = "x86_64")]
unsafe extern "sysv64" {
    fn rushb_verify_efi_version(header: *const u8, header_len: usize, image_size: u32) -> i64;
    fn rushb_verify_linux_kernel(
        header: *const u8,
        header_len: usize,
        image_size: u64,
        mode: u32,
        cmdline_bytes: usize,
        out: *mut RawLinuxKernel,
    ) -> u32;
}

#[cfg(target_arch = "x86")]
unsafe extern "C" {
    fn rushb_verify_efi_version(header: *const u8, header_len: usize, image_size: u32) -> i64;
    fn rushb_verify_linux_kernel(
        header: *const u8,
        header_len: usize,
        image_size: u64,
        mode: u32,
        cmdline_bytes: usize,
        out: *mut RawLinuxKernel,
    ) -> u32;
}

#[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
pub fn verify_linux_kernel(
    header: &[u8],
    image_size: u64,
    mode: KernelMode,
    cmdline_bytes: usize,
) -> Result<LinuxKernel, Error> {
    let mut raw = core::mem::MaybeUninit::<RawLinuxKernel>::uninit();
    let mode_id = match mode {
        KernelMode::Bios => 0u32,
        KernelMode::Efi => 1u32,
    };
    let code = unsafe {
        rushb_verify_linux_kernel(
            header.as_ptr(),
            header.len(),
            image_size,
            mode_id,
            cmdline_bytes,
            raw.as_mut_ptr(),
        )
    };
    match code {
        0 => {
            let raw = unsafe { raw.assume_init() };
            Ok(LinuxKernel {
                header_end: raw.header_end as usize,
                protected_offset: raw.protected_offset,
                protected_size: raw.protected_size,
                alignment: raw.alignment,
                workspace: raw.workspace,
                preferred_address: raw.preferred_address,
                initrd_limit: raw.initrd_limit,
            })
        }
        1 => Err(Error("boot payload must be between 1 byte and 512 MiB")),
        2 => Err(Error(
            "kernel is not a supported relocatable x86-64 bzImage",
        )),
        3 => Err(Error(
            "Linux setup header omits fields required by the loader",
        )),
        4 => Err(Error("truncated or invalid Linux protected-mode image")),
        5 => Err(Error(
            "Linux kernel payload lies outside the protected-mode image",
        )),
        6 => Err(Error("invalid Linux decompression workspace or alignment")),
        7 => Err(Error("command line exceeds the loader or kernel limit")),
        8 => Err(Error(
            "Linux decompression workspace exceeds the BIOS address range",
        )),
        9 => Err(Error(
            "kernel lacks a valid x86-64 Linux EFI stub with LoadFile2 support",
        )),
        _ => Err(Error("invalid Linux kernel header")),
    }
}

#[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
pub fn verify_efi_application(header: &[u8], size: u64) -> Result<(), Error> {
    let size = boot_payload_size(size)?;
    let status = unsafe { rushb_verify_efi_version(header.as_ptr(), header.len(), size) };
    if status < 0 {
        return Err(Error(
            "invalid x86-64 EFI application headers, sections or entry point",
        ));
    }
    Ok(())
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "x86")))]
fn word(data: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        data.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "x86")))]
fn dword(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        data.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "x86")))]
pub fn verify_linux_kernel(
    header: &[u8],
    image_size: u64,
    mode: KernelMode,
    cmdline_bytes: usize,
) -> Result<LinuxKernel, Error> {
    let image_size = boot_payload_size(image_size)?;
    if header.len() < KERNEL_HEADER_BYTES
        || image_size < KERNEL_HEADER_BYTES as u32
        || word(header, 0x1fe) != Some(0xaa55)
        || header[0x200] != 0xeb
        || header[0x201] > i8::MAX as u8
        || &header[0x202..0x206] != b"HdrS"
        || word(header, 0x206).unwrap() < 0x20c
        || header[0x211] & 1 == 0
        || header[0x234] == 0
        || word(header, 0x236).unwrap() & 1 == 0
    {
        return Err(Error(
            "kernel is not a supported relocatable x86-64 bzImage",
        ));
    }
    let header_end = 0x202 + usize::from(header[0x201]);
    if header_end < 0x264 {
        return Err(Error(
            "Linux setup header omits fields required by the loader",
        ));
    }
    let setup_sectors = match header[0x1f1] {
        0 => 4,
        n => u32::from(n),
    };
    let protected_offset = (setup_sectors + 1) * 512;
    let protected_size = dword(header, 0x1f4)
        .and_then(|n| n.checked_mul(16))
        .filter(|&n| n > 0 && n <= image_size.saturating_sub(protected_offset))
        .ok_or(Error("truncated or invalid Linux protected-mode image"))?;
    let payload_offset = dword(header, 0x248).unwrap();
    let payload_size = dword(header, 0x24c).unwrap();
    if payload_size == 0
        || payload_offset
            .checked_add(payload_size)
            .is_none_or(|end| end > protected_size)
    {
        return Err(Error(
            "Linux kernel payload lies outside the protected-mode image",
        ));
    }
    let alignment = dword(header, 0x230).unwrap();
    let workspace = dword(header, 0x260).unwrap();
    if workspace < protected_size || alignment < 4096 || !alignment.is_power_of_two() {
        return Err(Error("invalid Linux decompression workspace or alignment"));
    }
    if cmdline_bytes > crate::MAX_CMDLINE_BYTES
        || cmdline_bytes > dword(header, 0x238).unwrap() as usize
    {
        return Err(Error("command line exceeds the loader or kernel limit"));
    }
    let kernel = LinuxKernel {
        header_end,
        protected_offset,
        protected_size,
        alignment,
        workspace,
        preferred_address: u64::from_le_bytes(header[0x258..0x260].try_into().unwrap()),
        initrd_limit: u64::from(dword(header, 0x22c).unwrap()) + 1,
    };
    match mode {
        KernelMode::Bios => {
            let end = kernel
                .bios_minimum_address()
                .checked_next_multiple_of(u64::from(alignment))
                .and_then(|start| start.checked_add(u64::from(workspace)));
            if end.is_none_or(|end| end > BIOS_LOAD_LIMIT) {
                return Err(Error(
                    "Linux decompression workspace exceeds the BIOS address range",
                ));
            }
        }
        KernelMode::Efi => {
            if efi_version(header, image_size).is_none_or(|(major, minor)| {
                minor != 0 || !(matches!(major, 1 | 2) || (major >= 3 && major & 1 != 0))
            }) {
                return Err(Error(
                    "kernel lacks a valid x86-64 Linux EFI stub with LoadFile2 support",
                ));
            }
        }
    }
    Ok(kernel)
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "x86")))]
pub fn verify_efi_application(header: &[u8], size: u64) -> Result<(), Error> {
    let size = boot_payload_size(size)?;
    efi_version(header, size).ok_or(Error(
        "invalid x86-64 EFI application headers, sections or entry point",
    ))?;
    Ok(())
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "x86")))]
fn efi_version(header: &[u8], image_size: u32) -> Option<(u16, u16)> {
    if !header.starts_with(b"MZ") {
        return None;
    }
    let offset = dword(header, 0x3c)? as usize;
    let pe = header.get(offset..)?;
    let count = usize::from(word(pe, 6)?);
    let optional_size = usize::from(word(pe, 20)?);
    if offset < 64
        || !pe.starts_with(b"PE\0\0\x64\x86")
        || !(1..=96).contains(&count)
        || word(pe, 22)? & 0x2 == 0
        || optional_size < 112
    {
        return None;
    }
    let optional = pe.get(24..24 + optional_size)?;
    let directories = usize::try_from(dword(optional, 108)?).ok()?;
    let section_offset = 24 + optional_size;
    let sections_end = section_offset + count * 40;
    let sections = pe.get(section_offset..sections_end)?;
    let image_end = dword(optional, 56)?;
    let headers_end = dword(optional, 60)?;
    let entry = dword(optional, 16)?;
    if word(optional, 0)? != 0x20b
        || word(optional, 68)? != 10
        || directories > (optional_size - 112) / 8
        || headers_end > image_size.min(image_end)
        || offset.checked_add(sections_end)? > headers_end as usize
        || entry < headers_end
        || entry >= image_end
    {
        return None;
    }
    let mut entry_in_code = false;
    for section in sections.as_chunks::<40>().0 {
        let virtual_size = dword(section, 8)?;
        let virtual_offset = dword(section, 12)?;
        let raw_size = dword(section, 16)?;
        let raw_offset = dword(section, 20)?;
        if (raw_size != 0
            && (raw_offset < headers_end || raw_offset.checked_add(raw_size)? > image_size))
            || virtual_offset.checked_add(virtual_size.max(raw_size))? > image_end
        {
            return None;
        }
        if entry
            .checked_sub(virtual_offset)
            .is_some_and(|off| off < raw_size)
            && dword(section, 36)? & 0x2000_0000 != 0
        {
            entry_in_code = true;
        }
    }
    entry_in_code.then(|| (word(optional, 44).unwrap(), word(optional, 46).unwrap()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_bzimage_with_efi(major: u16, minor: u16) -> [u8; KERNEL_HEADER_BYTES] {
        let mut h = [0u8; KERNEL_HEADER_BYTES];
        // DOS + PE32+ EFI stub header at 0x80
        h[0..2].copy_from_slice(b"MZ");
        h[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        let pe = 0x80;
        h[pe..pe + 6].copy_from_slice(b"PE\0\0\x64\x86");
        h[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes()); // 1 section
        h[pe + 20..pe + 22].copy_from_slice(&112u16.to_le_bytes()); // optional_size
        h[pe + 22..pe + 24].copy_from_slice(&0x0002u16.to_le_bytes()); // executable
        let opt = pe + 24;
        h[opt..opt + 2].copy_from_slice(&0x020bu16.to_le_bytes()); // PE32+
        h[opt + 16..opt + 20].copy_from_slice(&0x1000u32.to_le_bytes()); // entry
        h[opt + 44..opt + 46].copy_from_slice(&major.to_le_bytes());
        h[opt + 46..opt + 48].copy_from_slice(&minor.to_le_bytes());
        h[opt + 56..opt + 60].copy_from_slice(&0x2000u32.to_le_bytes()); // SizeOfImage
        h[opt + 60..opt + 64].copy_from_slice(&0x1000u32.to_le_bytes()); // SizeOfHeaders
        h[opt + 68..opt + 70].copy_from_slice(&10u16.to_le_bytes()); // EFI_APPLICATION
        let sec = opt + 112;
        h[sec + 8..sec + 12].copy_from_slice(&0x200u32.to_le_bytes()); // VirtualSize
        h[sec + 12..sec + 16].copy_from_slice(&0x1000u32.to_le_bytes()); // VirtualAddress
        h[sec + 16..sec + 20].copy_from_slice(&0x200u32.to_le_bytes()); // SizeOfRawData
        h[sec + 20..sec + 24].copy_from_slice(&0x1000u32.to_le_bytes()); // PointerToRawData
        h[sec + 36..sec + 40].copy_from_slice(&0x2000_0000u32.to_le_bytes()); // MEM_EXECUTE

        // bzImage setup header
        h[0x1f1] = 7;
        h[0x1f4..0x1f8].copy_from_slice(&32u32.to_le_bytes());
        h[0x1fe..0x208].copy_from_slice(b"\x55\xaa\xeb\x6aHdrS\x0c\x02");
        h[0x211] = 1;
        h[0x22c..0x230].copy_from_slice(&0x37ff_ffffu32.to_le_bytes());
        h[0x230..0x234].copy_from_slice(&0x20_0000u32.to_le_bytes());
        h[0x234] = 1;
        h[0x236] = 1;
        h[0x238..0x23c].copy_from_slice(&128u32.to_le_bytes());
        h[0x248..0x24c].copy_from_slice(&64u32.to_le_bytes());
        h[0x24c..0x250].copy_from_slice(&128u32.to_le_bytes());
        h[0x258..0x260].copy_from_slice(&0x100_0000u64.to_le_bytes());
        h[0x260..0x264].copy_from_slice(&0x20_0000u32.to_le_bytes());
        h
    }

    #[test]
    fn bzimage_bounds_are_checked_before_allocating_or_copying() {
        let mut h = valid_bzimage_with_efi(1, 0);
        let k = verify_linux_kernel(&h, 4608, KernelMode::Bios, 128).unwrap();
        assert_eq!(k.bios_minimum_address(), 16 * 1024 * 1024);
        assert_eq!(k.protected_size, 512);
        assert!(verify_linux_kernel(&h, 4607, KernelMode::Bios, 128).is_err());
        assert!(verify_linux_kernel(&h, 4608, KernelMode::Bios, 129).is_err());
        for (offset, value) in [
            (0x1f4, u32::MAX),
            (0x248, u32::MAX),
            (0x24c, 449),
            (0x260, 511),
            (0x260, u32::MAX),
        ] {
            let mut invalid = h;
            invalid[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
            assert!(verify_linux_kernel(&invalid, 4608, KernelMode::Bios, 128).is_err());
        }
        h[0x201] = 0x80; // A negative short-jump displacement is invalid.
        assert!(verify_linux_kernel(&h, 4608, KernelMode::Bios, 128).is_err());
    }

    #[test]
    fn efi_stub_loadfile2_version_matrix_and_pe_bounds() {
        for (major, minor, ok) in [
            (0, 0, false),
            (1, 0, true),
            (2, 0, true),
            (3, 0, true),
            (4, 0, false),
            (5, 0, true),
            (1, 1, false),
        ] {
            let h = valid_bzimage_with_efi(major, minor);
            assert!(verify_efi_application(&h, 4608).is_ok());
            assert_eq!(
                verify_linux_kernel(&h, 4608, KernelMode::Efi, 128).is_ok(),
                ok,
                "major={major} minor={minor}"
            );
        }

        // Non-executable code section fails PE validation
        let mut h = valid_bzimage_with_efi(1, 0);
        h[0x80 + 24 + 112 + 36..0x80 + 24 + 112 + 40].copy_from_slice(&0u32.to_le_bytes());
        assert!(verify_efi_application(&h, 4608).is_err());
        assert!(verify_linux_kernel(&h, 4608, KernelMode::Efi, 128).is_err());
    }
}
