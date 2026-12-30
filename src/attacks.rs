//! Squares are rank-major, a0 = 0. Only the inner squares of a line can block it.
use crate::board::*;
use std::sync::LazyLock;

pub static TABLES: LazyLock<Tables> = LazyLock::new(Tables::new);
#[derive(Default, Clone)]
struct Leaper {
    mask: u128,
    legs: u64,
    #[cfg(target_arch = "x86_64")]
    pext: bool,
    targets: [u128; 16],
}
impl Leaper {
    #[inline(always)]
    fn index(&self, occ: u128) -> usize {
        let occ = occ & self.mask;
        let bits = occ as u64 | (occ >> 64) as u64;
        #[cfg(target_arch = "x86_64")]
        if self.pext {
            // SAFETY: enabled only after the BMI2 check in select_index.
            return unsafe { core::arch::x86_64::_pext_u64(bits, self.legs) as usize };
        }
        let mut m = self.legs;
        let mut i = 0;
        let mut b = 1;
        while m != 0 {
            i |= b * usize::from(bits & m.isolate_lowest_one() != 0);
            b *= 2;
            m &= m - 1;
        }
        i
    }
    fn init(&mut self, paths: &[(usize, usize)]) {
        for &(leg, _) in paths {
            self.mask |= bit(leg);
            self.legs |= 1 << (leg % 64);
        }
        for &(leg, t) in paths {
            let blocked = self.index(bit(leg));
            for (i, target) in self.targets.iter_mut().enumerate() {
                if i & blocked == 0 {
                    *target |= bit(t);
                }
            }
        }
    }
    #[inline(always)]
    fn get(&self, occ: u128) -> u128 {
        self.targets[self.index(occ)]
    }
}

