//! Feature numbering follows Pikafish K6H4 and FullThreats (see UPSTREAM.md).
use crate::{attacks::TABLES, board::*};
use std::sync::LazyLock;
pub const THREATS: usize = 45547;
pub const PLANE: usize = 689;
pub const ROWS: usize = THREATS + 24 * PLANE;
const NONE: u16 = u16::MAX;
const PAIRS: [u16; 16] = [
    0, 0x7efe, 0x3a2e, 0x7efe, 0x7c78, 0x7efe, 0x3afa, 0, 0, 0xfe7e, 0xae3a, 0xfe7e, 0x787c,
    0xfe7e, 0xfa3a, 0x6c38,
];
struct Features {
    psq: [[u16; 90]; 16],
    // Four file/rank flips per physical edge; both perspectives share one load.
    threat: Vec<[u16; 4]>,
    map: [[usize; 90]; 4],
}
static FEATURES: LazyLock<Features> = LazyLock::new(Features::new);
fn id(p: usize, s: usize, t: usize, q: usize) -> usize {
    ((p * 90 + s) * 90 + t) * 16 + q
}
// Generated at compile time so move-making does not initialize network tables.
pub(crate) static MIRROR: [[i64; 90]; 16] = {
    let mut table = [[0; 90]; 16];
    let mut i = 0;
    while i < 16 * 90 {
        table[i / 90][i % 90] = encoding(i / 90, i % 90);
        i += 1;
    }
    table
};
const fn encoding(p: usize, s: usize) -> i64 {
    let (x, y) = (s % 9, if p < 8 { s / 9 } else { 9 - s / 9 });
    let k = p & 7;
    if x == 4 || k == K || k == 0 {
        return 0;
    }
    let f = if x < 4 { x } else { 8 - x };
    let n = (3 - f) * 10 + y;
    let v = match k {
        A => y / 2,
        B => {
            if f == 0 {
                2
            } else {
                y / 4
            }
        }
        P => 82 * n + n * n % 41,
        _ => n,
    };
    let (a, b) = [
        (0, 0),
        (44, 0),
        (60, 38),
        (47, 7),
        (53, 21),
        (50, 14),
        (57, 35),
        (0, 0),
    ][k];
    let v = (1i64 << a) | ((v as i64) << b);
    if x < 4 { v } else { -v }
}
impl Features {
    fn new() -> Self {
        let mut f = Self {
            psq: [[NONE; 90]; 16],
            threat: vec![[NONE; 4]; 16 * 90 * 90 * 16],
            map: std::array::from_fn(|i| {
                std::array::from_fn(|s| {
                    (if i & 1 == 1 { 9 - s / 9 } else { s / 9 }) * 9
                        + if i & 2 == 2 { 8 - s % 9 } else { s % 9 }
                })
            }),
        };
        let mut n = 0;
        let mut t_count = 0;
        let allowed = |p, s| valid(p, s) && !(p == K && s % 9 == 5);
        for (p, &pairs) in PAIRS.iter().enumerate() {
            for s in 0..90 {
                if !allowed(p, s) {
                    continue;
                }
                f.psq[p][s] = n;
                n += 1;
                let targets = if p & 7 == C {
                    TABLES.attacks(R, s, 0)
                        & !(bit(s) << 1 | bit(s) >> 1 | bit(s) << 9 | bit(s) >> 9)
                } else {
                    TABLES.attacks(p, s, 0)
                };
                for q in 1..16 {
                    if pairs >> q & 1 == 0 {
                        continue;
                    }
                    let mut bb = targets;
                    while bb != 0 {
                        let t = pop(&mut bb);
                        if !allowed(q, t) {
                            continue;
                        }
                        // Only one directed edge survives for necessarily reciprocal attacks.
                        let same = p & 7 == q & 7
                            && p & 7 != N
                            && (p & 7 != P
                                || (p == q && s / 9 == t / 9)
                                || (p != q && s % 9 == t % 9));
                        if !same || s > t {
                            for flip in 0..4 {
                                let swap = (flip & 1) * 8;
                                let map = &f.map[flip];
                                f.threat[id(p ^ swap, map[s], map[t], q ^ swap)][flip] = t_count;
                            }
                            t_count += 1;
                        }
                    }
                }
            }
        }
        assert_eq!(n as usize, PLANE);
        assert_eq!(t_count as usize, THREATS);
        f
    }
}

