//! Pure Assembly SIMD kernels with scalar fallbacks for search, binary detection, and pixel conversion.

#[cfg(target_arch = "aarch64")]
mod aarch64_kernel {
    use core::arch::global_asm;

    #[cfg(target_os = "macos")]
    global_asm!(
        ".text",
        ".p2align 4",
        ".globl _vektor_asm_find_ci",
        "_vektor_asm_find_ci:",
        include_str!("aarch64_match.s"),
        ".p2align 4",
        ".globl _vektor_asm_has_non_ascii",
        "_vektor_asm_has_non_ascii:",
        include_str!("aarch64_non_ascii.s"),
        ".p2align 4",
        ".globl _vektor_asm_has_nul",
        "_vektor_asm_has_nul:",
        include_str!("aarch64_has_nul.s"),
        ".p2align 4",
        ".globl _vektor_asm_bgra_to_rgba_opaque",
        "_vektor_asm_bgra_to_rgba_opaque:",
        include_str!("aarch64_bgra.s"),
    );

    #[cfg(not(target_os = "macos"))]
    global_asm!(
        ".text",
        ".p2align 4",
        ".globl vektor_asm_find_ci",
        "vektor_asm_find_ci:",
        include_str!("aarch64_match.s"),
        ".p2align 4",
        ".globl vektor_asm_has_non_ascii",
        "vektor_asm_has_non_ascii:",
        include_str!("aarch64_non_ascii.s"),
        ".p2align 4",
        ".globl vektor_asm_has_nul",
        "vektor_asm_has_nul:",
        include_str!("aarch64_has_nul.s"),
        ".p2align 4",
        ".globl vektor_asm_bgra_to_rgba_opaque",
        "vektor_asm_bgra_to_rgba_opaque:",
        include_str!("aarch64_bgra.s"),
    );

    unsafe extern "C" {
        pub fn vektor_asm_find_ci(
            haystack_ptr: *const u8,
            haystack_len: usize,
            needle_ptr: *const u8,
            needle_len: usize,
        ) -> isize;
        pub fn vektor_asm_has_non_ascii(ptr: *const u8, len: usize) -> usize;
        pub fn vektor_asm_has_nul(ptr: *const u8, len: usize) -> usize;
        pub fn vektor_asm_bgra_to_rgba_opaque(src: *const u8, dst: *mut u8, pixel_count: usize);
    }
}

#[cfg(target_arch = "x86_64")]
mod x86_64_kernel {
    use core::arch::global_asm;

    #[cfg(target_os = "windows")]
    global_asm!(
        ".text",
        ".p2align 4",
        ".globl vektor_asm_find_ci",
        "vektor_asm_find_ci:",
        "push rsi",
        "push rdi",
        "push rbx",
        "sub rsp, 32",
        "movdqu xmmword ptr [rsp], xmm6",
        "movdqu xmmword ptr [rsp + 16], xmm7",
        "mov rdi, rcx",
        "mov rsi, rdx",
        "mov rdx, r8",
        "mov rcx, r9",
        include_str!("x86_64_match.s"),
        "L_vk_done:",
        "movdqu xmm6, xmmword ptr [rsp]",
        "movdqu xmm7, xmmword ptr [rsp + 16]",
        "add rsp, 32",
        "pop rbx",
        "pop rdi",
        "pop rsi",
        "ret",
        ".p2align 4",
        ".globl vektor_asm_has_non_ascii",
        "vektor_asm_has_non_ascii:",
        "push rdi",
        "push rsi",
        "mov rdi, rcx",
        "mov rsi, rdx",
        include_str!("x86_64_non_ascii.s"),
        "L_xva_done:",
        "pop rsi",
        "pop rdi",
        "ret",
        ".p2align 4",
        ".globl vektor_asm_has_nul",
        "vektor_asm_has_nul:",
        "push rdi",
        "push rsi",
        "mov rdi, rcx",
        "mov rsi, rdx",
        include_str!("x86_64_has_nul.s"),
        "L_xvn_done:",
        "pop rsi",
        "pop rdi",
        "ret",
        ".p2align 4",
        ".globl vektor_asm_bgra_to_rgba_opaque",
        "vektor_asm_bgra_to_rgba_opaque:",
        "push rdi",
        "push rsi",
        "mov rdi, rcx",
        "mov rsi, rdx",
        "mov rdx, r8",
        include_str!("x86_64_bgra.s"),
        "L_xvb_done:",
        "pop rsi",
        "pop rdi",
        "ret",
    );

