//! Pure Assembly SIMD search kernels with scalar fallback.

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
    );

    #[cfg(not(target_os = "macos"))]
    global_asm!(
        ".text",
        ".p2align 4",
        ".globl vektor_asm_find_ci",
        "vektor_asm_find_ci:",
        include_str!("aarch64_match.s"),
    );

    unsafe extern "C" {
        pub fn vektor_asm_find_ci(
            haystack_ptr: *const u8,
            haystack_len: usize,
            needle_ptr: *const u8,
            needle_len: usize,
        ) -> isize;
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
    );

    unsafe extern "C" {
        pub fn vektor_asm_find_ci(
            haystack_ptr: *const u8,
            haystack_len: usize,
            needle_ptr: *const u8,
            needle_len: usize,
        ) -> isize;
    }
}

/// Returns the byte offset of the first ASCII case-insensitive occurrence of
/// `needle_lower` inside `haystack`, or `None` if absent.
///
/// Precondition: all ASCII bytes `'A'..='Z'` in `needle_lower` must already be
/// lowercased (`'a'..='z'`).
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
        // SAFETY: Both pointers are valid for their respective slice lengths;
        // the assembly routine strictly reads within bounds.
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
        // SAFETY: Both pointers are valid for their respective slice lengths;
        // the assembly routine strictly reads within bounds.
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
            b"MineCeller_v2.zip",
            b"super_long_filename_with_MINECraft_and_mineclitor_inside_1234567890",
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
            b"mineclitor",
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
}
