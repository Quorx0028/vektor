// Pure AArch64 NEON case-insensitive ASCII substring search kernel.
// Expects symbol header (.globl + label) prepended by src/asm/mod.rs.
// Signature:
//   isize vektor_asm_find_ci(
//       const u8 *haystack_ptr,   // x0
//       usize     haystack_len,   // x1
//       const u8 *needle_ptr,     // x2 (must be pre-lowercased for ASCII A-Z)
//       usize     needle_len      // x3
//   );
// Uses only caller-saved x0..x15 and v0..v7 (never touches x18 on Darwin).

    cbz     x3, L_vk_ret_zero
    cmp     x1, x3
    b.lo    L_vk_not_found

    // x4 = num_positions = haystack_len - needle_len + 1
    sub     x4, x1, x3
    add     x4, x4, #1

    // x5 = current start offset (pos = 0)
    mov     x5, #0

    // w6 = needle[0]
    ldrb    w6, [x2]

    cmp     x4, #16
    b.lo    L_vk_scalar_loop

    dup     v0.16b, w6
    movi    v1.16b, #0x41
    movi    v2.16b, #0x5a
    movi    v3.16b, #0x20

L_vk_simd_loop:
    sub     x7, x4, x5
    cmp     x7, #16
    b.lo    L_vk_scalar_loop

    add     x8, x0, x5
    ldr     q4, [x8]

    // Fold ASCII 'A'..'Z' -> 'a'..'z' in v4
    cmhs    v5.16b, v4.16b, v1.16b
    cmhs    v6.16b, v2.16b, v4.16b
    and     v5.16b, v5.16b, v6.16b
    and     v5.16b, v5.16b, v3.16b
    orr     v4.16b, v4.16b, v5.16b

    cmeq    v4.16b, v4.16b, v0.16b
    umov    x9, v4.d[0]
    umov    x10, v4.d[1]
    orr     x11, x9, x10
    cbz     x11, L_vk_simd_next

L_vk_check_low:
    cbz     x9, L_vk_check_high
    rbit    x11, x9
    clz     x11, x11
    lsr     x12, x11, #3
    mov     x13, #0xff
    lsl     x13, x13, x11
    bic     x9, x9, x13

    add     x14, x5, x12
    cmp     x3, #1
    b.eq    L_vk_found_x14

    add     x15, x0, x14
    mov     x7, #1
L_vk_verify_low:
    ldrb    w8, [x15, x7]
    sub     w12, w8, #0x41
    cmp     w12, #25
    b.hi    L_vk_verify_low_nofold
    orr     w8, w8, #0x20
L_vk_verify_low_nofold:
    ldrb    w12, [x2, x7]
    cmp     w8, w12
    b.ne    L_vk_check_low
    add     x7, x7, #1
    cmp     x7, x3
    b.lo    L_vk_verify_low
    b       L_vk_found_x14

L_vk_check_high:
    cbz     x10, L_vk_simd_next
    rbit    x11, x10
    clz     x11, x11
    lsr     x12, x11, #3
    mov     x13, #0xff
    lsl     x13, x13, x11
    bic     x10, x10, x13

    add     x12, x12, #8
    add     x14, x5, x12
    cmp     x3, #1
    b.eq    L_vk_found_x14

    add     x15, x0, x14
    mov     x7, #1
L_vk_verify_high:
    ldrb    w8, [x15, x7]
    sub     w12, w8, #0x41
    cmp     w12, #25
    b.hi    L_vk_verify_high_nofold
    orr     w8, w8, #0x20
L_vk_verify_high_nofold:
    ldrb    w12, [x2, x7]
    cmp     w8, w12
    b.ne    L_vk_check_high
    add     x7, x7, #1
    cmp     x7, x3
    b.lo    L_vk_verify_high
    b       L_vk_found_x14

L_vk_simd_next:
    add     x5, x5, #16
    b       L_vk_simd_loop

L_vk_scalar_loop:
    cmp     x5, x4
    b.hs    L_vk_not_found

    ldrb    w8, [x0, x5]
    sub     w9, w8, #0x41
    cmp     w9, #25
    b.hi    L_vk_scalar_first_nofold
    orr     w8, w8, #0x20
L_vk_scalar_first_nofold:
    cmp     w8, w6
    b.ne    L_vk_scalar_next

    cmp     x3, #1
    b.eq    L_vk_found_x5

    add     x15, x0, x5
    mov     x7, #1
L_vk_verify_scalar:
    ldrb    w8, [x15, x7]
    sub     w9, w8, #0x41
    cmp     w9, #25
    b.hi    L_vk_verify_scalar_nofold
    orr     w8, w8, #0x20
L_vk_verify_scalar_nofold:
    ldrb    w9, [x2, x7]
    cmp     w8, w9
    b.ne    L_vk_scalar_next
    add     x7, x7, #1
    cmp     x7, x3
    b.lo    L_vk_verify_scalar
    b       L_vk_found_x5

L_vk_scalar_next:
    add     x5, x5, #1
    b       L_vk_scalar_loop

L_vk_found_x14:
    mov     x0, x14
    ret

L_vk_found_x5:
    mov     x0, x5
    ret

L_vk_ret_zero:
    mov     x0, #0
    ret

L_vk_not_found:
    mov     x0, #-1
    ret
