//! SIMD kernels for targets where stable Rust lacks some stdarch intrinsics.
//! Each group is four activations and 32 consecutive signed weight quartets.
use super::Affine;

#[cfg(any(
    target_arch = "arm",
    target_arch = "riscv64",
    target_arch = "powerpc64"
))]
pub(super) fn hwcap() -> usize {
    unsafe extern "C" {
        fn getauxval(kind: usize) -> usize;
    }
    // SAFETY: AT_HWCAP is a numeric auxiliary-vector entry, not a pointer.
    unsafe { getauxval(16) }
}

#[cfg(all(target_arch = "arm", target_endian = "little"))]
pub(super) unsafe fn neon32(layer: &Affine, input: &[u8]) -> [i32; 32] {
    let mut out = layer.bias;
    for (x, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
        if *x == [0; 4] {
            continue;
        }
        for (dst, w) in out
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(row.0.as_chunks::<16>().0)
        {
            // SAFETY: HWCAP_NEON checked by dispatch. Load 16 signed bytes,
            // widen products, then reduce each group of four into a word.
            unsafe {
                std::arch::asm!(
                    ".fpu neon",
                    "vdup.32 d0, {x}", "vld1.8 {{d2,d3}}, [{w}]",
                    "vmull.s8 q2, d0, d2", "vmull.s8 q3, d0, d3",
                    "vpaddl.s16 q2, q2", "vpaddl.s16 q3, q3",
                    "vpadd.i32 d0, d4, d5", "vpadd.i32 d1, d6, d7",
                    "vld1.32 {{d2,d3}}, [{dst}]", "vadd.i32 q0, q0, q1",
                    "vst1.32 {{d0,d1}}, [{dst}]",
                    x = in(reg) u32::from_le_bytes(*x), w = in(reg) w.as_ptr(),
                    dst = in(reg) dst.as_mut_ptr(), out("q0") _, out("q1") _,
                    out("q2") _, out("q3") _, options(nostack, preserves_flags)
                );
            }
        }
    }
    out
}

#[cfg(target_arch = "loongarch64")]
macro_rules! loong_dot {
    ($name:ident, $isa:literal, $n:literal, $prefix:literal, $reg:literal) => {
        #[target_feature(enable = $isa)]
        pub(super) unsafe fn $name(layer: &Affine, input: &[u8]) -> [i32; 32] {
            let mut out = layer.bias;
            for (x, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
                if *x == [0; 4] { continue; }
                for (dst, w) in out.as_chunks_mut::<$n>().0.iter_mut().zip(row.0.as_chunks::<{4*$n}>().0) {
                    // SAFETY: each slice spans exactly one LSX/LASX register.
                    // The even and odd products have an exact signed i16 sum.
                    unsafe {
                        std::arch::asm!(
                            concat!($prefix,"replgr2vr.w ",$reg,"0, {x}"),
                            concat!($prefix,"ld ",$reg,"1, {w}, 0"),
                            concat!($prefix,"mulwev.h.b ",$reg,"2, ",$reg,"0, ",$reg,"1"),
                            concat!($prefix,"maddwod.h.b ",$reg,"2, ",$reg,"0, ",$reg,"1"),
                            concat!($prefix,"haddw.w.h ",$reg,"2, ",$reg,"2, ",$reg,"2"),
                            concat!($prefix,"ld ",$reg,"1, {dst}, 0"),
                            concat!($prefix,"add.w ",$reg,"1, ",$reg,"1, ",$reg,"2"),
                            concat!($prefix,"st ",$reg,"1, {dst}, 0"),
                            x = in(reg) u32::from_le_bytes(*x), w = in(reg) w.as_ptr(),
                            dst = in(reg) dst.as_mut_ptr(), out("$f0") _, out("$f1") _,
                            out("$f2") _, options(nostack)
                        );
                    }
                }
            }
            out
        }
    };
}
#[cfg(target_arch = "loongarch64")]
loong_dot!(lsx, "lsx", 4, "v", "$vr");
#[cfg(target_arch = "loongarch64")]
loong_dot!(lasx, "lasx", 8, "xv", "$xr");

#[cfg(all(target_arch = "riscv64", target_os = "linux"))]
pub(super) fn has_rvv() -> bool {
    unsafe extern "C" {
        fn prctl(option: i32, ...) -> i32;
    }
    // Linux HWCAP V and PR_RISCV_V_GET_CONTROL. Do not enable vector state
    // on the caller's behalf. This kernel only needs V, not every RVA23 bit.
    hwcap() & (1 << (b'V' - b'A')) != 0
        && unsafe { prctl(70, 0usize, 0usize, 0usize, 0usize) } & 3 == 2
}

