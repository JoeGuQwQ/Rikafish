//! Time only the interchangeable affine kernels. Accumulator layout remains
//! fixed for the binary; the selected function is shared by all workers.
use super::{Affine, Board, Evaluator, Network, kernels};
use std::{hint::black_box, time::Instant};

type Dot = unsafe fn(&Affine, &[u8]) -> [i32; 32];

#[derive(Clone, Copy)]
pub(super) struct Backend {
    name: &'static str,
    dot: Dot,
}

impl Backend {
    pub const SCALAR: Self = Self {
        name: "scalar",
        dot: kernels::dot_scalar,
    };

    #[inline]
    pub fn apply(self, layer: &Affine, input: &[u8]) -> [i32; 32] {
        // SAFETY: only available() constructs non-scalar backends, after
        // checking the exact target features required by each function.
        unsafe { (self.dot)(layer, input) }
    }
}

fn available() -> Vec<Backend> {
    let mut list = Vec::with_capacity(10);
    list.push(Backend::SCALAR);
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        #[cfg(target_arch = "x86")]
        if std::is_x86_feature_detected!("mmx") {
            list.push(Backend {
                name: "MMX",
                dot: super::x86::mmx,
            });
        }
        if std::is_x86_feature_detected!("sse2") {
            list.push(Backend {
                name: "SSE2",
                dot: super::x86::sse2,
            });
        }
        if std::is_x86_feature_detected!("ssse3") {
            list.push(Backend {
                name: "SSSE3",
                dot: kernels::dot_ssse3,
            });
        }
        if std::is_x86_feature_detected!("ssse3")
            && std::is_x86_feature_detected!("sse4.1")
            && std::is_x86_feature_detected!("popcnt")
        {
            list.push(Backend {
                name: "SSE4.1-POPCNT",
                dot: super::x86::sse41,
            });
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        if std::is_x86_feature_detected!("avx2") {
            list.push(Backend {
                name: "AVX2",
                dot: kernels::dot_avx2,
            });
            if std::is_x86_feature_detected!("avxvnni") {
                list.push(Backend {
                    name: "AVX-VNNI",
                    dot: kernels::dot_vnni,
                });
            }
        }
        if std::is_x86_feature_detected!("avx512f") && std::is_x86_feature_detected!("avx512bw") {
            list.push(Backend {
                name: "AVX512",
                dot: super::x86::avx512,
            });
            if std::is_x86_feature_detected!("avx512vnni") {
                list.push(Backend {
                    name: "AVX512-VNNI",
                    dot: kernels::dot_vnni512,
                });
                if std::is_x86_feature_detected!("avx512vbmi2")
                    && std::is_x86_feature_detected!("popcnt")
                {
                    list.push(Backend {
                        name: "AVX512-ICL",
                        dot: super::x86::icl,
                    });
                }
            }
        }
    }
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("neon") {
        list.push(Backend {
            name: "NEON",
            dot: kernels::dot_neon,
        });
        if std::arch::is_aarch64_feature_detected!("dotprod") {
            list.push(Backend {
                name: "NEON-DotProd",
                dot: kernels::dot_arm,
            });
        }
    }
    #[cfg(all(
        target_arch = "arm",
        target_endian = "little",
        any(target_os = "linux", target_os = "android")
    ))]
    if super::other::hwcap() & (1 << 12) != 0 {
        list.push(Backend {
            name: "NEON",
            dot: super::other::neon32,
        });
    }
    #[cfg(target_arch = "loongarch64")]
    {
        use super::other;
        if std::arch::is_loongarch_feature_detected!("lsx") {
            list.push(Backend {
                name: "LSX",
                dot: other::lsx,
            });
        }
        if std::arch::is_loongarch_feature_detected!("lasx") {
            list.push(Backend {
                name: "LASX",
                dot: other::lasx,
            });
        }
    }
    #[cfg(all(target_arch = "riscv64", target_os = "linux"))]
    if super::other::has_rvv() {
        list.push(Backend {
            name: "RVV",
            dot: super::other::rvv,
        });
    }
    #[cfg(all(target_arch = "powerpc64", target_os = "linux"))]
    {
        use super::other;
        let cap = other::hwcap();
        if cap & (1 << 28) != 0 {
            list.push(Backend {
                name: "AltiVec",
                dot: other::power::<false>,
            });
            if cap & (1 << 7) != 0 {
                list.push(Backend {
                    name: "VSX",
                    dot: other::power::<true>,
                });
            }
        }
    }
    #[cfg(all(target_arch = "wasm32", target_feature = "simd128"))]
    {
        use super::other;
        list.push(Backend {
            name: "WASM-SIMD128",
            dot: other::wasm::<false>,
        });
        #[cfg(target_feature = "relaxed-simd")]
        list.push(Backend {
            name: "WASM-Relaxed-SIMD",
            dot: other::wasm::<true>,
        });
    }
    list
}

