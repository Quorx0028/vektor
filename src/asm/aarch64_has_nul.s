// Pure AArch64 NEON NUL (0x00) byte detector:
//   usize vektor_asm_has_nul(const u8 *ptr [x0], usize len [x1]) -> 0 or 1
    cbz     x1, L_vn_zero
L_vn_simd:
    cmp     x1, #16
    b.lo    L_vn_scalar
    ldr     q0, [x0], #16
    sub     x1, x1, #16
    uminv   b1, v0.16b
    umov    w2, v1.b[0]
    cbz     w2, L_vn_one
    cbnz    x1, L_vn_simd
L_vn_zero:
    mov     x0, #0
    ret
L_vn_scalar:
    ldrb    w2, [x0], #1
    cbz     w2, L_vn_one
    subs    x1, x1, #1
    b.ne    L_vn_scalar
    mov     x0, #0
    ret
L_vn_one:
    mov     x0, #1
    ret