pub fn counts(b: &Board, c: usize) -> (usize, usize) {
    let p = c * 8;
    (
        b.bb[p + R].count_ones() as usize,
        (b.bb[p + N] | b.bb[p + C]).count_ones() as usize,
    )
}
pub fn stack(b: &Board) -> usize {
    let (r, a) = counts(b, b.side);
    let (s, d) = counts(b, 1 - b.side);
    let total = a + d;
    if r == s {
        r * 8 + usize::from(a == d) * 4 + (total / 2).min(3)
    } else {
        let base = match (r, s) {
            (2, 1) => 24,
            (1, 2) => 26,
            (_, 0) => 28,
            _ => 30,
        };
        base + usize::from(total >= 4)
    }
}

/// Shared by the two perspectives. The cache can be updated from an arbitrary
/// previous position, including after undo, null moves and skipped evaluations.
#[derive(Clone)]
pub struct Active {
    board: Board,
    views: [View; 2],
    initialized: bool,
}
impl Default for Active {
    fn default() -> Self {
        Self {
            board: Board::start(),
            views: [View { flip: 0, base: 0 }; 2],
            initialized: false,
        }
    }
}
// A position has at most 32 PSQ + 83 attack features per orientation.
// Grow removals down and additions up so the SIMD kernel consumes one slice.
pub struct Delta {
    pub reset: bool,
    pub rows: [usize; 257],
    pub begin: usize,
    pub end: usize,
}
impl Default for Delta {
    fn default() -> Self {
        Self {
            reset: true,
            rows: [0; 257],
            begin: 128,
            end: 128,
        }
    }
}
impl Delta {
    #[inline(always)]
    fn push<const ADD: bool>(&mut self, row: usize) {
        if ADD {
            self.rows[self.end] = row;
            self.end += 1;
        } else {
            self.begin -= 1;
            self.rows[self.begin] = row;
        }
    }
    #[inline(always)]
    fn threat<const ADD: bool>(&mut self, row: u16) {
        let take = usize::from(row != NONE);
        if ADD {
            self.rows[self.end] = usize::from(row);
            self.end += take;
        } else {
            self.rows[self.begin - 1] = usize::from(row);
            self.begin -= take;
        }
    }
}
#[derive(PartialEq, Eq, Clone, Copy)]
pub(super) struct View {
    flip: usize,
    base: usize,
}
impl View {
    fn new(b: &Board, c: usize, mid: [i64; 2]) -> Self {
        let k = b.king(c);
        let x = k % 9;
        let other = b.king(1 - c) % 9;
        let mirror = x > 4 || x == 4 && (other > 4 || other == 4 && (mid[c], mid[1 - c]) < (0, 0));
        let king = (k / 9).min(9 - k / 9) * 2 + usize::from(x == 4);
        let (r, n) = counts(b, c);
        let bucket = king + 6 * (2 * usize::from(r > 0) + usize::from(n > 0));
        Self {
            flip: c + 2 * usize::from(mirror),
            base: THREATS + bucket * PLANE,
        }
    }
    #[inline]
    fn push<const ADD: bool>(
        self,
        b: &Board,
        s: usize,
        mut targets: u128,
        piece: bool,
        list: &mut Delta,
        f: &Features,
    ) {
        let map = &f.map[self.flip];
        let swap = (self.flip & 1) * 8;
        let p = b.at(s) ^ swap;
        let from = map[s];
        if piece {
            list.push::<ADD>(self.base + f.psq[p][from] as usize);
        }
        while targets != 0 {
            let t = pop(&mut targets);
            let row = f.threat[id(b.at(s), s, t, b.at(t))][self.flip];
            list.threat::<ADD>(row);
        }
    }
}
#[inline(always)]
fn emit_both<const ADD: bool>(
    f: &Features,
    views: [View; 2],
    b: &Board,
    s: usize,
    mut targets: u128,
    piece: bool,
    lists: &mut [Delta; 2],
) {
    let p = b.at(s);
    if piece {
        for c in 0..2 {
            let v = views[c];
            lists[c].push::<ADD>(v.base + f.psq[p ^ (8 * c)][f.map[v.flip][s]] as usize);
        }
    }
    while targets != 0 {
        let t = pop(&mut targets);
        let rows = f.threat[id(p, s, t, b.at(t))];
        for c in 0..2 {
            let r = rows[views[c].flip];
            lists[c].threat::<ADD>(r);
        }
    }
}
pub(super) fn views(b: &Board) -> (usize, [View; 2]) {
    let views = std::array::from_fn(|c| View::new(b, c, b.mid));
    let mirror = (views[0].flip >> 1) | (views[1].flip & 2);
    let key = mirror + 4 * ((views[0].base / PLANE * 7 + views[1].base / PLANE) % 8);
    (key, views)
}
impl Active {
    #[inline]
    pub fn distance(&self, b: &Board, views: [View; 2]) -> u32 {
        if !self.initialized {
            return 200;
        }
        let diff = (b.colors[0] ^ self.board.colors[0]) | (b.colors[1] ^ self.board.colors[1]);
        diff.count_ones()
            + 32 * u32::from(self.views[0] != views[0])
            + 32 * u32::from(self.views[1] != views[1])
    }
    pub fn new(b: &Board, views: [View; 2]) -> Self {
        Self {
            board: *b,
            views,
            initialized: true,
        }
    }
    pub fn changes(&self, b: &Board, views: [View; 2], ds: &mut [Delta; 2]) {
        let f = &*FEATURES;
        let old = &self.board;
        let occ = b.occ();
        let mut changed = occ ^ old.occ();
        // Include captures and swaps on squares that are still occupied.
        for p in 1..16 {
            changed |= old.bb[p] ^ b.bb[p];
        }
        let tables = &*TABLES;
        for c in 0..2 {
            let d = &mut ds[c];
            d.end = 128;
            d.begin = 128;
            d.reset = !self.initialized || views[c] != self.views[c];
        }
        let refresh = ds[0].reset || ds[1].reset;
        let mut all = if !self.initialized {
            occ
        } else if refresh {
            occ | old.occ()
        } else {
            // Every removed or replaced source is already in `changed`. For
            // unchanged pieces a single mask of both incoming edges and
            // discovered attacks is sufficient, even after skipped plies.
            let mut diff = changed;
            let mut affected = changed;
            while diff != 0 {
                affected |= tables.affected_sources(b, pop(&mut diff));
            }
            affected
        };
        while all != 0 {
            let s = pop(&mut all);
            let piece = bit(s) & changed != 0;
            let prev = tables.attacks(old.at(s), s, old.occ()) & old.occ();
            let now = tables.attacks(b.at(s), s, occ) & occ;
            let edges = if piece {
                u128::MAX
            } else {
                (prev ^ now) | changed
            };
            if !refresh {
                if old.at(s) != 0 && (piece || prev & edges != 0) {
                    emit_both::<false>(f, views, old, s, prev & edges, piece, ds);
                }
                if b.at(s) != 0 && (piece || now & edges != 0) {
                    emit_both::<true>(f, views, b, s, now & edges, piece, ds);
                }
                continue;
            }
            for c in 0..2 {
                let d = &mut ds[c];
                let view = views[c];
                if d.reset {
                    if b.at(s) != 0 {
                        view.push::<true>(b, s, now, true, d, f);
                    }
                } else {
                    if old.at(s) != 0 && (piece || prev & edges != 0) {
                        view.push::<false>(old, s, prev & edges, piece, d, f);
                    }
                    if b.at(s) != 0 && (piece || now & edges != 0) {
                        view.push::<true>(b, s, now & edges, piece, d, f);
                    }
                }
            }
        }
    }
}