    #[cfg(target_os = "macos")]
    global_asm!(
        ".text",
        ".p2align 4",
        ".globl _vektor_asm_find_ci",
        "_vektor_asm_find_ci:",
        "push rbx",
        include_str!("x86_64_match.s"),
        "L_vk_done:",
        "pop rbx",
        "ret",
        ".p2align 4",
        ".globl _vektor_asm_has_non_ascii",
        "_vektor_asm_has_non_ascii:",
        include_str!("x86_64_non_ascii.s"),
        "L_xva_done:",
        "ret",
        ".p2align 4",
        ".globl _vektor_asm_has_nul",
        "_vektor_asm_has_nul:",
        include_str!("x86_64_has_nul.s"),
        "L_xvn_done:",
        "ret",
        ".p2align 4",
        ".globl _vektor_asm_bgra_to_rgba_opaque",
        "_vektor_asm_bgra_to_rgba_opaque:",
        include_str!("x86_64_bgra.s"),
        "L_xvb_done:",
        "ret",
    );

    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    global_asm!(
        ".text",
        ".p2align 4",
        ".globl vektor_asm_find_ci",
        "vektor_asm_find_ci:",
        "push rbx",
        include_str!("x86_64_match.s"),
        "L_vk_done:",
        "pop rbx",
        "ret",
        ".p2align 4",
        ".globl vektor_asm_has_non_ascii",
        "vektor_asm_has_non_ascii:",
        include_str!("x86_64_non_ascii.s"),
        "L_xva_done:",
        "ret",
        ".p2align 4",
        ".globl vektor_asm_has_nul",
        "vektor_asm_has_nul:",
        include_str!("x86_64_has_nul.s"),
        "L_xvn_done:",
        "ret",
        ".p2align 4",
        ".globl vektor_asm_bgra_to_rgba_opaque",
        "vektor_asm_bgra_to_rgba_opaque:",
        include_str!("x86_64_bgra.s"),
        "L_xvb_done:",
        "ret",
    );

    unsafe extern "C" {
        pub fn vektor_asm_find_ci(
            haystack_ptr: *const u8,
            haystack_len: usize,
            needle_ptr: *const u8,
            needle_len: usize,
        ) -> isize;
        pub fn vektor_asm_has_non_ascii(ptr: *const u8, len: usize) -> usize;
        pub fn vektor_asm_has_nul(ptr: *const u8, len: usize) -> usize;
        pub fn vektor_asm_bgra_to_rgba_opaque(src: *const u8, dst: *mut u8, pixel_count: usize);
    }
}

/// Returns the byte offset of the first ASCII case-insensitive occurrence of
/// `needle_lower` inside `haystack`, or `None` if absent.
#[inline]
pub fn find_ascii_ci(haystack: &[u8], needle_lower: &[u8]) -> Option<usize> {
    if needle_lower.is_empty() {
        return Some(0);
    }
    if haystack.len() < needle_lower.len() {
        return None;
    }

    #[cfg(target_arch = "aarch64")]
    {
        let pos = unsafe {
            aarch64_kernel::vektor_asm_find_ci(
                haystack.as_ptr(),
                haystack.len(),
                needle_lower.as_ptr(),
                needle_lower.len(),
            )
        };
        if pos >= 0 { Some(pos as usize) } else { None }
    }

    #[cfg(target_arch = "x86_64")]
    {
        let pos = unsafe {
            x86_64_kernel::vektor_asm_find_ci(
                haystack.as_ptr(),
                haystack.len(),
                needle_lower.as_ptr(),
                needle_lower.len(),
            )
        };
        if pos >= 0 { Some(pos as usize) } else { None }
    }

    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        find_ascii_ci_scalar(haystack, needle_lower)
    }
}

/// Returns `true` if `bytes` contains any byte >= `0x80`.
#[inline]
pub fn has_non_ascii(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }

    #[cfg(target_arch = "aarch64")]
    {
        unsafe { aarch64_kernel::vektor_asm_has_non_ascii(bytes.as_ptr(), bytes.len()) != 0 }
    }

    #[cfg(target_arch = "x86_64")]
    {
        unsafe { x86_64_kernel::vektor_asm_has_non_ascii(bytes.as_ptr(), bytes.len()) != 0 }
    }

    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        bytes.iter().any(|&b| b >= 0x80)
    }
}

/// Returns `true` if `bytes` contains a `0x00` byte.
#[inline]
pub fn has_nul(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return false;
    }

    #[cfg(target_arch = "aarch64")]
    {
        unsafe { aarch64_kernel::vektor_asm_has_nul(bytes.as_ptr(), bytes.len()) != 0 }
    }

    #[cfg(target_arch = "x86_64")]
    {
        unsafe { x86_64_kernel::vektor_asm_has_nul(bytes.as_ptr(), bytes.len()) != 0 }
    }

    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        bytes.contains(&0)
    }
}

