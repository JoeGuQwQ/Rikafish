//! Iterative-deepening PVS. Each worker owns its histories and evaluation cache.
mod ordering;
mod pool;
use crate::{AtomicU64, uci_out};
use crate::{
    attacks::TABLES,
    board::*,
    nnue::{Evaluator, Network, scale_with_rules as scale},
    rules::{History, MATE, Rules, has_moves},
    tt::*,
};
use ordering::{Correction, Histories, Picker};
pub use pool::{Pool, Running};
use pool::{ResultLine, State};
use std::{
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    time::Instant,
};
const MAX: usize = 247;
const INF: i32 = 32500;
const NO_EVAL: i32 = 32767;
// Fixed-point log-depth/log-rank reduction curve. Small ranks matter most:
// avoid whole-ply discontinuities at powers of two.
static LOG: std::sync::LazyLock<[i32; 256]> = std::sync::LazyLock::new(|| {
    std::array::from_fn(|i| (i.max(1) as f64).ln().mul_add(13.38, 0.) as i32)
});
#[inline]
fn reduction(depth: i32, rank: usize, improving: bool) -> i32 {
    let logarithms = &*LOG;
    let base = logarithms[depth.min(255) as usize] * logarithms[rank];
    base + if improving { 0 } else { base * 165 / 512 } + 1931
}
#[derive(Default, Clone, Copy)]
pub enum ScoreType {
    #[default]
    Elo,
    Pawn,
    Raw,
}

// Interpolate the anchor levels documented for the standard Pikafish UI.
// They are difficulty settings, not a measured rating for Rikafish.
pub fn skill_from_elo(elo: u16) -> f64 {
    let anchors = [
        (1280, 0.),
        (1777, 4.),
        (2268, 7.),
        (2568, 10.),
        (2850, 13.),
        (3133, 19.),
    ];
    let elo = elo.clamp(1280, 3133);
    for &[(lo, a), (hi, b)] in anchors.array_windows() {
        if elo <= hi {
            return a + (b - a) * f64::from(elo - lo) / f64::from(hi - lo);
        }
    }
    19.
}

// Weaker levels tolerate larger score gaps. Only the final move is sampled;
// the principal variation and the reported scores remain the real analysis.
fn skill_pick(lines: &[(i32, Vec<Move>)], level: f64) -> usize {
    use std::hash::{BuildHasher, RandomState};
    let random = RandomState::new();
    let temperature = 6. + 1.5 * (20. - level).powi(2);
    let best = lines.iter().map(|line| line.0).max().unwrap();
    let weight = |score: i32| (f64::from(score - best) / temperature).exp();
    let mut ticket = random.hash_one(lines[0].1[0].0) as f64 / u64::MAX as f64
        * lines.iter().map(|line| weight(line.0)).sum::<f64>();
    for (i, line) in lines.iter().enumerate() {
        ticket -= weight(line.0);
        if ticket <= 0. {
            return i;
        }
    }
    0
}

