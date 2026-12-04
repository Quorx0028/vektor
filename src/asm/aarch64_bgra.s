// Pure AArch64 NEON BGRA -> RGBA opaque converter (16 pixels per iteration):
//   void vektor_asm_bgra_to_rgba_opaque(const u8 *src [x0], u8 *dst [x1], usize pixel_count [x2])
    cbz     x2, L_vb_ret
    movi    v7.16b, #0xff
L_vb_simd:
    cmp     x2, #16
    b.lo    L_vb_tail_check
    ld4     {{v0.16b, v1.16b, v2.16b, v3.16b}}, [x0], #64
    sub     x2, x2, #16
    mov     v4.16b, v2.16b
    mov     v5.16b, v1.16b
    mov     v6.16b, v0.16b
    st4     {{v4.16b, v5.16b, v6.16b, v7.16b}}, [x1], #64
    cbnz    x2, L_vb_simd
    ret
L_vb_tail_check:
    cbz     x2, L_vb_ret
L_vb_scalar:
    ldrb    w3, [x0]
    ldrb    w4, [x0, #1]
    ldrb    w5, [x0, #2]
    add     x0, x0, #4
    mov     w6, #0xff
    strb    w5, [x1]
    strb    w4, [x1, #1]
    strb    w3, [x1, #2]
    strb    w6, [x1, #3]
    add     x1, x1, #4
    subs    x2, x2, #1
    b.ne    L_vb_scalar
L_vb_ret:
    ret
