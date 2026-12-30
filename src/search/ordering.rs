//! Move histories and staged move selection. A hash cutoff does not allocate or
//! generate a list. Captures and quiets are generated only as each stage starts.
use super::{MAX, see};
use crate::{attacks::TABLES, board::*};

const CAPACITY: usize = 160;
const CORR_SIZE: usize = 16384;
const PIECE_SQUARES: usize = 16 * 90;

fn update(v: &mut i16, bonus: i32) {
    let b = bonus.clamp(-2000, 2000);
    let old = i32::from(*v);
    *v = (old + b - old * b.abs() / 16384) as i16;
}
#[inline]
fn piece_to(b: &Board, m: Move) -> usize {
    b.at(m.from()) * 90 + m.to()
}
#[inline]
fn capture_idx(b: &Board, m: Move) -> usize {
    piece_to(b, m) * 8 + (b.at(m.to()) & 7)
}
#[inline]
fn continuation(prev: Move, to: usize) -> usize {
    prev.to() * PIECE_SQUARES + to
}

pub(super) struct Histories {
    main: Vec<i16>,
    continuation: Vec<i16>,
    captures: Vec<i16>,
    correction: Vec<i16>,
    counter: Vec<[Move; 2]>,
    killers: [[Move; 2]; MAX],
}
impl Default for Histories {
    fn default() -> Self {
        Self {
            main: vec![0; 32768],
            continuation: vec![0; 90 * PIECE_SQUARES],
            captures: vec![0; PIECE_SQUARES * 8],
            correction: vec![0; CORR_SIZE * 4],
            counter: vec![[Move(0); 2]; 16384],
            killers: [[Move(0); 2]; MAX],
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Correction([usize; 2]);
impl Correction {
    // Two independent buckets, both indexed by side. Different structure
    // classes prevent a single tactical outlier from dominating all positions.
    pub fn new(b: &Board) -> Self {
        let index = |bits: u128| {
            let key = bits as u64 ^ ((bits >> 64) as u64).rotate_left(31);
            b.side * CORR_SIZE
                + (key.wrapping_mul(0x9e3779b97f4a7c15) >> (64 - CORR_SIZE.ilog2())) as usize
        };
        let pawns = b.bb[P] ^ b.bb[P + 8].rotate_left(29);
        let minors = (b.bb[N] | b.bb[N + 8]) ^ (b.bb[C] | b.bb[C + 8]).rotate_left(47);
        Self([index(pawns), 2 * CORR_SIZE + index(minors)])
    }
    pub fn value(self, h: &Histories) -> i32 {
        let [a, b] = self.0;
        (i32::from(h.correction[a]) * 3 + i32::from(h.correction[b]) * 2) / 256
    }
    pub fn learn(self, h: &mut Histories, diff: i32, depth: i32) {
        let bonus = (diff * (depth + 1) / 4).clamp(-640, 640);
        if bonus == 0 {
            return;
        }
        for i in self.0 {
            update(&mut h.correction[i], bonus);
        }
    }
}
impl Histories {
    fn quiet(&self, b: &Board, m: Move, prev: Move, ply: usize) -> i32 {
        let mut v = i32::from(self.main[b.side * 16384 + usize::from(m.0)]) * 2;
        if prev.0 != 0 {
            v += i32::from(self.continuation[continuation(prev, piece_to(b, m))]);
        }
        if m == self.killers[ply][0] {
            v += 14000;
        } else if m == self.killers[ply][1] {
            v += 10000;
        } else if prev.0 != 0 {
            let [recent, alternative] = self.counter[usize::from(prev.0)];
            if m == recent {
                v += 7000;
            } else if m == alternative {
                v += 3500;
            }
        }
        v
    }
    fn capture(&self, b: &Board, m: Move) -> i32 {
        VALUE[b.at(m.to()) & 7] * 8 + i32::from(self.captures[capture_idx(b, m)])
            - VALUE[b.at(m.from()) & 7].min(1400) / 4
    }
    fn reward(&mut self, b: &Board, m: Move, prev: Move, bonus: i32) {
        if b.at(m.to()) != 0 {
            update(&mut self.captures[capture_idx(b, m)], bonus);
        } else {
            update(&mut self.main[b.side * 16384 + usize::from(m.0)], bonus);
            if prev.0 != 0 {
                update(
                    &mut self.continuation[continuation(prev, piece_to(b, m))],
                    bonus,
                );
            }
        }
    }
    pub fn cutoff(
        &mut self,
        b: &Board,
        m: Move,
        prev: Move,
        ply: usize,
        depth: i32,
        tried: &[Move],
    ) {
        let quiet = b.at(m.to()) == 0;
        if quiet {
            if self.killers[ply][0] != m {
                self.killers[ply] = [m, self.killers[ply][0]];
            }
            if prev.0 != 0 {
                let replies = &mut self.counter[usize::from(prev.0)];
                if replies[0] != m {
                    *replies = [m, replies[0]];
                }
            }
        }
        let bonus = (140 * depth + 20 * depth * depth).min(1900);
        self.reward(b, m, prev, bonus);
        for &other in tried {
            if quiet || b.at(other.to()) != 0 {
                self.reward(b, other, prev, -bonus / 2);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Hash,
    LoadCaptures,
    Captures,
    Quiets,
    Deferred,
    End,
}
#[derive(Clone)]
pub(super) struct Picker {
    stage: Stage,
    hash: Move,
    // Deferred losing captures grow from the end, so they survive quiet generation.
    moves: [Move; CAPACITY],
    priorities: [i32; CAPACITY],
    // Per-worker, per-ply scratch. Only the prefix written during this
    // move loop is read at a cutoff; no need to zero 320 bytes per node.
    pub(super) tried: [Move; CAPACITY],
    count: usize,
    bad: usize,
    skip: bool,
}
impl Default for Picker {
    fn default() -> Self {
        Self {
            stage: Stage::End,
            hash: Move(0),
            moves: [Move(0); CAPACITY],
            priorities: [i32::MIN; CAPACITY],
            tried: [Move(0); CAPACITY],
            count: 0,
            bad: 0,
            skip: false,
        }
    }
}
impl Picker {
    pub fn begin(&mut self, b: &Board, hash: Move, q: bool) {
        self.stage = Stage::Hash;
        self.count = 0;
        self.bad = 0;
        self.skip = false;
        self.hash = if hash.0 != 0 && b.is_legal(hash) && (!q || b.checked || b.at(hash.to()) != 0)
        {
            hash
        } else {
            Move(0)
        };
    }
    pub fn root(
        &mut self,
        b: &Board,
        roots: &[(Move, bool)],
        excluded: &[Move],
        h: &Histories,
        id: usize,
    ) {
        self.stage = Stage::End;
        for &(m, gives_check) in roots {
            if excluded.contains(&m) {
                continue;
            }
            let score = if m == self.hash {
                1_000_000
            } else if b.at(m.to()) != 0 {
                h.capture(b, m) + if see(b, m, -80) { 100000 } else { -100000 }
            } else {
                h.quiet(b, m, Move(0), 0)
            };
            let jitter = if id == 0 {
                0
            } else {
                ((usize::from(m.0) * 997 + id * 73) % 257) as i32
            };
            // At the root include discovered checks, not just direct attacks
            // from the destination. Keep the hash move and good captures first.
            self.push(score + jitter + 16000 * i32::from(gives_check), m);
        }
    }
    #[inline]
    fn push(&mut self, score: i32, m: Move) {
        debug_assert!(self.count + self.bad < CAPACITY);
        self.moves[self.count] = m;
        self.priorities[self.count] = score * 256 + 255 - self.count as i32;
        self.count += 1;
    }
    #[inline]
    fn pop(&mut self) -> (i32, Move) {
        // Encode the inverted slot in the low byte. A plain max reduction
        // now identifies both the best score and the first slot in a tie.
        let priorities = &self.priorities[..self.count];
        let best = priorities.iter().copied().max().unwrap();
        let idx = 255 - (best as usize & 255);
        self.count -= 1;
        let m = self.moves[idx];
        self.moves[idx] = self.moves[self.count];
        self.priorities[idx] = (self.priorities[self.count] & !255) + 255 - idx as i32;
        (best >> 8, m)
    }
    pub fn skip_quiets(&mut self) {
        self.skip = true;
        if self.stage == Stage::Quiets {
            self.count = 0;
            self.stage = Stage::Deferred;
        }
    }
    fn captures(&mut self, b: &Board, h: &Histories) {
        let a = &*TABLES;
        let occ = b.occ();
        let mut from = b.colors[b.side];
        let victims = b.colors[1 - b.side];
        while from != 0 {
            let f = pop(&mut from);
            let mut targets = a.attacks(b.at(f), f, occ) & victims;
            while targets != 0 {
                let m = Move::new(f, pop(&mut targets));
                if m != self.hash {
                    self.push(h.capture(b, m), m);
                }
            }
        }
    }
    fn quiets(&mut self, b: &Board, prev: Move, ply: usize, h: &Histories) {
        let a = &*TABLES;
        let king = b.king(1 - b.side);
        let occ = b.occ();
        let mut checks = [0; 8];
        checks[R] = a.attacks(R, king, occ);
        checks[C] = a.attacks(C, king, occ);
        checks[N] = a.horses_to(king, occ);
        checks[P] = a.pawns_to(king, b.side);
        // Only consider new direct attacks by the last mover. A null move
        // or a check evasion has no ordinary quiet-pruning problem.
        let mut threatened = 0;
        if prev.0 != 0 && !b.checked {
            let us = b.side * 8;
            let attacker = b.at(prev.to());
            let value = VALUE[attacker & 7];
            if value < VALUE[R] {
                let mut valuable = b.bb[us + R];
                if value < VALUE[N] {
                    valuable |= b.bb[us + N] | b.bb[us + C];
                }
                threatened = a.attacks(attacker, prev.to(), occ) & valuable;
            }
        }
        b.quiets(|m| {
            if m != self.hash {
                let mut score = h.quiet(b, m, prev, ply);
                if bit(m.to()) & checks[b.at(m.from()) & 7] != 0 && see(b, m, -75) {
                    score += 16000;
                } else if bit(m.from()) & threatened != 0 && see(b, m, 0) {
                    // Reach the existing counter-move threshold before the
                    // late quiet cutoff, without granting a depth extension.
                    score += 7000;
                }
                self.push(score, m);
            }
        });
    }
    pub fn next(
        &mut self,
        b: &Board,
        prev: Move,
        ply: usize,
        q: bool,
        h: &Histories,
    ) -> Option<(i32, Move)> {
        loop {
            if self.count > 0 {
                let (score, m) = self.pop();
                if self.stage == Stage::Captures {
                    if !b.safe(m) {
                        continue;
                    }
                    if !q && !b.checked && !see(b, m, -(score / 12).max(0)) {
                        self.bad += 1;
                        let slot = CAPACITY - self.bad;
                        self.moves[slot] = m;
                        self.priorities[slot] = (score - 100000) * 256;
                        continue;
                    }
                    return Some((score + 100000, m));
                }
                return Some((score, m));
            }
            match self.stage {
                Stage::Hash => {
                    self.stage = Stage::LoadCaptures;
                    if self.hash.0 != 0 {
                        return Some((1_000_000, self.hash));
                    }
                }
                Stage::LoadCaptures => {
                    self.captures(b, h);
                    self.stage = Stage::Captures;
                }
                Stage::Captures => {
                    if q && !b.checked {
                        return None;
                    }
                    if !self.skip {
                        self.quiets(b, prev, ply, h);
                    }
                    self.stage = Stage::Quiets;
                }
                Stage::Quiets => self.stage = Stage::Deferred,
                Stage::Deferred => {
                    for i in 0..self.bad {
                        let origin = CAPACITY - self.bad + i;
                        self.moves[i] = self.moves[origin];
                        self.priorities[i] = self.priorities[origin] + 255 - i as i32;
                    }
                    self.count = self.bad;
                    self.bad = 0;
                    self.stage = Stage::End;
                }
                Stage::End => return None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn staged_matches_legal_set_including_hash_and_evasions() {
        let h = Histories::default();
        let mut picker = Picker::default();
        for fen in include_str!("../../tests/positions.fen").lines() {
            let b = Board::parse(fen).unwrap();
            let mut all = vec![];
            b.generate(false, |m| all.push(m));
            for hash in [
                Move(0),
                Move(u16::MAX),
                all.first().copied().unwrap_or_default(),
                all.last().copied().unwrap_or_default(),
            ] {
                for q in [true, false] {
                    picker.begin(&b, hash, q);
                    let mut generated = vec![];
                    while let Some((_, m)) = picker.next(&b, Move(0), 1, q, &h) {
                        assert!(!generated.contains(&m), "duplicate {m} in {fen}");
                        generated.push(m);
                    }
                    let mut expected: Vec<_> = all
                        .iter()
                        .copied()
                        .filter(|m| !q || b.checked || b.at(m.to()) != 0)
                        .collect();
                    if expected.contains(&hash) {
                        assert_eq!(generated[0], hash);
                    }
                    expected.sort_by_key(|m| m.0);
                    generated.sort_by_key(|m| m.0);
                    assert_eq!(generated, expected, "{fen}");
                }
            }
        }
    }
}
