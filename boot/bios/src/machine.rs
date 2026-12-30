//! Thin Rust FFI bridge over the native BIOS assembly layer (entry.S & e820_x86.S).
//! Runs in 16-bit real mode (BIOS INT thunks) + flat 32-bit protected mode with
//! paging disabled (zero page tables) before native 32-bit Linux kernel entry.
use crate::Result;
use alloc::format;
use core::{
    alloc::{GlobalAlloc, Layout},
    arch::global_asm,
    ptr, slice,
};

global_asm!(include_str!("entry.S"), options(att_syntax));
global_asm!(include_str!("e820_x86.S"));

unsafe extern "C" {
    pub fn read_sectors(low: u32, high: u32, count: u32) -> u32;
    pub fn enter_linux(address: u32) -> !;
    fn rushb_halt() -> !;
    fn rushb_arena_init(start: u32, size: u32);
    fn rushb_arena_alloc(size: usize, align: usize) -> *mut u8;
    fn rushb_serial_init(baud: u32);
    fn rushb_message(ptr: *const u8, len: usize, serial: u32);
    fn rushb_key(serial: u32) -> u32;
    fn rushb_wait();
    fn rushb_e820_allocate(
        map: *const Region,
        map_len: u32,
        size: u32,
        align: u32,
        minimum: u64,
        limit: u64,
        used: *const UsedRange,
        used_len: u32,
    ) -> u32;
}

#[derive(Clone, Copy)]
#[repr(C)]
struct UsedRange {
    start: u32,
    len: u32,
}

const _: () = {
    assert!(core::mem::size_of::<UsedRange>() == 8);
    assert!(core::mem::offset_of!(UsedRange, start) == 0);
    assert!(core::mem::offset_of!(UsedRange, len) == 4);
};

pub fn halt() -> ! {
    unsafe { rushb_halt() }
}

// After E820 validation the parser owns one private arena until kernel entry.
// No other processor or interrupt handler runs Rust or uses this memory.
struct Arena;
#[global_allocator]
static ALLOC: Arena = Arena;
unsafe impl GlobalAlloc for Arena {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        unsafe { rushb_arena_alloc(l.size(), l.align()) }
    }
    unsafe fn dealloc(&self, _: *mut u8, _: Layout) {}
}
pub fn init_heap(start: u32, size: u32) {
    unsafe { rushb_arena_init(start, size) }
}

#[derive(Clone, Copy)]
#[repr(C, packed)]
pub struct Region {
    pub start: u64,
    pub size: u64,
    pub kind: u32,
}

const _: () = {
    assert!(core::mem::size_of::<Region>() == 20);
    assert!(core::mem::offset_of!(Region, start) == 0);
    assert!(core::mem::offset_of!(Region, size) == 8);
    assert!(core::mem::offset_of!(Region, kind) == 16);
};

pub fn map(count: u32) -> Result<&'static [Region]> {
    if !(1..=128).contains(&count) {
        return Err("invalid E820 map");
    }
    // entry.S obtained exactly count consecutive packed 20-byte BIOS records.
    let regions = unsafe { slice::from_raw_parts(0x5000 as *const Region, count as usize) };
    if regions
        .iter()
        .any(|r| r.start.checked_add(r.size).is_none())
    {
        return Err("overflowing E820 memory region");
    }
    Ok(regions)
}

// Pick the highest aligned gap in usable memory below limit. Reserved E820
// entries take precedence even when a firmware supplies overlapping records.
pub fn allocate(
    map: &[Region],
    size: u32,
    align: u32,
    minimum: u64,
    limit: u64,
    used: &[(u32, u32)],
) -> Result<u32> {
    if size == 0 || !align.is_power_of_two() || used.len() > 8 {
        return Err("invalid physical allocation request");
    }
    let mut ranges = [UsedRange { start: 0, len: 0 }; 8];
    for (dst, &(start, len)) in ranges.iter_mut().zip(used.iter()) {
        *dst = UsedRange { start, len };
    }
    let best = unsafe {
        rushb_e820_allocate(
            map.as_ptr(),
            map.len() as u32,
            size,
            align,
            minimum,
            limit,
            ranges.as_ptr(),
            used.len() as u32,
        )
    };
    if best == 0 {
        Err("insufficient contiguous E820 RAM")
    } else {
        Ok(best)
    }
}

pub fn report_map(map: &[Region], serial: bool) {
    let mut usable = 0u64;
    for (index, region) in map.iter().enumerate() {
        let start = unsafe { ptr::read_unaligned(core::ptr::addr_of!(region.start)) };
        let size = unsafe { ptr::read_unaligned(core::ptr::addr_of!(region.size)) };
        let kind = unsafe { ptr::read_unaligned(core::ptr::addr_of!(region.kind)) };
        if kind == 1 {
            usable = usable.saturating_add(size);
        }
        message(
            &format!(
                "E820[{}] {:016x} {:016x} type={}\r\n",
                index, start, size, kind
            ),
            serial,
        );
    }
    message(
        &format!("E820 usable: {} MiB\r\n", usable / 1048576),
        serial,
    );
}

pub unsafe fn ram<'a>(start: u32, len: u32) -> &'a mut [u8] {
    // Caller has reserved this nonoverlapping physical range under flat
    // 32-bit identity mapping, or owns it through the low-memory map in entry.S.
    unsafe { slice::from_raw_parts_mut(start as *mut u8, len as usize) }
}

pub fn serial_init(baud: u32) {
    unsafe { rushb_serial_init(baud) }
}

pub fn message(text: &str, serial: bool) {
    unsafe { rushb_message(text.as_ptr(), text.len(), u32::from(serial)) }
}

pub fn key(serial: bool) -> u8 {
    unsafe { rushb_key(u32::from(serial)) as u8 }
}

pub fn wait() {
    unsafe { rushb_wait() }
}
