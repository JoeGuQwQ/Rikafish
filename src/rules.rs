//! Game history, kept separate from search and the transposition table.
use crate::{attacks::TABLES, board::*};
pub const MATE: i32 = 32000;
#[derive(Clone)]
pub struct History {
    states: Vec<(u64, Move, bool)>,
    start: usize,
    filter: Vec<u16>,
}
impl Default for History {
    fn default() -> Self {
        Self {
            states: Vec::with_capacity(256),
            start: 0,
            filter: vec![0; 1 << 14],
        }
    }
}
fn slot(key: u64) -> usize {
    key as usize & 0x3fff
}
impl History {
    pub fn push(&mut self, b: &Board, m: Move) -> usize {
        let old = self.start;
        self.states.push((b.key, m, b.checked));
        self.filter[slot(b.key)] = self.filter[slot(b.key)].saturating_add(1);
        if m.0 == 0 || b.at(m.to()) != 0 {
            self.start = self.states.len();
        }
        old
    }
    pub fn pop(&mut self, old: usize) {
        let (key, _, _) = self.states.pop().unwrap();
        self.filter[slot(key)] -= 1;
        self.start = old;
    }
    pub fn previous(&self) -> Move {
        self.states.last().map_or(Move(0), |x| x.1)
    }
    #[inline]
    pub fn position_key(&self, b: &Board) -> u64 {
        let age = if b.clock >= 14 {
            clock_key(u64::from((b.clock - 14) / 8))
        } else {
            0
        };
        b.key
            ^ age
            ^ if self.filter[slot(b.key)] != 0 {
                clock_key(14)
            } else {
                0
            }
    }
    pub fn judge(&self, b: &Board, ply: usize) -> Option<i32> {
        self.judge_search(b, ply, &mut 0)
    }
    #[inline]
    pub(crate) fn judge_search(&self, b: &Board, ply: usize, bound: &mut i32) -> Option<i32> {
        let mate = MATE - ply as i32;
        if self.states.len() - self.start >= 4
            && self.filter[slot(b.key)] != 0
            && let Some(v) = self.repetition(b, ply, bound)
        {
            return Some(v);
        }
        if b.clock >= 120 {
            return Some(if has_moves(b) { 0 } else { -mate });
        }
        if b.bb[P] | b.bb[P + 8] | b.bb[N] | b.bb[N + 8] | b.bb[R] | b.bb[R + 8] != 0 {
            return None;
        }
        insufficient(b, mate)
    }
    // A filter hit alone is not sufficient. Reverse the non-capturing moves
    // to verify the placement independently of the 64-bit position key.
    fn repetition(&self, b: &Board, ply: usize, bound: &mut i32) -> Option<i32> {
        let mate = MATE - ply as i32;
        let path = &self.states[self.start.max(self.states.len().saturating_sub(255))..];
        let n = path.len();
        let mut repeats = 0;
        for dist in (4..=n).step_by(2) {
            if path[n - dist].0 != b.key {
                continue;
            }
            let cycle = &path[n - dist..];
            let mut sq = b.sq;
            for &(_, m, _) in cycle.iter().rev() {
                sq.swap(m.from(), m.to());
            }
            if sq != b.sq {
                continue;
            }
            repeats += 1;
            if repeats < 2 && dist >= ply {
                continue;
            }
            let them = cycle.iter().step_by(2).all(|st| st.2);
            let us = cycle.iter().skip(1).step_by(2).all(|st| st.2);
            let score = if us || them {
                them as i32 - us as i32
            } else if cycle.iter().any(|st| st.2) {
                0
            } else {
                chase(*b, cycle)
            };
            if score == 0 || repeats == 2 {
                return Some(score * mate);
            }
            *bound = score;
            if self.filter[slot(b.key)] <= 1 {
                if b.clock < 120
                    && n > dist
                    && path[n - 1].0 == path[n - dist - 1].0
                    && (2..dist).all(|j| self.filter[slot(path[n - j].0)] <= 1)
                {
                    return Some(score * mate);
                }
                break;
            }
        }
        None
    }
}
fn insufficient(b: &Board, mate: i32) -> Option<i32> {
    let cannons = b.bb[C] | b.bb[C + 8];
    let verify = match cannons.count_ones() {
        0 => false,
        1 => {
            let side = if b.bb[C] != 0 { 0 } else { 8 };
            if b.bb[side + A] != 0 {
                return None;
            }
            match (b.bb[8 - side + A].count_ones(), b.bb[side + B] != 0) {
                (0, _) | (1, false) => false,
                (2, true) => return None,
                _ => true,
            }
        }
        2 if b.bb[C] != 0 && b.bb[C + 8] != 0 && b.bb[A] | b.bb[A + 8] == 0 => {
            b.bb[B] | b.bb[B + 8] != 0
        }
        _ => return None,
    };
    if verify {
        let mut any = false;
        let mut win = false;
        b.generate(false, |m| {
            any = true;
            win |= !has_moves(&b.child(m));
        });
        if !any {
            return Some(-mate);
        }
        if win {
            return None;
        }
    }
    Some(0)
}
#[inline]
pub fn has_moves(b: &Board) -> bool {
    let own = b.colors[b.side];
    // A forward pawn step entirely outside the king's lines and horse legs
    // cannot expose a check. This only proves mobility, never immobility.
    if !b.checked {
        let danger = TABLES.influence[b.king(b.side)];
        let pawns = b.bb[b.side * 8 + P] & !danger;
        let forward = if b.side == 0 {
            (pawns << 9) & ((1u128 << 90) - 1)
        } else {
            pawns >> 9
        };
        if forward & !(own | danger) != 0 {
            return true;
        }
    }
    let mut pieces = own;
    while pieces != 0 {
        let from = pop(&mut pieces);
        let mut targets = TABLES.moves(b.at(from), from, b.occ()) & !own;
        while targets != 0 {
            if b.safe(Move::new(from, pop(&mut targets))) {
                return true;
            }
        }
    }
    false
}