pub(super) fn select(net: &Network) -> (Backend, String) {
    let mut candidates = available();
    if candidates.len() == 1 {
        return (
            Backend::SCALAR,
            format!(
                "selected scalar (only available backend); move index {}",
                crate::attacks::TABLES.index_method()
            ),
        );
    }
    // Prepare actual sparse activations outside the timed loop. Do not touch
    // search histories, transposition tables or the game clock.
    let mut eval = Evaluator::default();
    let cases: Vec<_> = include_str!("../../tests/positions.fen")
        .lines()
        .take(8)
        .map(|fen| {
            let b = Board::parse(fen).expect("built-in benchmark position");
            let stack = &net.stacks[eval.prepare_input(&b, net, 0)];
            let first = kernels::dot_scalar(&stack.first, &eval.input);
            let mut hidden = [0; 64];
            kernels::activate::<7, 5>(&first, &mut hidden);
            let second = kernels::dot_scalar(&stack.second, &hidden);
            (stack, eval.input, first, hidden, second)
        })
        .collect();
    let mut report = Vec::new();
    candidates.retain(|&backend| {
        let valid = cases.iter().all(|(stack, input, first, hidden, second)| {
            backend.apply(&stack.first, input) == *first
                && backend.apply(&stack.second, hidden) == *second
        });
        if !valid {
            report.push(format!("{} rejected (dot product mismatch)", backend.name));
        }
        valid
    });
    const ROUNDS: usize = 5;
    const REPEATS: usize = 32;
    let mut samples = vec![[0u128; ROUNDS]; candidates.len()];
    // Columns are rounds; rows must be visited in a different order each time.
    #[allow(clippy::needless_range_loop)]
    for round in 0..ROUNDS {
        // Rotate the order to reduce bias from CPU frequency changes.
        for i in 0..candidates.len() {
            let idx = (i + round) % candidates.len();
            let backend = candidates[idx];
            let start = Instant::now();
            for _ in 0..REPEATS {
                for (stack, input, ..) in &cases {
                    black_box(Evaluator::propagate(stack, black_box(input), backend));
                }
            }
            samples[idx][round] = start.elapsed().as_nanos();
        }
    }
    let mut best = (u128::MAX, Backend::SCALAR);
    for (backend, mut times) in candidates.into_iter().zip(samples) {
        times.sort_unstable();
        let median = times[ROUNDS / 2];
        let ns = median / (REPEATS * cases.len()) as u128;
        report.push(format!("{} {ns} ns", backend.name));
        if median < best.0 {
            best = (median, backend);
        }
    }
    (
        best.1,
        format!(
            "{}; selected {}; move index {}",
            report.join(", "),
            best.1.name,
            crate::attacks::TABLES.index_method()
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nnue::{Column, WIDTH};

    #[test]
    fn detected_kernels_match_all_scalar_lanes() {
        for width in [64, WIDTH] {
            let layer = Affine {
                bias: std::array::from_fn(|i| if i % 2 == 0 { i32::MAX } else { i32::MIN }),
                weights: (0..width / 4)
                    .map(|j| Column(std::array::from_fn(|i| (i * 73 + j * 17) as i8)))
                    .collect(),
            };
            let mut input = vec![127; width];
            for stride in [1, 3, 7] {
                for (i, group) in input.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    if i % stride != 0 {
                        group.fill(0);
                    } else if stride > 1 {
                        group.copy_from_slice(&[0, 1, (i % 128) as u8, 127]);
                    }
                }
                let expected = kernels::dot_scalar(&layer, &input);
                for backend in available() {
                    assert_eq!(backend.apply(&layer, &input), expected, "{}", backend.name);
                }
            }
        }
    }
}
