//! Bulk equality for public kernel and initramfs payloads. Not for secrets.

pub(super) fn same_bytes(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    // Static musl has a byte-wise memcmp. Keep the platform implementation
    // for short inputs, other targets and hosts with optimized libc dispatch.
    #[cfg(all(target_arch = "x86_64", any(target_env = "musl", test)))]
    if left.len() >= 128 && std::is_x86_feature_detected!("avx2") {
        // SAFETY: the feature check includes OS support for saving YMM state.
        return unsafe { equal_avx2(left, right) };
    }
    left == right
}

#[cfg(all(target_arch = "x86_64", any(target_env = "musl", test)))]
#[target_feature(enable = "avx2")]
unsafe fn equal_avx2(left: &[u8], right: &[u8]) -> bool {
    let (a, tail_a) = left.as_chunks::<128>();
    let (b, tail_b) = right.as_chunks::<128>();
    for (x, y) in a.iter().zip(b) {
        let different: u8;
        // SAFETY: each operand is a complete 128-byte array. The four
        // unaligned loads on either side end at byte 127. No stores or calls.
        unsafe {
            core::arch::asm!(
                "vmovdqu ymm0, [{x}]",
                "vmovdqu ymm1, [{x} + 32]",
                "vmovdqu ymm2, [{x} + 64]",
                "vmovdqu ymm3, [{x} + 96]",
                "vpxor ymm0, ymm0, [{y}]",
                "vpxor ymm1, ymm1, [{y} + 32]",
                "vpxor ymm2, ymm2, [{y} + 64]",
                "vpxor ymm3, ymm3, [{y} + 96]",
                "vpor ymm0, ymm0, ymm1",
                "vpor ymm2, ymm2, ymm3",
                "vpor ymm0, ymm0, ymm2",
                "vptest ymm0, ymm0",
                "setnz {different}",
                x = in(reg) x.as_ptr(), y = in(reg) y.as_ptr(),
                different = lateout(reg_byte) different,
                out("ymm0") _, out("ymm1") _, out("ymm2") _, out("ymm3") _,
                options(nostack, readonly, pure),
            );
        }
        if different != 0 {
            return false;
        }
    }
    tail_a == tail_b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comparison_matches_slices_at_unaligned_vector_and_file_boundaries() {
        let original: Vec<_> = (0..65568).map(|i| (i * 37) as u8).collect();
        for n in [0, 1, 31, 32, 127, 128, 129, 255, 256, 257, 65535, 65536] {
            let left = &original[5..5 + n];
            let mut data = vec![0; n + 17];
            let right = &mut data[17..];
            right.copy_from_slice(left);
            assert!(same_bytes(left, right));
            assert!(!same_bytes(left, &original[5..6 + n]));
            for i in (0..n.min(257)).chain(n.saturating_sub(129)..n) {
                right[i] ^= 1 << (i % 8);
                assert!(!same_bytes(left, right), "missed difference at {i} of {n}");
                right[i] ^= 1 << (i % 8);
            }
        }
    }
}