/// Converts packed 4-byte BGRA pixels into opaque RGBA (`A = 255`) using SIMD assembly.
///
/// Panics in debug or safely clamps to `min(src.len(), dst.len()) / 4` pixels.
#[inline]
pub fn bgra_to_rgba_opaque(src: &[u8], dst: &mut [u8]) {
    let pixel_count = src.len().min(dst.len()) / 4;
    if pixel_count == 0 {
        return;
    }

    #[cfg(target_arch = "aarch64")]
    unsafe {
        aarch64_kernel::vektor_asm_bgra_to_rgba_opaque(
            src.as_ptr(),
            dst.as_mut_ptr(),
            pixel_count,
        );
    }

    #[cfg(target_arch = "x86_64")]
    unsafe {
        x86_64_kernel::vektor_asm_bgra_to_rgba_opaque(src.as_ptr(), dst.as_mut_ptr(), pixel_count);
    }

    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    bgra_to_rgba_opaque_scalar(src, dst, pixel_count);
}

#[cfg(any(
    test,
    not(any(target_arch = "aarch64", target_arch = "x86_64"))
))]
fn bgra_to_rgba_opaque_scalar(src: &[u8], dst: &mut [u8], pixel_count: usize) {
    let n = pixel_count * 4;
    for (s, d) in src[..n]
        .as_chunks::<4>()
        .0
        .iter()
        .zip(dst[..n].as_chunks_mut::<4>().0.iter_mut())
    {
        d[0] = s[2];
        d[1] = s[1];
        d[2] = s[0];
        d[3] = 255;
    }
}

/// Scalar reference implementation used on unsupported architectures and in unit tests.
#[inline]
pub fn find_ascii_ci_scalar(haystack: &[u8], needle_lower: &[u8]) -> Option<usize> {
    if needle_lower.is_empty() {
        return Some(0);
    }
    if haystack.len() < needle_lower.len() {
        return None;
    }
    let first = needle_lower[0];
    let limit = haystack.len() - needle_lower.len() + 1;
    for pos in 0..limit {
        if haystack[pos].to_ascii_lowercase() != first {
            continue;
        }
        let mut matched = true;
        for j in 1..needle_lower.len() {
            if haystack[pos + j].to_ascii_lowercase() != needle_lower[j] {
                matched = false;
                break;
            }
        }
        if matched {
            return Some(pos);
        }
    }
    None
}