#[derive(Default)]
pub struct Limits {
    pub depth: usize,
    pub nodes: u64,
    pub soft_limit: u64,
    pub hard_limit: u64,
    pub nodes_time: bool,
    pub silent: bool,
    pub ponder: bool,
    pub mate: usize,
    pub multipv: usize,
    pub threads: usize,
    pub moves: Option<Vec<Move>>,
    pub infinite: bool,
    pub wdl: bool,
    pub rules: Rules,
    pub bounds: bool,
    pub score_type: ScoreType,
    pub skill: Option<f64>,
}
#[repr(align(64))]
struct NodeCounter(AtomicU64);
pub struct Control {
    stop: AtomicBool,
    release: AtomicBool,
    ponder: AtomicBool,
    start: Instant,
    hit_ms: AtomicU64,
    hit_nodes: AtomicU64,
    nodes: NodeCounter,
}
impl Control {
    fn new(ponder: bool) -> Self {
        Self {
            start: Instant::now(),
            stop: AtomicBool::new(false),
            release: AtomicBool::new(false),
            ponder: AtomicBool::new(ponder),
            hit_ms: AtomicU64::new(0),
            hit_nodes: AtomicU64::new(0),
            nodes: NodeCounter(AtomicU64::new(0)),
        }
    }
    pub fn nodes(&self) -> u64 {
        self.nodes.0.load(Relaxed)
    }
    fn halt(&self) {
        self.stop.store(true, Relaxed);
    }
    pub fn stop(&self) {
        self.release.store(true, Relaxed);
        self.halt();
    }
    pub fn ponderhit(&self) {
        if self.ponder.load(Relaxed) {
            self.hit_ms
                .store(self.start.elapsed().as_millis() as u64, Relaxed);
            self.hit_nodes.store(self.nodes(), Relaxed);
            self.ponder
                .store(false, std::sync::atomic::Ordering::Release);
        }
    }
    fn waiting(&self, infinite: bool) -> bool {
        !self.release.load(Relaxed) && (infinite || self.ponder.load(Relaxed))
    }
}
struct Shared<'a> {
    net: &'a Network,
    tt: &'a Table,
    control: &'a Control,
    limits: &'a Limits,
}
impl Shared<'_> {
    fn elapsed(&self) -> u64 {
        self.control.start.elapsed().as_millis() as u64
    }
    fn expired(&self, limit: u64, pending: u64) -> bool {
        let c = self.control;
        if limit == 0 || c.ponder.load(std::sync::atomic::Ordering::Acquire) {
            return false;
        }
        if self.limits.nodes_time {
            (c.nodes() + pending).saturating_sub(c.hit_nodes.load(Relaxed)) >= limit
        } else {
            self.elapsed().saturating_sub(c.hit_ms.load(Relaxed)) >= limit
        }
    }
}
struct Worker<'a> {
    s: &'a Shared<'a>,
    id: usize,
    history: History,
    eval: &'a mut Evaluator,
    stats: &'a mut Histories,
    pickers: &'a mut [Picker],
    pv: [[Move; MAX]; MAX],
    len: [usize; MAX],
    static_evals: [i32; MAX],
    pending: u64,
    seldepth: usize,
    root_moves: &'a [(Move, bool)],
    excluded: Vec<Move>,
    root_best: Move,
    root_depth: usize,
    singular_exclusion: [Move; MAX],
    null_disabled_until: usize,
}

/// Swap-off test with dynamic cannon screens, horse legs and elephant eyes.
fn see(b: &Board, m: Move, threshold: i32) -> bool {
    let t = m.to();
    let mut gain = VALUE[b.at(t) & 7] - threshold;
    if gain < 0 {
        return false;
    }
    gain = VALUE[b.at(m.from()) & 7] - gain;
    if gain <= 0 {
        return true;
    }
    let mut occ = (b.occ() & !bit(m.from())) | bit(t);
    let mut c = 1 - b.side;
    let mut result = true;
    loop {
        let atk = TABLES.attackers(b, t, c, occ);
        if atk == 0 {
            return result;
        }
        result = !result;
        for pt in [P, B, A, N, C, R, K] {
            let pieces = atk & b.bb[c * 8 + pt];
            if pieces == 0 {
                continue;
            }
            occ ^= pieces.isolate_lowest_one();
            if pt == K && TABLES.attackers(b, t, 1 - c, occ) != 0 {
                return !result;
            }
            gain = VALUE[pt] - gain;
            if gain < i32::from(result) {
                return result;
            }
            break;
        }
        c ^= 1;
    }
}
fn forced_reply(checked: &Board) -> bool {
    debug_assert!(checked.checked);
    let mut replies = 0;
    checked.generate(false, |_| replies += 1);
    replies == 1
}