#[cfg(all(target_arch = "riscv64", target_os = "linux"))]
pub(super) unsafe fn rvv(layer: &Affine, input: &[u8]) -> [i32; 32] {
    let mut out = layer.bias;
    for (x, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
        if *x == [0; 4] {
            continue;
        }
        // SAFETY: e8/mf4 and e32/m1 have the same VLMAX. Each iteration
        // consumes VL weight quartets and VL output words, never overreading.
        unsafe {
            std::arch::asm!(
                ".option push", ".option arch, +v", "2:",
                "vsetvli {vl}, {left}, e8, mf4, ta, ma",
                "vlseg4e8.v v8, ({w})",
                "vsetvli zero, zero, e32, m1, ta, ma",
                "vle32.v v12, ({dst})",
                "vsext.vf4 v13, v8", "vmacc.vx v12, {a}, v13",
                "vsext.vf4 v13, v9", "vmacc.vx v12, {b}, v13",
                "vsext.vf4 v13, v10", "vmacc.vx v12, {c}, v13",
                "vsext.vf4 v13, v11", "vmacc.vx v12, {d}, v13",
                "vse32.v v12, ({dst})", "sub {left}, {left}, {vl}",
                "slli {vl}, {vl}, 2", "add {w}, {w}, {vl}", "add {dst}, {dst}, {vl}",
                "bnez {left}, 2b", ".option pop",
                vl = out(reg) _, left = inout(reg) 32usize => _,
                w = inout(reg) row.0.as_ptr() => _, dst = inout(reg) out.as_mut_ptr() => _,
                a = in(reg) usize::from(x[0]), b = in(reg) usize::from(x[1]),
                c = in(reg) usize::from(x[2]), d = in(reg) usize::from(x[3]),
                out("v8") _, out("v9") _, out("v10") _, out("v11") _, out("v12") _, out("v13") _,
                options(nostack)
            );
        }
    }
    out
}

#[cfg(target_arch = "powerpc64")]
pub(super) unsafe fn power<const VSX: bool>(layer: &Affine, input: &[u8]) -> [i32; 32] {
    // lvx/stvx round addresses down; align both stack buffers explicitly.
    #[repr(align(16))]
    struct Aligned<T>(T);
    let mut out = Aligned(layer.bias);
    for (x, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
        if *x == [0; 4] {
            continue;
        }
        let repeated = Aligned([*x; 4]);
        for (dst, w) in out
            .0
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(row.0.as_chunks::<16>().0)
        {
            // SAFETY: HWCAP gates AltiVec and VSX. All memory operands are
            // aligned 16-byte blocks. vmsummbm takes signed weights first.
            unsafe {
                if VSX {
                    std::arch::asm!(
                        ".machine push", ".machine power7",
                        "lxvw4x 32, 0, {x}", "lxvw4x 33, 0, {w}", "lxvw4x 34, 0, {dst}",
                        "vmsummbm 2, 1, 0, 2", "stxvw4x 34, 0, {dst}", ".machine pop",
                        x = in(reg) repeated.0.as_ptr(), w = in(reg) w.as_ptr(),
                        dst = in(reg) dst.as_mut_ptr(), out("v0") _, out("v1") _, out("v2") _, options(nostack)
                    );
                } else {
                    std::arch::asm!(
                        "lvx 0, 0, {x}", "lvx 1, 0, {w}", "lvx 2, 0, {dst}",
                        "vmsummbm 2, 1, 0, 2", "stvx 2, 0, {dst}",
                        x = in(reg) repeated.0.as_ptr(), w = in(reg) w.as_ptr(),
                        dst = in(reg) dst.as_mut_ptr(), out("v0") _, out("v1") _, out("v2") _, options(nostack)
                    );
                }
            }
        }
    }
    out.0
}

#[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
pub(super) fn wasm<const RELAXED: bool>(layer: &Affine, input: &[u8]) -> [i32; 32] {
    use std::arch::wasm32::*;
    // SAFETY: each split is a full v128. The second operand of relaxed dot
    // is a 7-bit activation, avoiding implementation-dependent high bits.
    unsafe {
        let mut acc: [v128; 8] = std::mem::transmute(layer.bias);
        for (group, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
            if *group == [0; 4] {
                continue;
            }
            let x = i32x4_splat(i32::from_le_bytes(*group));
            for (a, chunk) in acc.iter_mut().zip(row.0.as_chunks::<16>().0) {
                let w = v128_load(chunk.as_ptr().cast());
                #[cfg(target_feature = "relaxed-simd")]
                if RELAXED {
                    *a = i32x4_relaxed_dot_i8x16_i7x16_add(w, x, *a);
                    continue;
                }
                let lo = i32x4_extadd_pairwise_i16x8(i16x8_extmul_low_i8x16(w, x));
                let hi = i32x4_extadd_pairwise_i16x8(i16x8_extmul_high_i8x16(w, x));
                let even = i32x4_shuffle::<0, 2, 4, 6>(lo, hi);
                let odd = i32x4_shuffle::<1, 3, 5, 7>(lo, hi);
                *a = i32x4_add(*a, i32x4_add(even, odd));
            }
        }
        std::mem::transmute::<[v128; 8], [i32; 32]>(acc)
    }
}