// Track a chased piece by identity, not by square. Captures cannot occur in a cycle.
fn chase(mut b: Board, cycle: &[(u64, Move, bool)]) -> i32 {
    let side = b.side;
    let mut masks = [u128::MAX; 2];
    let mut ids: [usize; 90] = std::array::from_fn(|i| i);
    for &(_, m, _) in cycle.iter().rev() {
        let c = 1 - b.side;
        let after = if masks[c] != 0 { chased(b, c, &ids) } else { 0 };
        let (f, t) = (m.from(), m.to());
        let p = b.at(t);
        if p == 0 || b.at(f) != 0 {
            return 0;
        }
        b.sq.swap(f, t);
        ids.swap(f, t);
        b.bb[p] ^= bit(f) | bit(t);
        b.colors[c] ^= bit(f) | bit(t);
        b.side = c;
        masks[c] &= after & !chased(b, c, &ids);
        if masks == [0, 0] {
            return 0;
        }
    }
    (masks[1 - side] != 0) as i32 - (masks[side] != 0) as i32
}
fn pins(b: &Board, c: usize) -> (u128, u128) {
    let king = b.king(c);
    let base = 8 * (1 - c);
    let tables = &*TABLES;
    let mut snipers = tables.lines[king] & (b.bb[base + R] | b.bb[base + C] | b.bb[base + K])
        | tables.horses_to(king, 0) & b.bb[base + N];
    let occ = b.occ() & !(snipers & !b.bb[base + C]);
    let mut pins = 0;
    let mut pinners = 0;
    while snipers != 0 {
        let s = pop(&mut snipers);
        let pt = b.at(s) & 7;
        let between = if pt == N {
            let dy = king as i32 / 9 - s as i32 / 9;
            let dx = king as i32 % 9 - s as i32 % 9;
            bit((s as i32 + dy / 2 * 9 + dx / 2) as usize)
        } else {
            (bit(king.max(s)) - bit(king.min(s) + 1)) & tables.lines[king] & tables.lines[s]
        };
        let blockers = between & if pt == C { b.occ() } else { occ };
        if blockers.count_ones() == if pt == C { 2 } else { 1 } && blockers & b.colors[c] != 0 {
            pins |= blockers;
            pinners |= bit(s);
        }
    }
    (pins, pinners)
}
fn chased(mut b: Board, c: usize, ids: &[usize; 90]) -> u128 {
    b.side = c;
    let mut mask = 0;
    let (pinned, pinners) = pins(&b, c);
    let mut from = b.colors[c] & !(b.bb[K + c * 8] | b.bb[P + c * 8]);
    while from != 0 {
        let f = pop(&mut from);
        let p = b.at(f);
        let mut targets = TABLES.attacks(p, f, b.occ()) & b.colors[1 - c];
        if pinned & bit(f) != 0 {
            targets &= pinners;
        }
        while targets != 0 {
            let t = pop(&mut targets);
            let q = b.at(t) & 7;
            if q == K || q == P && t / 45 != c || !b.safe(Move::new(f, t)) {
                continue;
            }
            if !(matches!(p & 7, N | C) && q == R || matches!(p & 7, A | B) && q & 1 != 0) {
                let child = b.child(Move::new(f, t));
                let mut defenders = TABLES.attackers(&child, t, 1 - c, child.occ());
                let mut protected = false;
                while defenders != 0 {
                    if child.safe(Move::new(pop(&mut defenders), t)) {
                        protected = true;
                        break;
                    }
                }
                if protected {
                    continue;
                }
                if p & 7 == q {
                    let mut reverse = b;
                    reverse.side = 1 - c;
                    if reverse.is_legal(Move::new(t, f)) {
                        continue;
                    }
                }
            }
            mask |= bit(ids[t]);
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repetition() {
        let mut h = History::default();
        let mut b = Board::start();
        for i in 0..2 {
            for s in ["b0c2", "b9c7", "c2b0", "c7b9"] {
                let m = Move::parse(s).unwrap();
                h.push(&b, m);
                b.play(m);
            }
            assert_eq!(h.judge(&b, 0), if i == 0 { None } else { Some(0) });
        }
    }
    #[test]
    fn long_chase_tracks_the_same_horse() {
        let mut b = Board::parse("3k5/9/9/n8/9/9/9/9/1R7/4K4 w - - 0 1").unwrap();
        let mut h = History::default();
        for i in 1..=2 {
            for s in ["b1a1", "a6b4", "a1b1", "b4a6"] {
                let m = Move::parse(s).unwrap();
                assert!(b.is_legal(m));
                h.push(&b, m);
                b.play(m);
            }
            assert_eq!(h.judge(&b, 0), if i == 2 { Some(-MATE) } else { None });
        }
    }
    #[test]
    fn rule60_and_capture() {
        let b = Board::parse(&START.replace("0 1", "119 1")).unwrap();
        let h = History::default();
        assert_eq!(h.judge(&b, 0), None);
        let quiet = b.child(Move::parse("b0c2").unwrap());
        assert_eq!(h.judge(&quiet, 0), Some(0));
        let capture = b.child(Move::parse("h2h9").unwrap());
        assert_eq!(capture.clock, 0);
        assert_eq!(h.judge(&capture, 0), None);
        let b = Board::parse("4k4/3R5/9/9/4P4/9/9/9/9/4K4 w - - 119 1").unwrap();
        assert_eq!(
            h.judge(&b.child(Move::parse("e0f0").unwrap()), 1),
            Some(1 - MATE)
        );
        assert!(Board::parse(&START.replace("0 1", "120 1")).is_err());
    }
    #[test]
    fn long_check() {
        let mut b = Board::parse("4k4/3R5/9/9/4P4/9/9/9/9/4K4 w - - 0 1").unwrap();
        let mut h = History::default();
        for _ in 0..2 {
            for s in ["d8e8", "e9d9", "e8d8", "d9e9"] {
                let m = Move::parse(s).unwrap();
                assert!(b.is_legal(m));
                h.push(&b, m);
                b.play(m);
            }
        }
        assert_eq!(h.judge(&b, 0), Some(-MATE));
    }
}
