use crate::{attacks::TABLES, nnue::MIRROR};
use std::fmt;

pub const START: &str = "rnbakabnr/9/1c5c1/p1p1p1p1p/9/9/P1P1P1P1P/1C5C1/9/RNBAKABNR w - - 0 1";
const PIECES: &[u8; 16] = b" RACPNBK racpnbk";
pub const R: usize = 1;
pub const A: usize = 2;
pub const C: usize = 3;
pub const P: usize = 4;
pub const N: usize = 5;
pub const B: usize = 6;
pub const K: usize = 7;
pub const VALUE: [i32; 8] = [0, 1305, 219, 773, 144, 720, 187, 30000];
pub const SIDE: u64 = 1;
pub const fn bit(s: usize) -> u128 {
    1u128 << s
}
#[inline(always)]
pub fn pop(set: &mut u128) -> usize {
    let s = set.trailing_zeros() as usize;
    *set &= *set - 1;
    s
}
pub fn valid(p: usize, s: usize) -> bool {
    let x = s % 9;
    let y = if p >= 8 { 9 - s / 9 } else { s / 9 };
    match p & 7 {
        K => y < 3 && (3..=5).contains(&x),
        A => matches!((x, y), (3 | 5, 0 | 2) | (4, 1)),
        B => matches!((x, y), (2 | 6, 0 | 4) | (0 | 4 | 8, 2)),
        P => y >= 5 || y >= 3 && x.is_multiple_of(2),
        R | N | C => true,
        _ => false,
    }
}
// Match upstream zobrist.h. The low bit encodes the side to move.
static KEYS: [[u64; 90]; 16] = {
    let mut out = [[0; 90]; 16];
    let mut state = 1070372u64;
    let mut i = 90;
    while i < 1440 {
        if i / 90 != 8 {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            out[i / 90][i % 90] = state.wrapping_mul(2685821657736338717) << 1;
        }
        i += 1;
    }
    out
};
pub(crate) fn clock_key(n: u64) -> u64 {
    n.wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407)
        << 1
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Move(pub u16);
impl Move {
    pub fn new(f: usize, t: usize) -> Self {
        Self(((f << 7) | t) as u16)
    }
    pub fn from(self) -> usize {
        self.0 as usize >> 7
    }
    pub fn to(self) -> usize {
        self.0 as usize & 127
    }
    pub fn parse(s: &str) -> Option<Self> {
        let &[a, b, c, d] = s.as_bytes() else {
            return None;
        };
        let square = |x: u8, y: u8| {
            if (b'a'..=b'i').contains(&x) && y.is_ascii_digit() {
                Some((x - b'a' + 9 * (y - b'0')) as usize)
            } else {
                None
            }
        };
        Some(Self::new(square(a, b)?, square(c, d)?))
    }
}
impl fmt::Display for Move {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if self.0 == 0 {
            return write!(f, "0000");
        }
        for s in [self.from(), self.to()] {
            write!(f, "{}{}", (b'a' + (s % 9) as u8) as char, s / 9)?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct Board {
    pub sq: [u8; 90],
    pub bb: [u128; 16],
    pub colors: [u128; 2],
    pub side: usize,
    pub key: u64,
    pub material: i32,
    pub(crate) mid: [i64; 2],
    pub clock: u16,
    pub checks: [u16; 2],
    pub checked: bool,
    pub ply: u32,
}
impl Board {
    pub fn start() -> Self {
        Self::parse(START).unwrap()
    }
    pub fn parse(fen: &str) -> Result<Self, String> {
        Self::parse_with_limit(fen, 120)
    }
    pub fn parse_with_limit(fen: &str, limit: u16) -> Result<Self, String> {
        let mut fields = fen.split_whitespace();
        let ranks: Vec<_> = fields.next().unwrap_or("").split('/').collect();
        if ranks.len() != 10 {
            return Err("expected ten ranks".into());
        }
        let side = match fields.next() {
            Some("b") => 1,
            Some("w" | "r") | None => 0,
            _ => return Err("bad side".into()),
        };
        let mut num = fields
            .skip(2)
            .map(|v| v.parse::<u32>().map_err(|_| "bad counter"));
        let clock = num.next().transpose()?.unwrap_or(0);
        let turn = num.next().transpose()?.unwrap_or(1).max(1);
        if clock >= u32::from(limit) || turn > 100000 {
            return Err("counter out of range".into());
        }
        let mut b = Self {
            sq: [0; 90],
            bb: [0; 16],
            colors: [0; 2],
            side,
            key: SIDE * side as u64,
            material: 0,
            mid: [0; 2],
            clock: clock as u16,
            checks: [0; 2],
            checked: false,
            ply: (turn - 1) * 2 + side as u32,
        };
        for (y, rank) in ranks.iter().rev().enumerate() {
            let mut x = 0;
            for ch in rank.bytes() {
                if (b'1'..=b'9').contains(&ch) {
                    x += (ch - b'0') as usize;
                    continue;
                }
                let ch = match ch {
                    b'H' => b'N',
                    b'h' => b'n',
                    b'E' => b'B',
                    b'e' => b'b',
                    v => v,
                };
                let p = PIECES
                    .iter()
                    .position(|&c| c == ch)
                    .ok_or("unknown piece")?;
                let s = y * 9 + x;
                if x >= 9 || !valid(p, s) {
                    return Err("invalid piece square".into());
                }
                b.sq[s] = p as u8;
                b.bb[p] |= bit(s);
                b.colors[p >> 3] |= bit(s);
                b.key ^= KEYS[p][s];
                if b.bb[p].count_ones() > if p & 7 == P { 5 } else { 2 } {
                    return Err("invalid piece count".into());
                }
                b.mid[p >> 3] += MIRROR[p][s];
                if p & 7 != K {
                    b.material += VALUE[p & 7];
                }
                x += 1;
            }
            if x != 9 {
                return Err("rank width must be nine".into());
            }
        }
        for (p, pieces) in b.bb.iter().enumerate().skip(1) {
            let n = pieces.count_ones();
            if (p & 7 == K && n != 1) || n > if p & 7 == P { 5 } else { 2 } {
                return Err("invalid piece count".into());
            }
        }
        if b.in_check(1 - side) {
            return Err("side not to move is in check".into());
        }
        b.checked = b.in_check(side);
        Ok(b)
    }
    pub fn flipped(&self) -> Result<Self, String> {
        let fen = self.fen();
        let layout = fen
            .split_whitespace()
            .next()
            .unwrap()
            .split('/')
            .rev()
            .collect::<Vec<_>>()
            .join("/");
        let layout: String = layout
            .chars()
            .map(|c| {
                if c.is_ascii_lowercase() {
                    c.to_ascii_uppercase()
                } else {
                    c.to_ascii_lowercase()
                }
            })
            .collect();
        Self::parse_with_limit(
            &format!(
                "{layout} {} - - {} {}",
                if self.side == 0 { "b" } else { "w" },
                self.clock,
                1 + self.ply / 2
            ),
            u16::MAX,
        )
    }
    pub fn diagram(&self, key: u64) -> String {
        use std::fmt::Write;
        const BORDER: &str = " +---+---+---+---+---+---+---+---+---+";
        let mut text = format!("\n{BORDER}\n");
        for y in (0..10).rev() {
            for x in 0..9 {
                text.push_str(" | ");
                text.push(PIECES[self.at(y * 9 + x)] as char);
            }
            writeln!(text, " | {y}\n{BORDER}").unwrap();
        }
        write!(
            text,
            "   a   b   c   d   e   f   g   h   i\n\nFen: {}\nKey: {key:016X}\nCheckers: ",
            self.fen()
        )
        .unwrap();
        let mut attackers = TABLES.checkers(self, self.side, self.king(self.side), self.occ());
        while attackers != 0 {
            let s = pop(&mut attackers);
            write!(text, "{}{} ", (b'a' + (s % 9) as u8) as char, s / 9).unwrap();
        }
        text
    }
    pub fn fen(&self) -> String {
        let mut out = String::new();
        for y in (0..10).rev() {
            let mut empty = 0;
            for x in 0..9 {
                let p = self.at(y * 9 + x);
                if p == 0 {
                    empty += 1;
                } else {
                    if empty != 0 {
                        out.push((b'0' + empty) as char);
                        empty = 0;
                    }
                    out.push(PIECES[p] as char);
                }
            }
            if empty != 0 {
                out.push((b'0' + empty) as char);
            }
            if y != 0 {
                out.push('/');
            }
        }
        format!(
            "{} {} - - {} {}",
            out,
            if self.side == 0 { "w" } else { "b" },
            self.clock,
            1 + self.ply / 2
        )
    }
    #[inline]
    pub fn at(&self, s: usize) -> usize {
        self.sq[s] as usize
    }
    #[inline]
    pub fn occ(&self) -> u128 {
        self.colors[0] | self.colors[1]
    }
    #[inline]
    pub fn king(&self, c: usize) -> usize {
        self.bb[8 * c + K].trailing_zeros() as usize
    }
    pub fn in_check(&self, c: usize) -> bool {
        TABLES.checkers(self, c, self.king(c), self.occ()) != 0
    }
    pub fn is_legal(&self, m: Move) -> bool {
        let (f, t) = (m.from(), m.to());
        if f >= 90
            || t >= 90
            || self.colors[self.side] & bit(f) == 0
            || self.colors[self.side] & bit(t) != 0
            || self.at(t) & 7 == K
        {
            return false;
        }
        TABLES.moves(self.at(f), f, self.occ()) & bit(t) != 0 && self.safe(m)
    }
    #[inline]
    pub fn safe(&self, m: Move) -> bool {
        let (f, t) = (m.from(), m.to());
        let king = self.king(self.side);
        let k = if f == king { t } else { king };
        TABLES.checkers(self, self.side, k, self.occ() & !bit(f) | bit(t)) & !bit(t) == 0
    }
    /// Iterate legal moves without allocating. Away from the king's rays and horse legs,
    /// changing occupancy cannot expose check (including adding a cannon screen).
    #[inline]
    pub fn generate(&self, captures: bool, emit: impl FnMut(Move)) {
        self.walk::<false>(
            if captures {
                self.colors[1 - self.side]
            } else {
                !self.colors[self.side]
            },
            emit,
        );
    }
    #[inline]
    pub(crate) fn quiets(&self, emit: impl FnMut(Move)) {
        self.walk::<false>(!self.occ(), emit);
    }
    #[inline]
    fn walk<const COUNT: bool>(&self, mask: u128, mut emit: impl FnMut(Move)) -> u64 {
        let mut n = 0;
        let a = &*TABLES;
        let mut src = self.colors[self.side];
        let occ = self.occ();
        let k = self.king(self.side);
        let them = 8 * (1 - self.side);
        let rays = a.lines[k];
        let mut sliders = (self.bb[them + C] | self.bb[them + R] | self.bb[them + K]) & rays;
        let mut dangerous = 0;
        let mut pinned = a.influence[k] & !rays;
        while sliders != 0 {
            let t = pop(&mut sliders);
            let (lo, hi) = (k.min(t), k.max(t));
            let between = (bit(hi) - bit(lo + 1)) & rays & a.lines[t];
            let blockers = between & occ;
            if self.at(t) & 7 == C {
                if blockers == 0 {
                    dangerous |= between;
                } else if blockers.count_ones() == 2 {
                    pinned |= blockers;
                }
            } else if blockers.is_power_of_two() {
                pinned |= blockers;
            }
        }
        while src != 0 {
            let f = pop(&mut src);
            let mut targets = a.moves(self.at(f), f, occ) & mask;
            let mut risky = if self.checked || f == k || bit(f) & pinned != 0 {
                targets
            } else {
                targets & dangerous & !occ
            };
            targets ^= risky;
            if COUNT {
                n += targets.count_ones() as u64;
            } else {
                while targets != 0 {
                    emit(Move::new(f, pop(&mut targets)));
                }
            }
            while risky != 0 {
                let t = pop(&mut risky);
                if a.checkers(
                    self,
                    self.side,
                    if f == k { t } else { k },
                    occ ^ bit(f) | bit(t),
                ) & !bit(t)
                    == 0
                {
                    if COUNT {
                        n += 1;
                    } else {
                        emit(Move::new(f, t));
                    }
                }
            }
        }
        n
    }
    pub fn play(&mut self, m: Move) {
        let (f, t) = (m.from(), m.to());
        let (p, q) = (self.at(f), self.at(t));
        let us = self.side;
        self.side ^= 1;
        self.key ^= KEYS[p][f] ^ KEYS[p][t] ^ KEYS[q][t] ^ SIDE;
        self.mid[us] += MIRROR[p][t] - MIRROR[p][f];
        self.colors[us] ^= bit(f) | bit(t);
        self.bb[p] ^= bit(f) | bit(t);
        self.sq[t] = p as u8;
        self.sq[f] = 0;
        self.ply += 1;
        if q != 0 {
            self.colors[self.side] ^= bit(t);
            self.bb[q] ^= bit(t);
            self.material -= VALUE[q & 7];
            self.mid[self.side] -= MIRROR[q][t];
            self.clock = 0;
            self.checks = [0; 2];
        }
        let checked = self.in_check(self.side);
        if q == 0 {
            if checked {
                self.checks[us] += 1;
            }
            if !checked || self.checks[us] <= 10 {
                if self.checks[self.side] > 10 && self.checked {
                    self.checks[self.side] += 1;
                } else {
                    self.clock = self.clock.saturating_add(1);
                }
            }
        }
        self.checked = checked;
    }
    pub fn child(&self, m: Move) -> Self {
        let mut b = *self;
        b.play(m);
        b
    }
    pub fn perft(&self, depth: u32) -> u64 {
        if depth == 0 {
            return 1;
        }
        let mut n = 0;
        if depth == 1 {
            return self.walk::<true>(!self.colors[self.side], |_| {});
        } else {
            self.generate(false, |m| n += self.child(m).perft(depth - 1));
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn start_perft() {
        let b = Board::start();
        assert_eq!(b.fen(), START);
        for (d, n) in [1, 44, 1920, 79666, 3290240].into_iter().enumerate() {
            assert_eq!(b.perft(d as u32), n);
        }
    }
    #[test]
    fn round_trip() {
        let mut b = Board::start();
        for m in ["h2e2", "h9g7", "h0g2", "i9h9", "g3g4"] {
            let m = Move::parse(m).unwrap();
            assert!(b.is_legal(m));
            b.play(m);
            let c = Board::parse(&b.fen()).unwrap();
            assert_eq!(b.key, c.key);
            assert_eq!(b.bb, c.bb);
            assert_eq!(b.mid, c.mid);
        }
    }
}
