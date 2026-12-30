//! Additional x86 affine kernels. Each 4-byte group supplies 32 outputs.
use super::Affine;
#[cfg(target_arch = "x86")]
use std::arch::x86::*;
#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

#[cfg(target_arch = "x86")]
pub(super) unsafe fn mmx(layer: &Affine, input: &[u8]) -> [i32; 32] {
    let mut out = layer.bias;
    for (group, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
        if *group == [0; 4] {
            continue;
        }
        let x = group.map(i16::from);
        // SAFETY: CPUID gates MMX. Process exactly 32 weight quartets and
        // output words. Restore x87 state before returning to Rust.
        unsafe {
            std::arch::asm!(
                "movq mm0, qword ptr [{x}]", "pxor mm1, mm1", "2:",
                "movd mm2, dword ptr [{w} + {i:e}*4]", "movq mm3, mm1",
                "pcmpgtb mm3, mm2", "punpcklbw mm2, mm3", "pmaddwd mm2, mm0",
                "movq mm3, mm2", "psrlq mm3, 32", "paddd mm2, mm3",
                "movd mm3, dword ptr [{dst} + {i:e}*4]", "paddd mm2, mm3",
                "movd dword ptr [{dst} + {i:e}*4], mm2",
                "inc {i:e}", "cmp {i:e}, 32", "jne 2b", "emms",
                x = in(reg) x.as_ptr(), w = in(reg) row.0.as_ptr(),
                dst = in(reg) out.as_mut_ptr(), i = inout(reg) 0usize => _,
                out("mm0") _, out("mm1") _, out("mm2") _, out("mm3") _,
                options(nostack)
            );
        }
    }
    out
}

#[target_feature(enable = "sse2")]
pub(super) unsafe fn sse2(layer: &Affine, input: &[u8]) -> [i32; 32] {
    // SAFETY: the two unpack operations sign-extend 16 weights. Each madd
    // gives two partial sums per output, reduced without SSSE3 hadd.
    unsafe {
        let mut acc: [__m128i; 8] = std::mem::transmute(layer.bias);
        let zero = _mm_setzero_si128();
        for (group, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
            if *group == [0; 4] {
                continue;
            }
            let x = _mm_unpacklo_epi8(_mm_set1_epi32(i32::from_le_bytes(*group)), zero);
            for (a, chunk) in acc.iter_mut().zip(row.0.as_chunks::<16>().0) {
                let w = _mm_loadu_si128(chunk.as_ptr().cast());
                let sign = _mm_cmpgt_epi8(zero, w);
                let lo = _mm_madd_epi16(x, _mm_unpacklo_epi8(w, sign));
                let hi = _mm_madd_epi16(x, _mm_unpackhi_epi8(w, sign));
                let even = _mm_shuffle_ps::<0x88>(_mm_castsi128_ps(lo), _mm_castsi128_ps(hi));
                let odd = _mm_shuffle_ps::<0xdd>(_mm_castsi128_ps(lo), _mm_castsi128_ps(hi));
                *a = _mm_add_epi32(
                    *a,
                    _mm_add_epi32(_mm_castps_si128(even), _mm_castps_si128(odd)),
                );
            }
        }
        std::mem::transmute::<[__m128i; 8], [i32; 32]>(acc)
    }
}

#[target_feature(enable = "ssse3,sse4.1,popcnt")]
pub(super) unsafe fn sse41(layer: &Affine, input: &[u8]) -> [i32; 32] {
    // SAFETY: both layer widths are multiples of 16. Each mask covers four
    // complete input groups; ptest skips empty blocks before loading weights.
    unsafe {
        let mut acc: [__m128i; 8] = std::mem::transmute(layer.bias);
        for (bytes, rows) in input
            .as_chunks::<16>()
            .0
            .iter()
            .zip(layer.weights.as_chunks::<4>().0)
        {
            let data = _mm_loadu_si128(bytes.as_ptr().cast());
            if _mm_testz_si128(data, data) != 0 {
                continue;
            }
            let nz = _mm_cmpgt_epi32(data, _mm_setzero_si128());
            let mut mask = _mm_movemask_ps(_mm_castsi128_ps(nz)) as u32;
            for _ in 0..mask.count_ones() {
                let i = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let x = _mm_set1_epi32(i32::from_le_bytes(bytes.as_chunks::<4>().0[i]));
                for (a, chunk) in acc.iter_mut().zip(rows[i].0.as_chunks::<16>().0) {
                    let w = _mm_loadu_si128(chunk.as_ptr().cast());
                    let pairs = _mm_maddubs_epi16(x, w);
                    *a = _mm_add_epi32(*a, _mm_madd_epi16(pairs, _mm_set1_epi16(1)));
                }
            }
        }
        std::mem::transmute::<[__m128i; 8], [i32; 32]>(acc)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512bw")]
pub(super) unsafe fn avx512(layer: &Affine, input: &[u8]) -> [i32; 32] {
    // SAFETY: 7-bit activations keep even the worst signed pair in i16.
    unsafe {
        let mut acc: [__m512i; 2] = std::mem::transmute(layer.bias);
        for (group, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
            if *group == [0; 4] {
                continue;
            }
            let x = _mm512_set1_epi32(i32::from_le_bytes(*group));
            for (a, chunk) in acc.iter_mut().zip(row.0.as_chunks::<64>().0) {
                let w = _mm512_loadu_si512(chunk.as_ptr().cast());
                let pairs = _mm512_maddubs_epi16(x, w);
                *a = _mm512_add_epi32(*a, _mm512_madd_epi16(pairs, _mm512_set1_epi16(1)));
            }
        }
        std::mem::transmute::<[__m512i; 2], [i32; 32]>(acc)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512bw,avx512vnni,avx512vbmi2,popcnt")]
pub(super) unsafe fn icl(layer: &Affine, input: &[u8]) -> [i32; 32] {
    // VBMI2 compresses up to 64 nonempty group indices into one register.
    // SAFETY: both layer widths consist of full 64-byte vectors. The last
    // block may contain only 16 groups, so its upper 48 mask bits stay zero.
    unsafe {
        let mut acc: [__m512i; 2] = std::mem::transmute(layer.bias);
        let lanes = std::mem::transmute::<[u8; 64], __m512i>(std::array::from_fn(|i| i as u8));
        for (block, rows) in input.chunks(256).zip(layer.weights.chunks(64)) {
            let mut mask = 0u64;
            for (j, chunk) in block.as_chunks::<64>().0.iter().enumerate() {
                let v = _mm512_loadu_si512(chunk.as_ptr().cast());
                mask |= u64::from(_mm512_test_epi32_mask(v, v)) << (16 * j);
            }
            let packed = _mm512_maskz_compress_epi8(mask, lanes);
            let indices = std::mem::transmute::<__m512i, [u8; 64]>(packed);
            for &i in &indices[..mask.count_ones() as usize] {
                let i = usize::from(i);
                let x = _mm512_set1_epi32(i32::from_le_bytes(block.as_chunks::<4>().0[i]));
                for (a, w) in acc.iter_mut().zip(rows[i].0.as_chunks::<64>().0) {
                    *a = _mm512_dpbusd_epi32(*a, x, _mm512_loadu_si512(w.as_ptr().cast()));
                }
            }
        }
        std::mem::transmute::<[__m512i; 2], [i32; 32]>(acc)
    }
}