#[inline]
fn tt_key(b: &Board) -> u64 {
    // Share entries near the start of the no-capture window. Age the
    // remaining window in eight-ply buckets; never reuse a late cutoff.
    b.key
        ^ if b.clock >= 14 {
            clock_key(u64::from((b.clock - 14) / 8))
        } else {
            0
        }
}
impl<'a> Worker<'a> {
    fn new(
        s: &'a Shared<'a>,
        id: usize,
        history: History,
        moves: &'a [(Move, bool)],
        state: &'a mut State,
    ) -> Self {
        Self {
            s,
            id,
            history,
            eval: &mut state.eval,
            stats: &mut state.stats,
            pickers: &mut state.pickers,
            pv: [[Move(0); MAX]; MAX],
            len: [0; MAX],
            static_evals: [NO_EVAL; MAX],
            pending: 0,
            seldepth: 0,
            root_moves: moves,
            excluded: vec![],
            root_best: Move(0),
            root_depth: 0,
            singular_exclusion: [Move(0); MAX],
            null_disabled_until: 0,
        }
    }
    fn flush(&mut self) {
        self.s.control.nodes.0.fetch_add(self.pending, Relaxed);
        self.pending = 0;
    }
    #[inline]
    // Match upstream do_move: one node per real, searched edge. A null move,
    // same-position verification or wider-window re-search isn't a new edge.
    fn count_move(&mut self) -> bool {
        self.pending += 1;
        let s = self.s;
        let c = s.control;
        let n = s.limits.nodes;
        let batch = if s.limits.threads > 1 { 64 } else { 128 };
        if self.pending >= batch
            || n != 0 && self.pending + c.nodes() >= n
            || s.limits.nodes_time && s.expired(s.limits.hard_limit, self.pending)
        {
            self.flush();
            if n != 0 && c.nodes() >= n || s.expired(s.limits.hard_limit, 0) {
                c.halt();
            }
        }
        c.stop.load(Relaxed)
    }
    fn report(&self, b: &Board, rank: usize, score: i32, bound: &str) {
        let ms = self.s.elapsed().max(1);
        let nodes = self.s.control.nodes() + self.pending;
        let limits = self.s.limits;
        let wdl = if limits.wdl {
            format!(" wdl {}", wdl(score, b))
        } else {
            String::new()
        };
        // A failed-low search need not produce a new PV. In that case
        // display only the previous root move, never stale child moves.
        let line = if self.len[0] == 0 {
            std::slice::from_ref(&self.root_best)
        } else {
            &self.pv[0][..self.len[0]]
        };
        let pv = line
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        uci_out!(
            "info depth {} seldepth {} multipv {rank} score {}{bound}{wdl} nodes {nodes} nps {} hashfull {} tbhits 0 time {ms} pv {pv}",
            self.root_depth,
            self.seldepth,
            format_score(score, b, limits.score_type),
            nodes * 1000 / ms,
            self.s.tt.hashfull()
        );
    }
    fn run(&mut self, b: &Board) -> ResultLine {
        let limits = self.s.limits;
        let mut best = vec![self.root_moves[0].0];
        let mut last = 0;
        let mut stable = 0;
        let mut completed = 0;
        let mut completed_sel = 0;
        let mut previous = 0;
        let mut average = 0i32;
        let depth_limit = if limits.depth == 0 {
            MAX - 2
        } else {
            limits.depth.min(MAX - 2)
        };
        let skill = limits
            .skill
            .filter(|_| self.id == 0 && self.root_moves.len() > 1);
        let mut choices = Vec::new();
        let mut sampled = None;
        let lines = if self.id == 0 {
            limits
                .multipv
                .max(if skill.is_some() { 4 } else { 1 })
                .min(self.root_moves.len())
        } else {
            1
        };
        'deepen: for depth in 1..=depth_limit {
            // Stagger helper iterations so workers do not simply replicate
            // the leading thread's principal variation.
            if self.id > 0
                && depth >= 5
                && (depth + self.id * 3).is_multiple_of(7)
                && depth != depth_limit
            {
                continue;
            }
            self.root_depth = depth;
            self.excluded.clear();
            choices.clear();
            self.seldepth = 0;
            for rank in 1..=lines {
                // Center on the smoothed root score and expand only the side
                // which failed. Large scores (especially mates) use wider windows.
                let mut delta = if depth >= 5 && rank == 1 {
                    10 + (self.id % 8) as i32 + average.pow(2) / 39201
                } else {
                    INF
                };
                let center = if delta == INF { 0 } else { average };
                let mut a = (center - delta).max(-INF);
                let mut z = (center + delta).min(INF);
                let mut score;
                let mut failed_high = 0;
                loop {
                    // Re-establish a lower bound cheaply after a fail high. A
                    // fail low always restores the full iteration depth.
                    let adjusted = (depth as i32 - failed_high).max(1);
                    score = self.search(b, adjusted, 0, a, z, true);
                    if self.s.control.stop.load(Relaxed) {
                        break 'deepen;
                    }
                    if score > a && score < z {
                        break;
                    }
                    if self.id == 0
                        && limits.bounds
                        && !limits.silent
                        && limits.multipv == 1
                        && (self.len[0] != 0 || self.root_best.0 != 0)
                    {
                        self.report(
                            b,
                            rank,
                            score,
                            if score <= a {
                                " upperbound"
                            } else {
                                " lowerbound"
                            },
                        );
                    }
                    if score <= a {
                        z = a;
                        a = (score - delta).max(-INF);
                        failed_high = 0;
                    } else {
                        if rank == 1 && self.len[0] != 0 {
                            self.root_best = self.pv[0][0];
                        }
                        a = a.max(z - delta);
                        z = (score + delta).min(INF);
                        failed_high += 1;
                    }
                    delta = (delta + 44 * delta / 128).min(2 * INF);
                    if delta == 2 * INF {
                        a = -INF;
                        z = INF;
                    }
                }
                let line = &self.pv[0][..self.len[0]];
                if line.is_empty() {
                    break 'deepen;
                }
                self.excluded.push(line[0]);
                if rank == 1 {
                    stable = if best[0] == line[0] { stable + 1 } else { 0 };
                    best = line.to_vec();
                    previous = last;
                    last = score;
                    average = if depth == 1 {
                        score
                    } else {
                        (average + 2 * score) / 3
                    };
                    completed = depth;
                    completed_sel = self.seldepth;
                    self.root_best = best[0];
                }
                if skill.is_some() && rank <= 4 {
                    choices.push((score, line.to_vec()));
                }
                if self.id == 0 && !limits.silent && rank <= limits.multipv.max(1) {
                    self.report(b, rank, score, "");
                }
            }
            if let Some(level) = skill {
                let i = skill_pick(&choices, level);
                sampled = Some(choices.swap_remove(i));
            }
            if self.id == 0 {
                let factor = if self.root_moves.len() == 1 {
                    0.0
                } else if previous - last > 70 {
                    1.65
                } else if stable == 0 && depth > 4 {
                    1.4
                } else if stable >= 6 {
                    0.65
                } else {
                    1.0
                };
                let soft = (limits.soft_limit as f64 * factor) as u64;
                let decisive = last.abs() > 31000
                    && MATE - last.abs()
                        <= if limits.mate != 0 {
                            2 * limits.mate as i32
                        } else {
                            depth as i32
                        };
                if decisive
                    || self.s.expired(limits.hard_limit, self.pending)
                    || limits.soft_limit != 0 && self.s.expired(soft.max(1), self.pending)
                {
                    break;
                }
            }
        }
        self.flush();
        if let Some((score, line)) = sampled {
            last = score;
            best = line;
        }
        ResultLine {
            line: best,
            depth: completed,
            score: last,
            seldepth: completed_sel,
        }
    }
    #[inline(always)]
    fn search(
        &mut self,
        b: &Board,
        depth: i32,
        ply: usize,
        alpha: i32,
        beta: i32,
        allow_null: bool,
    ) -> i32 {
        if depth <= 0 {
            self.visit::<true>(b, 0, ply, alpha, beta, false)
        } else {
            self.visit::<false>(b, depth, ply, alpha, beta, allow_null)
        }
    }
    // Monomorphize the recursive leaf path. It has no LMR, singular search,
    // ProbCut or history training and does not need their stack space.
    #[inline(never)]
    fn visit<const LEAF: bool>(
        &mut self,
        b: &Board,
        mut depth: i32,
        ply: usize,
        mut alpha: i32,
        mut beta: i32,
        allow_null: bool,
    ) -> i32 {
        self.len[ply] = 0;
        if self.s.control.stop.load(Relaxed) {
            return 0;
        }
        self.seldepth = self.seldepth.max(ply);
        let root = !LEAF && ply == 0;
        let pv = beta - alpha > 1;
        let check = b.checked;
        if !root {
            let mut bound = 0;
            if let Some(v) = self
                .history
                .judge_search(b, ply, &mut bound, self.s.limits.rules)
            {
                return v;
            }
            if bound > 0 {
                alpha = alpha.max(if depth > 0 { -1 } else { 0 });
            }
            if bound < 0 {
                beta = beta.min(if depth > 0 { 1 } else { 0 });
            }
            alpha = alpha.max(-MATE + ply as i32);
            beta = beta.min(MATE - ply as i32 - 1);
            if alpha >= beta {
                return alpha;
            }
        }
        if ply >= MAX - 2 {
            return if check {
                0
            } else {
                scale(self.eval.raw_at(b, self.s.net, ply), b, self.s.limits.rules)
            };
        }
        let original = alpha;
        let excluded = if LEAF {
            Move(0)
        } else {
            self.singular_exclusion[ply]
        };
        let normal = excluded.0 == 0;
        let mut q = LEAF;
        let key = self.history.position_key(b);
        let hit = self.s.tt.get(key, ply);
        let mut tt_move = Move(0);
        let mut raw = NO_EVAL;
        if let Some(e) = hit {
            tt_move = e.mv;
            raw = e.eval;
            if !pv
                && normal
                && b.clock < self.s.limits.rules.clock_limit().saturating_sub(4)
                && e.depth as i32 >= depth
                && (e.value >= beta && e.bound & LOWER != 0
                    || e.value < beta && e.bound & UPPER != 0)
            {
                return e.value;
            }
        }
        if root && self.root_best.0 != 0 {
            tt_move = self.root_best;
        }
        // In Xiangqi stalemate is a loss. Detect it before stand-pat, static
        // pruning and the null move, even at depth zero.
        // A legal hash move already witnesses mobility. Otherwise check
        // explicitly: even in quiescence, stalemate is a loss in Xiangqi.
        if !check && !root && tt_move.0 == 0 && !has_moves(b) {
            return -MATE + ply as i32;
        }
        let correction = Correction::new(b);
        let mut eval = NO_EVAL;
        if !check {
            if raw == NO_EVAL {
                raw = self.eval.raw_at(b, self.s.net, ply).clamp(-32000, 32000);
                if !q && hit.is_none() {
                    self.s.tt.put(
                        key,
                        ply,
                        Entry {
                            mv: Move(0),
                            value: 0,
                            eval: raw,
                            depth: 0,
                            bound: 0,
                        },
                    );
                }
            }
            eval = (scale(raw, b, self.s.limits.rules) + correction.value(self.stats))
                .clamp(-31000, 31000);
        }
        self.static_evals[ply] = eval;
        let improving = !check && ply >= 2 && eval > self.static_evals[ply - 2];
        let static_eval = eval;
        if !check
            && normal
            && let Some(e) = hit
            && e.value.abs() < 31000
            && e.bound & (if e.value > eval { LOWER } else { UPPER }) != 0
        {
            eval = e.value;
        }
        if !pv
            && normal
            && !check
            && !q
            && depth <= 3
            && eval < alpha - 510 * depth
            && alpha.abs() < 30000
        {
            // Razor at the same position; don't count a new edge or reuse a normal depth.
            q = true;
            depth = 0;
        }
        let mut best = -INF;
        let mut best_move = Move(0);
        if !check {
            if q {
                best = eval;
                if best >= beta {
                    if hit.is_none() {
                        self.s.tt.put(
                            key,
                            ply,
                            Entry {
                                mv: Move(0),
                                value: best,
                                eval: raw,
                                depth: 0,
                                bound: LOWER,
                            },
                        );
                    }
                    return (best + beta) / 2;
                }
                alpha = alpha.max(best);
            } else if normal && !pv && beta.abs() < 31000 {
                let mult = (41 + depth * 4).min(127) - 33 * i32::from(hit.is_none());
                let worsening = ply > 0
                    && self.static_evals[ply - 1] != NO_EVAL
                    && static_eval + self.static_evals[ply - 1] > 0;
                let margin = mult * depth
                    - (2500 * i32::from(improving) + 333 * i32::from(worsening)) * mult / 1024;
                if depth < 15
                    && eval >= beta
                    && eval - margin >= beta
                    && (tt_move.0 == 0 || b.at(tt_move.to()) != 0)
                {
                    return (eval + 2 * beta) / 3;
                }
                let us = 8 * b.side;
                if allow_null
                    && ply >= self.null_disabled_until
                    && beta >= -2000
                    && depth >= 3
                    && eval >= beta
                    && static_eval >= beta - 8 * depth - 51 * i32::from(improving) + 188
                    && b.bb[us + R] | b.bb[us + C] | b.bb[us + N] != 0
                {
                    let mut null = *b;
                    null.side ^= 1;
                    null.key ^= SIDE;
                    let h = self.history.push(b, Move(0));
                    let reduction = 8 + depth / 3 + ((eval - beta) / 256).min(ply as i32 / 2)
                        - ((self.id & 1) as i32);
                    let v =
                        -self.search(&null, depth - reduction, ply + 1, -beta, -beta + 1, false);
                    self.history.pop(h);
                    if self.s.control.stop.load(Relaxed) {
                        return 0;
                    }
                    if v >= beta && v < 31000 {
                        if depth < 14 || self.null_disabled_until != 0 {
                            return v;
                        }
                        // Verify deep null cutoffs with real moves to avoid zugzwang.
                        self.null_disabled_until =
                            ply + 1 + ((depth - reduction).max(0) * 3 / 4) as usize;
                        let verified =
                            self.search(b, depth - reduction, ply, beta - 1, beta, false);
                        self.null_disabled_until = 0;
                        self.len[ply] = 0;
                        self.static_evals[ply] = static_eval;
                        if verified >= beta {
                            return v;
                        }
                    } else if v < beta && v >= beta - 55 && depth >= 4 {
                        depth -= 1;
                    }
                }
            }
        }
        if !q && depth >= 6 && tt_move.0 == 0 && !root {
            depth -= 1;
        }
        let prev = self.history.previous();
        // ProbCut: verify promising captures with a stand-alone qsearch
        // followed by a reduced null-window search on the very same edge.
        let pc_beta = beta + 252 - 66 * i32::from(improving);
        if !LEAF
            && normal
            && !pv
            && !check
            && depth >= 5
            && beta.abs() < 29000
            && !hit.is_some_and(|e| e.bound != 0 && e.value < pc_beta)
        {
            self.pickers[ply].begin(b, tt_move, true);
            while let Some((_, m)) = self.pickers[ply].next(b, prev, ply, true, self.stats) {
                if !see(b, m, pc_beta - static_eval) {
                    continue;
                }
                let child = b.child(m);
                self.s.tt.prefetch(tt_key(&child));
                if self.count_move() {
                    return 0;
                }
                let h = self.history.push(b, m);
                let mut v = -self.search(&child, 0, ply + 1, -pc_beta, -pc_beta + 1, true);
                let d = depth - 4;
                if v >= pc_beta {
                    v = -self.search(&child, d, ply + 1, -pc_beta, -pc_beta + 1, true);
                }
                self.history.pop(h);
                if self.s.control.stop.load(Relaxed) {
                    return 0;
                }
                if v >= pc_beta && v < 31000 {
                    self.s.tt.put(
                        key,
                        ply,
                        Entry {
                            mv: m,
                            value: v,
                            eval: raw,
                            depth: (d + 1) as u8,
                            bound: LOWER,
                        },
                    );
                    return v - (pc_beta - beta);
                }
            }
        }
        // Singular verification uses this ply's picker *before* we fill it. Do
        // not publish bounds or allow a TT cutoff in the excluded search.
        let mut singular = 0;
        if !LEAF
            && normal
            && !root
            && depth >= 7
            && ply < 2 * self.root_depth
            && let Some(e) = hit
            && e.bound & LOWER != 0
            && e.value.abs() < 30000
            && i32::from(e.depth) >= depth - 3
            && tt_move.0 != 0
            && b.is_legal(tt_move)
        {
            let threshold = e.value - 2 * depth;
            self.singular_exclusion[ply] = tt_move;
            let alt = self.search(b, (depth - 1) / 2, ply, threshold - 1, threshold, false);
            self.singular_exclusion[ply] = Move(0);
            self.static_evals[ply] = static_eval;
            self.len[ply] = 0;
            if self.s.control.stop.load(Relaxed) {
                return 0;
            }
            if alt < threshold {
                singular = 1 + i32::from(!pv && alt < threshold - 105 && ply < self.root_depth);
            } else if alt >= beta && !pv && alt.abs() < 31000 {
                return alt;
            } else if e.value >= beta && !pv {
                singular = -1;
            }
        }
        let picker = &mut self.pickers[ply];
        picker.begin(b, tt_move, q);
        if root {
            picker.root(b, self.root_moves, &self.excluded, self.stats, self.id);
        }
        let can_prune = !root
            && !check
            && !pv
            && !q
            && (b.bb[8 * b.side + R] | b.bb[8 * b.side + C] | b.bb[8 * b.side + N]) != 0;
        let quiet_limit = (3 + depth * depth) as usize / (2 - usize::from(improving));
        let tt_capture = tt_move.0 != 0 && b.at(tt_move.to()) != 0;
        let mut searched = 0;
        let mut considered = 0;
        while let Some((order, m)) = self.pickers[ply].next(b, prev, ply, q, self.stats) {
            if m == excluded {
                continue;
            }
            if root && self.id == 0 && !self.s.limits.silent && self.s.control.nodes() > 10_000_000
            {
                uci_out!(
                    "info depth {depth} currmove {m} currmovenumber {}",
                    searched + 1 + self.excluded.len()
                );
            }
            let quiet = b.at(m.to()) == 0;
            considered += 1;
            if q && best > -31000 && quiet {
                continue;
            }
            let next = b.child(m);
            if q && best > -31000 {
                // Evasions must establish a legal score before pruning; ordinary
                // leaf captures have to recover the gap to the search window.
                let mut see_limit = -106;
                if !check && !next.checked && (prev.0 == 0 || prev.to() != m.to()) {
                    if considered > 2 {
                        continue;
                    }
                    let base = static_eval + 219;
                    let optimistic = base + VALUE[b.at(m.to()) & 7];
                    if optimistic <= alpha {
                        best = best.max(optimistic);
                        continue;
                    }
                    see_limit = see_limit.max(alpha - base);
                }
                if !see(b, m, see_limit) {
                    continue;
                }
            }
            if searched > 0 && can_prune && !next.checked && best > -31000 {
                if quiet
                    && order < 7000
                    && (searched >= quiet_limit || depth <= 3 && eval + 132 * depth + 170 <= alpha)
                {
                    self.pickers[ply].skip_quiets();
                    continue;
                }
                if depth <= 5 && quiet && order < 0 && eval + 150 * depth < alpha {
                    continue;
                }
                let margin = if quiet {
                    35 * depth * depth
                } else {
                    250 * depth
                };
                if depth <= 5 && order < 50000 && !see(b, m, -margin) {
                    continue;
                }
            }
            self.s.tt.prefetch(tt_key(&next));
            if self.count_move() {
                return 0;
            }
            let h = self.history.push(b, m);
            let extension = if m == tt_move && singular != 0 {
                singular
            } else if !q && next.checked && ply < 2 * self.root_depth {
                // A sacrifice with only one legal reply can be more forcing
                // than a safe check. Pay for the evasion count only near the
                // PV root and only when the exchange test would reject it.
                i32::from(see(b, m, -60) || (pv && ply < self.root_depth && forced_reply(&next)))
            } else {
                0
            };
            let d = depth - 1 + extension;
            let mut value;
            if LEAF {
                let z = if searched == 0 { beta } else { alpha + 1 };
                value = -self.visit::<true>(&next, 0, ply + 1, -z, -alpha, false);
                if searched != 0 && pv && value > alpha && value < beta {
                    value = -self.visit::<true>(&next, 0, ply + 1, -beta, -alpha, false);
                }
            } else if searched == 0 {
                value = -self.search(&next, d, ply + 1, -beta, -alpha, true);
            } else {
                let reduce = if depth >= 3 && !check && !next.checked && d > 1 {
                    let history = if quiet {
                        order.clamp(-20000, 20000) * 956 / 8192
                    } else if order > 0 {
                        1750
                    } else {
                        0
                    };
                    let r = reduction(depth, searched + 1, improving) + 858
                        - 64 * searched as i32
                        - 1536 * i32::from(pv)
                        - 1024 * i32::from(root)
                        - history
                        + 700 * i32::from(tt_capture);
                    (r / 1024).clamp(0, d - 1)
                } else {
                    0
                };
                value = -self.search(&next, d - reduce, ply + 1, -alpha - 1, -alpha, true);
                if reduce > 0 && value > alpha {
                    value = -self.search(&next, d, ply + 1, -alpha - 1, -alpha, true);
                }
                if pv && value > alpha && value < beta {
                    value = -self.search(&next, d, ply + 1, -beta, -alpha, true);
                }
            }
            self.history.pop(h);
            if self.s.control.stop.load(Relaxed) {
                return 0;
            }
            if !q {
                self.pickers[ply].tried[searched] = m;
            }
            searched += 1;
            // While picking quiets, keep the high-priority prefix (killers,
            // safe escapes and counter-moves). The first low-ranked quiet
            // above stops the rest. Don't generate a fresh list at depth 1
            // if captures alone have already consumed the move budget.
            if value > -31000
                && ((q && check) || (can_prune && depth == 1 && !quiet && searched >= quiet_limit))
            {
                self.pickers[ply].skip_quiets();
            }
            if value > best {
                best = value;
                best_move = m;
                if best > alpha {
                    alpha = best;
                    if pv {
                        self.pv[ply][0] = m;
                        let len = self.len[ply + 1];
                        self.len[ply] = len + 1;
                        let (head, tail) = self.pv.split_at_mut(ply + 1);
                        head[ply][1..=len].copy_from_slice(&tail[0][..len]);
                    }
                    // No legal move can improve on mate in one. The normal
                    // child search has already applied repetition/draw rules.
                    if root && best == MATE - 1 {
                        break;
                    }
                    if alpha >= beta {
                        if !q {
                            self.stats.cutoff(
                                b,
                                m,
                                prev,
                                ply,
                                depth,
                                &self.pickers[ply].tried[..searched - 1],
                            );
                        }
                        break;
                    }
                }
            }
        }
        if !normal {
            return if searched == 0 { original } else { best };
        }
        if searched == 0 && (check || !q) {
            return -MATE + ply as i32;
        }
        let bound = if best >= beta {
            LOWER
        } else if best > original {
            EXACT
        } else {
            UPPER
        };
        if !q
            && !check
            && best.abs() < 31000
            && b.at(best_move.to()) == 0
            && (bound == EXACT || (bound == LOWER) == (best > static_eval))
        {
            correction.learn(self.stats, best - static_eval, depth);
        }
        if !root || self.excluded.is_empty() && self.s.limits.moves.is_none() {
            self.s.tt.put(
                key,
                ply,
                Entry {
                    mv: best_move,
                    value: best,
                    eval: raw,
                    depth: depth.clamp(0, 255) as u8,
                    bound,
                },
            );
        }
        best
    }
}

