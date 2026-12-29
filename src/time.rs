//! UCI clock parsing and budgeting. The unit is either ms or nodes, never a mix.
use crate::{
    board::{Board, Move},
    search::Limits,
};

#[derive(Default, Debug, Clone, Copy)]
struct Account {
    left: Option<u64>,
    cycle: u64,
    mtg: u64,
}
#[derive(Default)]
pub struct Clock {
    pub overhead: u64,
    pub ponder: bool,
    rate: u64,
    accounts: [Account; 2],
    pending: Option<(usize, u64)>,
}
impl Clock {
    pub fn clear(&mut self) {
        self.accounts = Default::default();
        self.pending = None;
    }
    pub fn set_rate(&mut self, n: u64) {
        if self.rate != n {
            self.clear();
            self.rate = n;
        }
    }
    pub fn finish(&mut self, nodes: u64) {
        if let Some((us, inc)) = self.pending.take() {
            let a = &mut self.accounts[us];
            a.left = Some(
                a.left
                    .unwrap_or(0)
                    .saturating_add(inc)
                    .saturating_sub(nodes),
            );
        }
    }
    pub fn configure(&mut self, b: &Board, args: &[&str], l: &mut Limits) -> Result<(), String> {
        let mut time = [None; 2];
        let mut inc = [0u64; 2];
        let mut mtg = 0;
        let mut movetime = None;
        let mut iter = args.iter().copied().peekable();
        while let Some(token) = iter.next() {
            match token {
                "infinite" => l.infinite = true,
                "ponder" => l.ponder = true,
                "searchmoves" => {
                    let mut moves = vec![];
                    while let Some(m) = iter
                        .peek()
                        .and_then(|s| Move::parse(&s.to_ascii_lowercase()))
                    {
                        iter.next();
                        if b.is_legal(m) {
                            moves.push(m);
                        }
                    }
                    l.moves = Some(moves);
                }
                _ => {
                    let n = iter
                        .next()
                        .and_then(|s| s.parse::<i64>().ok())
                        .ok_or_else(|| format!("missing or invalid go argument: {token}"))?;
                    let value = n.max(0) as u64;
                    match token {
                        "wtime" | "btime" => {
                            time[usize::from(token == "btime")] = Some(n.max(1) as u64)
                        }
                        "winc" | "binc" => inc[usize::from(token == "binc")] = value,
                        "movestogo" => mtg = value,
                        "movetime" => movetime = Some(value.max(1)),
                        "mate" => l.mate = value.clamp(1, 1000) as usize,
                        "nodes" => l.nodes = value.max(1),
                        "depth" => l.depth = value.clamp(1, 1000) as usize,
                        _ => return Err(format!("unknown go argument: {token}")),
                    }
                }
            }
        }
        let us = b.side;
        let unit = self.rate.max(1);
        l.nodes_time = self.rate != 0;
        if let Some(ms) = movetime {
            l.hard_limit = ms.saturating_mul(unit);
            return Ok(());
        }
        if l.infinite {
            return Ok(());
        }
        let Some(ms) = time[us] else { return Ok(()) };
        let add = inc[us].saturating_mul(unit);
        let available = if self.rate != 0 {
            let bank = &mut self.accounts[us];
            if bank.left.is_none() {
                bank.cycle = ms.saturating_sub(inc[us]).saturating_mul(unit);
                bank.left = Some(ms.saturating_mul(unit));
            } else if mtg > bank.mtg && mtg > 0 {
                bank.left = Some(bank.left.unwrap().saturating_add(bank.cycle));
            }
            bank.mtg = mtg;
            self.pending = Some((us, add));
            bank.left.unwrap()
        } else {
            ms
        };
        let scaled = (available / unit).max(1);
        let horizon = if mtg > 0 {
            mtg.clamp(1, 50)
        } else {
            (scaled / 20).clamp(1, 50)
        };
        let reserve = self.overhead.saturating_mul(unit);
        let remaining = available
            .saturating_add(add.saturating_mul(horizon - 1))
            .saturating_sub(reserve.saturating_mul(2 + horizon))
            .max(1);
        let ply = b.ply as f64;
        let (mut fraction, mult) = if mtg == 0 {
            let log_secs = (scaled as f64 / 1000.).log10();
            let urgency = (0.017244
                + (ply + 2.71111).powf(0.43433)
                    * (0.0034013 + 0.00020657 * log_secs).min(0.004536))
            .min(0.20577 * available as f64 / remaining as f64);
            let adjust =
                (0.3356 * (remaining as f64 / unit as f64).log10() - 0.4903).clamp(0.45, 1.9);
            (
                urgency * adjust,
                ((3.7803 + 2.8003 * log_secs).max(2.547) + ply / 13.184).min(7.002),
            )
        } else {
            (
                ((0.88 + ply / 116.4) / horizon as f64)
                    .min(0.88 * available as f64 / remaining as f64),
                1.3 + 0.11 * horizon as f64,
            )
        };
        if self.rate == 0
            && mtg != 1
            && let Some(other) = time[1 - us]
        {
            let lead = (ms as f64 - other as f64) / (1. + ms as f64 + other as f64);
            fraction *= 1. + 0.9 * lead.min(0.);
        }
        let cap = available.saturating_sub(reserve).max(1);
        let optimum = (remaining as f64 * fraction).clamp(1., cap as f64);
        l.hard_limit = (mult * optimum)
            .min(0.8237 * available as f64 - reserve as f64)
            .max(optimum) as u64;
        l.soft_limit = ((if self.ponder { 1.25 } else { 1. }) * optimum) as u64;
        l.soft_limit = l.soft_limit.min(l.hard_limit);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nodes_clock_carries_and_resets() {
        let b = Board::start();
        let mut c = Clock::default();
        c.set_rate(10);
        let mut l = Limits::default();
        c.configure(
            &b,
            &["wtime", "1000", "winc", "10", "movestogo", "2"],
            &mut l,
        )
        .unwrap();
        assert_eq!(c.accounts[0].left, Some(10000));
        c.finish(5100);
        assert_eq!(c.accounts[0].left, Some(5000));
        c.configure(
            &b,
            &["wtime", "1000", "winc", "10", "movestogo", "1"],
            &mut l,
        )
        .unwrap();
        assert_eq!(c.accounts[0].left, Some(5000));
        c.finish(100);
        c.configure(
            &b,
            &["wtime", "1000", "winc", "10", "movestogo", "2"],
            &mut l,
        )
        .unwrap();
        assert_eq!(c.accounts[0].left, Some(14900));
        c.clear();
        assert!(c.accounts[0].left.is_none());
    }
    #[test]
    fn clock_limits() {
        let mut c = Clock {
            overhead: 10,
            ..Default::default()
        };
        let b = Board::start();
        let mut l = Limits::default();
        c.configure(
            &b,
            &["wtime", "60", "btime", "2000", "winc", "100000"],
            &mut l,
        )
        .unwrap();
        assert!((1..=50).contains(&l.hard_limit));
        assert!(l.soft_limit <= l.hard_limit);
        c.configure(&b, &["wtime", "-3"], &mut l).unwrap();
        assert_eq!(l.hard_limit, 1);
        assert!(c.configure(&b, &["depth", "bad"], &mut l).is_err());
    }
}