pub struct Tables {
    ranks: Vec<[[u16; 2]; 128]>,
    files: Vec<[[u128; 2]; 256]>,
    fixed: Vec<[u128; 16]>,
    pawn_to: Vec<[u128; 2]>,
    horse: Vec<Leaper>,
    horse_to: Vec<Leaper>,
    elephant: Vec<Leaper>,
    index_method: &'static str,
    pub influence: [u128; 90],
    pub lines: [u128; 90],
    // Potential sources affected by a change of occupancy or victim on a square.
    // Each pair includes both destination and leg (horse/elephant).
    horse_sources: [u128; 90],
    elephant_sources: [u128; 90],
}
fn line(at: usize, len: usize, occ: usize, stride: usize) -> [u128; 2] {
    let mut result = [0; 2];
    for dir in [-1, 1] {
        let mut n = 0;
        let mut t = at as i32 + dir;
        while (0..len as i32).contains(&t) && n < 2 {
            result[n] |= bit(t as usize * stride);
            n += occ >> t & 1;
            t += dir;
        }
    }
    result
}
impl Tables {
    fn new() -> Self {
        let mut a = Self {
            ranks: (0..9)
                .map(|x| std::array::from_fn(|o| line(x, 9, o * 2, 1).map(|v| v as u16)))
                .collect(),
            files: (0..10)
                .map(|y| std::array::from_fn(|o| line(y, 10, o * 2, 9)))
                .collect(),
            fixed: vec![[0; 16]; 90],
            pawn_to: vec![[0; 2]; 90],
            horse: vec![Leaper::default(); 90],
            horse_to: vec![Leaper::default(); 90],
            elephant: vec![Leaper::default(); 90],
            index_method: "portable",
            influence: [0; 90],
            lines: [0; 90],
            horse_sources: [0; 90],
            elephant_sources: [0; 90],
        };
        for s in 0..90 {
            let mut paths = [vec![], vec![], vec![]];
            for t in 0..90 {
                let dx = (t % 9) as i32 - (s % 9) as i32;
                let dy = (t / 9) as i32 - (s / 9) as i32;
                let (x, y) = (dx.abs(), dy.abs());
                if s == t {
                    continue;
                }
                if dx * dy == 0 {
                    a.influence[s] |= bit(t);
                    a.lines[s] |= bit(t);
                }
                if x * y == 2 {
                    let leg = (s as i32 + dx / 2 + 9 * (dy / 2)) as usize;
                    let rev = (t as i32 - dx / 2 - 9 * (dy / 2)) as usize;
                    paths[0].push((leg, t));
                    paths[1].push((rev, t));
                    a.influence[s] |= bit(rev);
                    a.horse_sources[leg] |= bit(s);
                    a.horse_sources[t] |= bit(s);
                }
                if x == 2 && y == 2 && s / 45 == t / 45 {
                    paths[2].push(((s + t) / 2, t));
                    a.elephant_sources[(s + t) / 2] |= bit(s);
                    a.elephant_sources[t] |= bit(s);
                }
                for c in 0..2 {
                    if valid(K + 8 * c, s) && valid(K + 8 * c, t) {
                        if x + y == 1 {
                            a.fixed[s][K + 8 * c] |= bit(t);
                        }
                        if x * y == 1 {
                            a.fixed[s][A + 8 * c] |= bit(t);
                        }
                    }
                    if x == 0 && dy == 1 - 2 * c as i32 || x == 1 && y == 0 && s / 45 != c {
                        a.fixed[s][P + 8 * c] |= bit(t);
                        a.pawn_to[t][c] |= bit(s);
                    }
                }
            }
            a.horse[s].init(&paths[0]);
            a.horse_to[s].init(&paths[1]);
            a.elephant[s].init(&paths[2]);
        }
        #[cfg(target_arch = "x86_64")]
        a.select_index();
        a
    }
    pub fn index_method(&self) -> &'static str {
        self.index_method
    }
    #[cfg(target_arch = "x86_64")]
    fn select_index(&mut self) {
        use std::{hint::black_box, time::Instant};
        if !std::is_x86_feature_detected!("bmi2") {
            return;
        }
        // PEXT can be microcoded. Compare real horse/elephant table lookups,
        // independently of the neural network and before publishing TABLES.
        let mut times = [[0u128; 3]; 2];
        for (round, first) in [0, 1, 0].into_iter().enumerate() {
            for choice in [first, 1 - first] {
                for piece in self
                    .horse
                    .iter_mut()
                    .chain(&mut self.horse_to)
                    .chain(&mut self.elephant)
                {
                    piece.pext = choice == 1;
                }
                let start = Instant::now();
                for i in 1..=32u128 {
                    let occ = black_box(i * 0x4e25_8811_45a2_c901_1234_5678);
                    for piece in self
                        .horse
                        .iter()
                        .chain(&self.horse_to)
                        .chain(&self.elephant)
                    {
                        black_box(piece.get(occ));
                    }
                }
                times[choice][round] = start.elapsed().as_nanos();
            }
        }
        for samples in &mut times {
            samples.sort_unstable();
        }
        let pext = times[1][1] < times[0][1];
        for piece in self
            .horse
            .iter_mut()
            .chain(&mut self.horse_to)
            .chain(&mut self.elephant)
        {
            piece.pext = pext;
        }
        if pext {
            self.index_method = "BMI2-PEXT";
        }
    }
    #[inline]
    pub fn affected_sources(&self, b: &Board, s: usize) -> u128 {
        let both = |kind: usize| b.bb[kind] | b.bb[kind + 8];
        self.lines[s] & (both(R) | both(C))
            | self.horse_sources[s] & both(N)
            | self.elephant_sources[s] & both(B)
            | self.pawn_to[s][0] & b.bb[P]
            | self.pawn_to[s][1] & b.bb[P + 8]
            | (self.fixed[s][A] | self.fixed[s][A + 8]) & both(A)
            | (self.fixed[s][K] | self.fixed[s][K + 8]) & both(K)
    }
    #[inline(always)]
    fn sliders(&self, s: usize, occ: u128) -> [u128; 2] {
        let (x, y) = (s % 9, s / 9);
        let r = self.ranks[x][((occ >> (y * 9 + 1)) & 127) as usize];
        // Gather bits 0,9,...,63 into the high byte. Other products cannot overlap it.
        let file = (occ >> (9 + x)) as u64 & 0x8040201008040201;
        let f = self.files[y][(file.wrapping_mul(0x0101010101010101) >> 56) as usize];
        [
            f[0] << x | (r[0] as u128) << (9 * y),
            f[1] << x | (r[1] as u128) << (9 * y),
        ]
    }
    #[inline(always)]
    pub fn attacks(&self, p: usize, s: usize, occ: u128) -> u128 {
        match p & 7 {
            R => self.sliders(s, occ)[0],
            C => self.sliders(s, occ)[1],
            N => self.horse[s].get(occ),
            B => self.elephant[s].get(occ),
            _ => self.fixed[s][p],
        }
    }
    #[inline(always)]
    pub fn moves(&self, p: usize, s: usize, occ: u128) -> u128 {
        if p & 7 == C {
            let [r, c] = self.sliders(s, occ);
            r & !occ | c & occ
        } else {
            self.attacks(p, s, occ)
        }
    }
    #[inline(always)]
    pub fn checkers(&self, b: &Board, c: usize, k: usize, occ: u128) -> u128 {
        let them = (1 - c) * 8;
        let [r, can] = self.sliders(k, occ);
        (r & (b.bb[them + R] | b.bb[them + K]))
            | (can & b.bb[them + C])
            | (self.horse_to[k].get(occ) & b.bb[them + N])
            | (self.pawn_to[k][1 - c] & b.bb[them + P])
    }
    #[inline]
    pub fn horses_to(&self, t: usize, occ: u128) -> u128 {
        self.horse_to[t].get(occ)
    }
    #[inline]
    pub fn pawns_to(&self, t: usize, c: usize) -> u128 {
        self.pawn_to[t][c]
    }
    pub fn attackers(&self, b: &Board, t: usize, c: usize, occ: u128) -> u128 {
        let [r, can] = self.sliders(t, occ);
        let p = 8 * c;
        (r & b.bb[p + R]
            | can & b.bb[p + C]
            | self.horse_to[t].get(occ) & b.bb[p + N]
            | self.pawn_to[t][c] & b.bb[p + P]
            | self.elephant[t].get(occ) & b.bb[p + B]
            | self.fixed[t][p + A] & b.bb[p + A]
            | self.fixed[t][p + K] & b.bb[p + K])
            & occ
    }
}