fn params(b: &Board) -> (f64, f64) {
    let material = [0, 10, 2, 5, 1, 5, 3, 0]
        .iter()
        .enumerate()
        .map(|(i, &v)| v * (b.bb[i] | b.bb[i + 8]).count_ones())
        .sum::<u32>();
    let m = material.clamp(17, 110) as f64 / 65.;
    (
        ((220.59891365 * m - 810.35730430) * m + 928.68185198) * m + 79.83955423,
        ((61.99287416 * m - 233.72674182) * m + 325.85508322) * m - 68.72720854,
    )
}
pub fn cp(v: i32, b: &Board) -> i32 {
    (100. * v as f64 / params(b).0).round() as i32
}
fn wdl(v: i32, b: &Board) -> String {
    let (a, d) = params(b);
    let win = |v: i32| (1000. / (1. + ((a - v as f64) / d).exp())).round() as i32;
    let (w, l) = (win(v), win(-v));
    format!("{} {} {}", w, 1000 - w - l, l)
}
impl ScoreType {
    pub fn display(self, v: i32, b: &Board) -> i32 {
        match self {
            Self::Raw => v,
            Self::Pawn => v * 100 / VALUE[P],
            Self::Elo => {
                let (a, d) = params(b);
                let win = |x: f64| 1. / (1. + ((a - x) / d).exp());
                let expected = (1. + win(f64::from(v)) - win(-f64::from(v))) * 0.5;
                let p = expected.clamp(1e-15, 1. - 1e-15);
                (400. * (p / (1. - p)).log10()).round() as i32
            }
        }
    }
}
fn format_score(v: i32, b: &Board, kind: ScoreType) -> String {
    if v.abs() > 31000 {
        format!(
            "mate {}",
            if v > 0 {
                (MATE - v + 1) / 2
            } else {
                (-MATE - v) / 2
            }
        )
    } else {
        format!("cp {}", kind.display(v, b))
    }
}
