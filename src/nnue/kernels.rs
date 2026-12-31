use super::{Affine, Delta, Row, WIDTH};

// The network layout must agree with both update and transform, independent
// of which affine kernel wins the startup benchmark. This check is cached
// process-wide and constant-folds in builds targeting AVX2 directly.
#[cfg(target_arch = "x86_64")]
#[inline]
fn avx2_layout() -> bool {
    std::is_x86_feature_detected!("avx2")
}

// AVX2: interleaving 2 byte rows yields lanes 0..7,16..23,8..15,24..31.
// Permute the bias only; the final pack naturally undoes this permutation.
#[cfg(target_arch = "x86_64")]
pub(super) fn prepare(bias: &mut [i16; WIDTH], weights: &mut [u8]) {
    if !avx2_layout() {
        return;
    }
    for block in bias.as_chunks_mut::<32>().0 {
        block[8..24].rotate_left(8);
    }
    for x in weights {
        *x ^= 128;
    }
}
#[cfg(not(target_arch = "x86_64"))]
pub(super) fn prepare(_bias: &mut [i16; WIDTH], _weights: &mut [u8]) {}

#[inline]
pub(super) fn activate<const SHIFT: i32, const SQ_SHIFT: i32>(
    data: &[i32; 32],
    out: &mut [u8; 64],
) {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
    // SAFETY: loads span exactly 32 i32s, stores exactly 64 bytes. Packed
    // lanes [0,2,1,3] are restored to their logical order by the final shuffle.
    unsafe {
        use std::arch::x86_64::*;
        let load = |j| _mm256_loadu_si256(data.as_ptr().add(j).cast());
        let a = _mm256_packs_epi32(load(0), load(8));
        let b = _mm256_packs_epi32(load(16), load(24));
        let square = |x| _mm256_srli_epi16::<SQ_SHIFT>(_mm256_mulhi_epi16(x, x));
        let sq = _mm256_packs_epi16(square(a), square(b));
        let linear = _mm256_max_epi8(
            _mm256_setzero_si256(),
            _mm256_packs_epi16(_mm256_srai_epi16::<SHIFT>(a), _mm256_srai_epi16::<SHIFT>(b)),
        );
        let order = _mm256_setr_epi32(0, 4, 1, 5, 2, 6, 3, 7);
        _mm256_storeu_si256(
            out.as_mut_ptr().cast(),
            _mm256_permutevar8x32_epi32(sq, order),
        );
        _mm256_storeu_si256(
            out.as_mut_ptr().add(32).cast(),
            _mm256_permutevar8x32_epi32(linear, order),
        );
    }
    #[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
    for (i, &x) in data.iter().enumerate() {
        let x = x.clamp(-32768, 32767);
        out[i] = (((x * x) >> (SHIFT * 2 + 7)).min(127)) as u8;
        out[i + 32] = (x >> SHIFT).clamp(0, 127) as u8;
    }
}

#[inline]
pub(super) fn output(input: &[u8; 128], weights: &[i8; 128]) -> i32 {
    #[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
    // SAFETY: four complete 32-byte loads from each array. Products of two
    // activations (0..127) by signed weights fit even the AVX2 i16 pair sum.
    unsafe {
        use std::arch::x86_64::*;
        let mut acc = _mm256_setzero_si256();
        for i in (0..128).step_by(32) {
            let x = _mm256_loadu_si256(input.as_ptr().add(i).cast());
            let w = _mm256_loadu_si256(weights.as_ptr().add(i).cast());
            #[cfg(target_feature = "avxvnni")]
            {
                acc = _mm256_dpbusd_avx_epi32(acc, x, w);
            }
            #[cfg(not(target_feature = "avxvnni"))]
            {
                acc = _mm256_add_epi32(
                    acc,
                    _mm256_madd_epi16(_mm256_maddubs_epi16(x, w), _mm256_set1_epi16(1)),
                );
            }
        }
        std::mem::transmute::<__m256i, [i32; 8]>(acc)
            .into_iter()
            .sum()
    }
    #[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
    input
        .iter()
        .zip(weights)
        .map(|(&x, &w)| x as i32 * w as i32)
        .sum()
}