/// Reports which search backend is active on this CPU.
pub fn backend_name() -> &'static str {
    #[cfg(target_arch = "aarch64")]
    {
        "AArch64 NEON Assembly"
    }
    #[cfg(target_arch = "x86_64")]
    {
        "x86_64 SSE2 Assembly"
    }
    #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
    {
        "Rust Scalar Fallback"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_scalar_oracle_across_lengths_and_offsets() {
        let haystacks: &[&[u8]] = &[
            b"",
            b"a",
            b"Minecraft",
            b".minecraft",
            b"MineConfig_v2.zip",
            b"super_long_filename_with_MINECraft_and_minecore_inside_1234567890",
            b"0123456789abcdef0123456789ABCDEF_minec_end",
            b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB",
            b"zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzminec",
            b"aBcDeFgHiJkLmNoPqRsTuVwXyZ_0123456789",
        ];
        let needles: &[&[u8]] = &[
            b"",
            b"m",
            b"b",
            b"minec",
            b"minecraft",
            b".minecraft",
            b"minecore",
            b"end",
            b"0123456789abcdef",
            b"zzzz",
            b"xyz",
            b"not_present_at_all_anywhere",
        ];

        for h in haystacks {
            for n in needles {
                assert_eq!(
                    find_ascii_ci(h, n),
                    find_ascii_ci_scalar(h, n),
                    "mismatch for haystack={:?}, needle={:?}",
                    String::from_utf8_lossy(h),
                    String::from_utf8_lossy(n),
                );
            }
        }
    }

    #[test]
    fn boundary_positions_0_to_40() {
        for len in 1..=40 {
            for pos in 0..len {
                let mut buf = vec![b'x'; len];
                buf[pos] = b'M';
                if pos + 1 < len {
                    buf[pos + 1] = b'i';
                }
                assert_eq!(find_ascii_ci(&buf, b"m"), find_ascii_ci_scalar(&buf, b"m"));
                assert_eq!(find_ascii_ci(&buf, b"mi"), find_ascii_ci_scalar(&buf, b"mi"));
            }
        }
    }

    #[test]
    fn simd_non_ascii_and_has_nul_match_scalar_across_lengths() {
        for len in 0..=68 {
            let pure = vec![b'a'; len];
            assert!(!has_non_ascii(&pure));
            assert!(!has_nul(&pure));

            for pos in 0..len {
                let mut non_ascii = pure.clone();
                non_ascii[pos] = 0x80;
                assert!(has_non_ascii(&non_ascii), "missed non-ascii len={len} pos={pos}");

                let mut with_nul = pure.clone();
                with_nul[pos] = 0;
                assert!(has_nul(&with_nul), "missed nul len={len} pos={pos}");
            }
        }
    }

    #[test]
    fn simd_bgra_to_rgba_matches_scalar_across_pixel_counts() {
        for pixels in 0..=40 {
            let src: Vec<u8> = (0..(pixels * 4))
                .map(|i| ((i * 37 + 13) & 0xFF) as u8)
                .collect();
            let mut dst_simd = vec![0u8; pixels * 4];
            let mut dst_scalar = vec![0u8; pixels * 4];
            bgra_to_rgba_opaque(&src, &mut dst_simd);
            bgra_to_rgba_opaque_scalar(&src, &mut dst_scalar, pixels);
            assert_eq!(dst_simd, dst_scalar, "mismatch at pixels={pixels}");
        }
    }

    #[test]
    fn find_ascii_ci_handles_empty_and_oversized_needles() {
        assert_eq!(find_ascii_ci(b"hello", b""), Some(0));
        assert_eq!(find_ascii_ci(b"", b""), Some(0));
        assert_eq!(find_ascii_ci(b"hi", b"longer"), None);
        assert_eq!(find_ascii_ci(b"abcXYZ", b"xyz"), Some(3));
    }

    #[test]
    fn simd_scanners_handle_large_buffers_with_tail_offsets() {
        let mut buf = vec![b'x'; 260];
        assert!(!has_non_ascii(&buf));
        assert!(!has_nul(&buf));
        buf[259] = 0xE2;
        assert!(has_non_ascii(&buf));
        buf[259] = b'x';
        buf[258] = 0;
        assert!(has_nul(&buf));
    }

    #[test]
    fn bgra_to_rgba_clamps_to_shorter_slice_and_unaligned_tail() {
        let src = [10u8, 20, 30, 0, 40, 50, 60, 128, 70];
        let mut dst = [0u8; 7]; // fits only 1 full pixel (4 bytes)
        bgra_to_rgba_opaque(&src, &mut dst);
        assert_eq!(&dst[..4], &[30, 20, 10, 255]);
        assert_eq!(&dst[4..], &[0, 0, 0]);
    }

    #[test]
    fn find_ascii_ci_handles_empty_needle_and_unaligned_offsets() {
        assert_eq!(find_ascii_ci(b"abcdef", b""), Some(0));
        assert_eq!(find_ascii_ci(b"", b"a"), None);
        assert_eq!(find_ascii_ci(b"ab", b"abcd"), None);
        let buf = b"xxxxxxxxxxxxxxxxxxxxxxxxxxHeLLoWorld";
        assert_eq!(find_ascii_ci(buf, b"helloworld"), Some(26));
        assert_eq!(find_ascii_ci_scalar(buf, b"helloworld"), Some(26));
    }

    #[test]
    fn find_ascii_ci_matches_across_simd_chunk_boundaries() {
        let mut buf = vec![b'.'; 95];
        buf.splice(30..36, *b"VeKtOr");
        assert_eq!(find_ascii_ci(&buf, b"vektor"), Some(30));
        assert_eq!(find_ascii_ci(&buf, b"missing"), None);
    }

    #[test]
    fn has_non_ascii_detects_high_bit_at_any_byte_position() {
        let mut buf = vec![b'A'; 65];
        assert!(!has_non_ascii(&buf));
        buf[64] = 0x80;
        assert!(has_non_ascii(&buf));
        let empty: &[u8] = &[];
        assert!(!has_non_ascii(empty));
    }

    #[test]
    fn has_nul_detects_zero_byte_across_long_and_tail_slices() {
        let mut buf = vec![b'Z'; 70];
        assert!(!has_nul(&buf));
        buf[69] = 0;
        assert!(has_nul(&buf));
        buf[69] = b'Z';
        buf[15] = 0;
        assert!(has_nul(&buf));
    }

    #[test]
    fn backend_name_and_bgra_33_pixel_unaligned_simd_plus_tail() {
        assert!(!backend_name().is_empty());
        let mut src = Vec::with_capacity(33 * 4);
        for i in 0..33u8 {
            src.extend_from_slice(&[i, i.wrapping_add(1), i.wrapping_add(2), 17]);
        }
        let mut dst = vec![0u8; 33 * 4];
        bgra_to_rgba_opaque(&src, &mut dst);
        for i in 0..33usize {
            assert_eq!(dst[i * 4], (i as u8).wrapping_add(2));
            assert_eq!(dst[i * 4 + 1], (i as u8).wrapping_add(1));
            assert_eq!(dst[i * 4 + 2], i as u8);
            assert_eq!(dst[i * 4 + 3], 255);
        }
    }
}
