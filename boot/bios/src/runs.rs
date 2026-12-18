//! Read ahead only across consecutive, verified FAT links. The real-mode
//! bounce area is 32 KiB and must never cross a 64 KiB segment boundary.
pub const MAX_SECTORS: u32 = 64;

pub fn contiguous_clusters(
    first: u32,
    budget: u32,
    mut next: impl FnMut(u32) -> Result<Option<u32>, &'static str>,
) -> Result<u32, &'static str> {
    let mut count = 1;
    while count < budget.min(MAX_SECTORS) {
        let last = first + count - 1; // FAT32 cluster indices have at most 28 bits.
        let following = next(last)?.ok_or("short FAT chain")?;
        if following != last + 1 {
            break;
        }
        count += 1;
    }
    Ok(count)
}