#[inline]
pub(super) fn transform(a: &[i16; WIDTH], out: &mut [u8; 512]) {
    #[cfg(target_arch = "x86_64")]
    if avx2_layout() {
        // SAFETY: the layout check verifies AVX2 support.
        return unsafe { transform_avx2(a, out) };
    }
    for i in 0..512 {
        let x = a[i].clamp(0, 255) as u16;
        let y = a[i + 512].clamp(0, 255) as u16;
        out[i] = ((x * y) >> 9) as u8;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn transform_avx2(a: &[i16; WIDTH], out: &mut [u8; 512]) {
    // SAFETY: each iteration reads 32 words within each 512-word half and
    // stores 32 bytes within `out`.
    unsafe {
        use std::arch::x86_64::*;
        let max = _mm256_set1_epi16(255);
        for i in (0..512).step_by(32) {
            let load = |j| _mm256_loadu_si256(a.as_ptr().add(j).cast());
            let product = |j| {
                let x = _mm256_max_epi16(_mm256_setzero_si256(), _mm256_min_epi16(max, load(j)));
                let y = _mm256_min_epi16(max, load(j + 512));
                // packus clamps negative products. For positive y, the signed
                // high word of (x << 7) * y exactly equals (x * y) >> 9.
                _mm256_mulhi_epi16(_mm256_slli_epi16(x, 7), y)
            };
            let packed = _mm256_packus_epi16(product(i), product(i + 16));
            _mm256_storeu_si256(out.as_mut_ptr().add(i).cast(), packed);
        }
    }
}

// Process 128 lanes per tile, applying every dirty row before the only store.
// The two sums must not alias, including on repeated evaluation of the same ply.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline(never)]
unsafe fn update_avx2(seed: &[i16; WIDTH], a: &mut [i16; WIDTH], rows: &[Row], d: &Delta) {
    use std::arch::x86_64::*;
    static ZERO: Row = Row([-128; WIDTH]);
    let count = d.end - d.begin;
    let removed = 128 - d.begin;
    let padded = (count + 1) & !1;
    // The usual incremental change needs only a few row pointers. Keep the
    // full buffer for refreshes, but avoid touching 2 KiB for every view.
    let mut small;
    let mut large;
    let active: &mut [&Row] = if padded <= 32 {
        small = [&ZERO; 32];
        &mut small
    } else {
        large = [&ZERO; 256];
        &mut large
    };
    for (out, &idx) in active[..count].iter_mut().zip(&d.rows[d.begin..d.end]) {
        *out = &rows[idx];
    }
    let pairs = active[..padded].as_chunks::<2>().0;
    // Each pair is (--), (-+) or (++). Starting at d.begin indexes a
    // compact sign table whose only transition is the midpoint at 128.
    static SIGNS: [i16; 257] = {
        let mut table = [0x0101; 257];
        let mut i = 0;
        while i < 127 {
            table[i] = -1;
            i += 1;
        }
        table[127] = 0x01ff;
        table
    };
    let signs = &SIGNS[d.begin..d.begin + padded];
    // Unsigned row data = original value + 128. Signed coefficients of ±1
    // have pair sums in [-510,510], hence maddubs never saturates. Remove the
    // combined offset once per lane, including the padded zero row.
    let offset = (2 * removed as i16 - padded as i16) * 128;
    // SAFETY: the caller verified AVX2 support. Every pointer in `pairs`
    // addresses a live, aligned, 1024-byte Row, and tile offsets stay in bounds.
    unsafe {
        let bias = _mm256_set1_epi16(offset);
        for j in (0..WIDTH).step_by(128) {
            let mut block: [__m256i; 8] = std::array::from_fn(|k| {
                _mm256_add_epi16(
                    bias,
                    _mm256_loadu_si256(seed.as_ptr().add(j + 16 * k).cast()),
                )
            });
            for ([lhs, rhs], coeff) in pairs.iter().zip(signs.as_chunks::<2>().0) {
                let sign = _mm256_set1_epi16(coeff[0]);
                for k in 0..4 {
                    let l = _mm256_load_si256(lhs.0.as_ptr().add(j + k * 32).cast());
                    let r = _mm256_load_si256(rhs.0.as_ptr().add(j + k * 32).cast());
                    block[k * 2] = _mm256_add_epi16(
                        block[k * 2],
                        _mm256_maddubs_epi16(_mm256_unpacklo_epi8(l, r), sign),
                    );
                    block[k * 2 + 1] = _mm256_add_epi16(
                        block[k * 2 + 1],
                        _mm256_maddubs_epi16(_mm256_unpackhi_epi8(l, r), sign),
                    );
                }
            }
            for (k, x) in block.iter().enumerate() {
                _mm256_storeu_si256(a.as_mut_ptr().add(j + 16 * k).cast(), *x);
            }
        }
    }
}

#[inline]
pub(super) fn update(seed: &[i16; WIDTH], a: &mut [i16; WIDTH], rows: &[Row], d: &Delta) {
    #[cfg(target_arch = "x86_64")]
    if avx2_layout() {
        // SAFETY: AVX2 is available and `prepare` used the same layout.
        return unsafe { update_avx2(seed, a, rows, d) };
    }
    update_scalar(seed, a, rows, d);
}

#[inline]
fn update_scalar(seed: &[i16; WIDTH], a: &mut [i16; WIDTH], rows: &[Row], d: &Delta) {
    let add = &d.rows[128..d.end];
    let sub = &d.rows[d.begin..128];
    let pairs = add.len().min(sub.len());
    // A move usually changes both sets. Fold the seed into the first pair
    // instead of copying 2 KiB per perspective and immediately rewriting it.
    if pairs == 0 {
        *a = *seed;
    } else {
        let plus = &rows[add[0]].0;
        let minus = &rows[sub[0]].0;
        for j in 0..WIDTH {
            a[j] = seed[j].wrapping_add(plus[j] as i16 - minus[j] as i16);
        }
    }
    for i in 1..pairs {
        let plus = &rows[add[i]].0;
        let minus = &rows[sub[i]].0;
        for j in 0..WIDTH {
            a[j] = a[j].wrapping_add(plus[j] as i16 - minus[j] as i16);
        }
    }
    for &r in &add[pairs..] {
        apply_single::<true>(a, &rows[r]);
    }
    for &r in &sub[pairs..] {
        apply_single::<false>(a, &rows[r]);
    }
}

#[inline(always)]
fn apply_single<const ADD: bool>(a: &mut [i16; WIDTH], row: &Row) {
    #[cfg(all(target_arch = "aarch64", target_vendor = "apple"))]
    const TILE: usize = 128;
    #[cfg(not(all(target_arch = "aarch64", target_vendor = "apple")))]
    const TILE: usize = WIDTH;
    for start in (0..WIDTH).step_by(TILE) {
        #[cfg(all(target_arch = "aarch64", target_vendor = "apple"))]
        if let Some(next) = row.0.get(start + 2 * TILE) {
            // SAFETY: PRFM is an AArch64 hint; next is inside this weight row.
            unsafe {
                std::arch::asm!("prfm pldl1keep, [{addr}]", addr = in(reg) next,
                    options(readonly, nostack, preserves_flags));
            }
        }
        for (sum, &w) in a[start..start + TILE]
            .iter_mut()
            .zip(&row.0[start..start + TILE])
        {
            *sum = if ADD {
                sum.wrapping_add(i16::from(w))
            } else {
                sum.wrapping_sub(i16::from(w))
            };
        }
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
#[test]
fn runtime_accumulator_matches_scalar() {
    if !avx2_layout() {
        return;
    }
    let seed = std::array::from_fn(|i| (i * 131 + 19) as i16);
    let rows: Vec<_> = (0..40)
        .map(|i| Row(std::array::from_fn(|j| (i * 29 + j * 13) as i8)))
        .collect();
    let mut packed = rows.clone();
    let mut bias = seed;
    let mut weights: Vec<u8> = rows.iter().flat_map(|r| r.0.map(|v| v as u8)).collect();
    prepare(&mut bias, &mut weights);
    for (row, bytes) in packed.iter_mut().zip(weights.as_chunks::<WIDTH>().0) {
        row.0 = bytes.map(|v| v as i8);
    }
    // Odd lengths need a padded row. Exercise both pointer buffers and
    // the transition from removed to added rows within a pair.
    for (remove, add) in [(0, 0), (0, 1), (1, 0), (1, 1), (3, 2), (16, 16), (17, 22)] {
        let mut delta = Delta::default();
        delta.begin -= remove;
        delta.end += add;
        for (i, slot) in delta.rows[delta.begin..delta.end].iter_mut().enumerate() {
            *slot = i;
        }
        let mut expected = [0; WIDTH];
        let mut actual = [0; WIDTH];
        update_scalar(&seed, &mut expected, &rows, &delta);
        update(&bias, &mut actual, &packed, &delta);
        let mut out = [0; WIDTH / 2];
        transform(&actual, &mut out);
        for (i, &value) in out.iter().enumerate() {
            let x = expected[i].clamp(0, 255) as u16;
            let y = expected[i + WIDTH / 2].clamp(0, 255) as u16;
            assert_eq!(value, ((x * y) >> 9) as u8);
        }
        prepare(&mut expected, &mut []);
        assert_eq!(actual, expected);
    }
}

pub(super) fn dot_scalar(layer: &Affine, input: &[u8]) -> [i32; 32] {
    let mut out = layer.bias;
    for (xs, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
        if *xs == [0; 4] {
            continue;
        }
        for (v, w) in out.iter_mut().zip(row.0.as_chunks::<4>().0) {
            for i in 0..4 {
                *v = v.wrapping_add(xs[i] as i32 * w[i] as i32);
            }
        }
    }
    out
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[target_feature(enable = "ssse3")]
pub(super) unsafe fn dot_ssse3(layer: &Affine, input: &[u8]) -> [i32; 32] {
    #[cfg(target_arch = "x86")]
    use std::arch::x86::*;
    #[cfg(target_arch = "x86_64")]
    use std::arch::x86_64::*;
    // SAFETY: each group covers a full 128-byte row. As in AVX2, two
    // products of a 7-bit activation and a signed byte always fit in i16.
    unsafe {
        let mut acc: [__m128i; 8] = std::mem::transmute(layer.bias);
        for (group, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
            if *group == [0; 4] {
                continue;
            }
            let x = _mm_set1_epi32(i32::from_le_bytes(*group));
            for (a, chunk) in acc.iter_mut().zip(row.0.as_chunks::<16>().0) {
                let w = _mm_loadu_si128(chunk.as_ptr().cast());
                let pairs = _mm_maddubs_epi16(x, w);
                *a = _mm_add_epi32(*a, _mm_madd_epi16(pairs, _mm_set1_epi16(1)));
            }
        }
        std::mem::transmute::<[__m128i; 8], [i32; 32]>(acc)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
pub(super) unsafe fn dot_avx2(layer: &Affine, input: &[u8]) -> [i32; 32] {
    use std::arch::x86_64::*;
    // SAFETY: four unaligned 32-byte accesses cover each 128-byte row and
    // the 32 i32 outputs. With inputs <= 127, paired products fit in i16.
    unsafe {
        let mut acc: [__m256i; 4] = std::mem::transmute(layer.bias);
        let mut accumulate = |v: i32, row: &[i8; 128]| {
            let x = _mm256_set1_epi32(v);
            for (i, a) in acc.iter_mut().enumerate() {
                let w = _mm256_loadu_si256(row.as_ptr().add(i * 32).cast());
                *a = _mm256_add_epi32(
                    *a,
                    _mm256_madd_epi16(_mm256_maddubs_epi16(x, w), _mm256_set1_epi16(1)),
                );
            }
        };
        // First layer: gather nonzero groups eight at a time. Each lane is
        // a positive i32 or zero because input bytes are at most 127.
        if input.len() == WIDTH {
            for (chunk, rows) in input
                .as_chunks::<256>()
                .0
                .iter()
                .zip(layer.weights.as_chunks::<64>().0)
            {
                let mut mask = 0u64;
                for (j, bytes) in chunk.as_chunks::<32>().0.iter().enumerate() {
                    let data = _mm256_loadu_si256(bytes.as_ptr().cast());
                    let lanes = _mm256_movemask_ps(_mm256_castsi256_ps(_mm256_cmpgt_epi32(
                        data,
                        _mm256_setzero_si256(),
                    )));
                    mask |= (lanes as u64) << (8 * j);
                }
                while mask != 0 {
                    let i = mask.trailing_zeros() as usize;
                    mask &= mask - 1;
                    accumulate(i32::from_le_bytes(chunk.as_chunks::<4>().0[i]), &rows[i].0);
                }
            }
        } else {
            for (group, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
                accumulate(i32::from_le_bytes(*group), &row.0);
            }
        }
        std::mem::transmute::<[__m256i; 4], [i32; 32]>(acc)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,avxvnni")]
pub(super) unsafe fn dot_vnni(layer: &Affine, input: &[u8]) -> [i32; 32] {
    use std::arch::x86_64::*;
    // In-register index compaction: the low popcount(mask) bytes give the
    // positions of all non-zero 4-byte groups inside a single AVX2 register.
    static LUT: [u64; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let mut bits = i;
            let mut shift = 0;
            while bits != 0 {
                table[i] |= (bits.trailing_zeros() as u64) << shift;
                bits &= bits - 1;
                shift += 8;
            }
            i += 1;
        }
        table
    };
    let groups = input.as_chunks::<4>().0;
    assert_eq!(groups.len(), layer.weights.len());
    // SAFETY: Each input vector and weight row is a complete fixed-sized
    // slice. For block i, at most i*8 indices have already been emitted,
    // leaving room for the 8-byte store even for a fully dense input.
    unsafe {
        let mut a: [__m256i; 4] = std::mem::transmute(layer.bias);
        let mut b = [_mm256_setzero_si256(); 4];
        let apply = |acc: &mut [__m256i; 4], i: usize| {
            let x = _mm256_set1_epi32(i32::from_le_bytes(groups[i]));
            let row = &layer.weights[i].0;
            for (k, total) in acc.iter_mut().enumerate() {
                *total = _mm256_dpbusd_avx_epi32(
                    *total,
                    x,
                    _mm256_loadu_si256(row.as_ptr().add(32 * k).cast()),
                );
            }
        };
        if input.len() == WIDTH {
            let mut indices = [0u8; 256];
            let mut count = 0;
            for (i, chunk) in input.as_chunks::<32>().0.iter().enumerate() {
                let data = _mm256_loadu_si256(chunk.as_ptr().cast());
                let mask = _mm256_movemask_ps(_mm256_castsi256_ps(_mm256_cmpgt_epi32(
                    data,
                    _mm256_setzero_si256(),
                ))) as usize;
                let packed = LUT[mask] + i as u64 * 0x0808080808080808;
                indices
                    .as_mut_ptr()
                    .add(count)
                    .cast::<u64>()
                    .write_unaligned(packed);
                count += mask.count_ones() as usize;
            }
            let (pairs, tail) = indices[..count].as_chunks::<2>();
            for &[i, j] in pairs {
                apply(&mut a, usize::from(i));
                apply(&mut b, usize::from(j));
            }
            if let Some(&i) = tail.first() {
                apply(&mut a, usize::from(i));
            }
        } else {
            debug_assert_eq!(input.len(), 64);
            for i in (0..16).step_by(2) {
                apply(&mut a, i);
                apply(&mut b, i + 1);
            }
        }
        for k in 0..4 {
            a[k] = _mm256_add_epi32(a[k], b[k]);
        }
        std::mem::transmute::<[__m256i; 4], [i32; 32]>(a)
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512vnni")]
pub(super) unsafe fn dot_vnni512(layer: &Affine, input: &[u8]) -> [i32; 32] {
    use std::arch::x86_64::*;
    // SAFETY: two 64-byte chunks cover all 32 outputs of each column.
    unsafe {
        let mut acc: [__m512i; 2] = std::mem::transmute(layer.bias);
        for (group, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
            if *group == [0; 4] {
                continue;
            }
            let x = _mm512_set1_epi32(i32::from_le_bytes(*group));
            for (a, chunk) in acc.iter_mut().zip(row.0.as_chunks::<64>().0) {
                let w = _mm512_loadu_si512(chunk.as_ptr().cast());
                *a = _mm512_dpbusd_epi32(*a, x, w);
            }
        }
        std::mem::transmute::<[__m512i; 2], [i32; 32]>(acc)
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
pub(super) unsafe fn dot_neon(layer: &Affine, input: &[u8]) -> [i32; 32] {
    use std::arch::aarch64::*;
    // SAFETY: each chunk holds four groups; widening precedes summation.
    unsafe {
        let mut acc: [int32x4_t; 8] = std::mem::transmute(layer.bias);
        for (group, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
            if *group == [0; 4] {
                continue;
            }
            let x = vreinterpret_s8_s32(vdup_n_s32(i32::from_ne_bytes(*group)));
            for (a, chunk) in acc.iter_mut().zip(row.0.as_chunks::<16>().0) {
                let w = vld1q_s8(chunk.as_ptr());
                let lo = vpaddlq_s16(vmull_s8(x, vget_low_s8(w)));
                let hi = vpaddlq_s16(vmull_s8(x, vget_high_s8(w)));
                *a = vaddq_s32(*a, vpaddq_s32(lo, hi));
            }
        }
        std::mem::transmute::<[int32x4_t; 8], [i32; 32]>(acc)
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon,dotprod")]
pub(super) unsafe fn dot_arm(layer: &Affine, input: &[u8]) -> [i32; 32] {
    use std::arch::aarch64::*;
    // SAFETY: activations are 0..=127 so signed dot products are exact.
    // Each 16-byte chunk provides four complete output groups.
    unsafe {
        let mut acc: [int32x4_t; 8] = std::mem::transmute(layer.bias);
        for (group, row) in input.as_chunks::<4>().0.iter().zip(&layer.weights) {
            if *group == [0; 4] {
                continue;
            }
            let x = vreinterpretq_s8_s32(vdupq_n_s32(i32::from_ne_bytes(*group)));
            for (a, chunk) in acc.iter_mut().zip(row.0.as_chunks::<16>().0) {
                *a = vdotq_s32(*a, x, vld1q_s8(chunk.as_ptr()));
            }
        }
        std::mem::transmute::<[int32x4_t; 8], [i32; 32]>(acc)
    }
}
