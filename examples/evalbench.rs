//! Deterministic sibling / descendant NNUE benchmark (no move ordering or search).
use rikafish::{
    board::Board,
    nnue::{Evaluator, Network},
};
use std::{hint::black_box, time::Instant};
fn corpus(b: Board, ply: usize, states: &mut Vec<(Board, usize)>) {
    states.push((b, ply));
    if ply < 3 {
        let mut n = 0;
        b.generate(false, |m| {
            if n < 9 {
                n += 1;
                corpus(b.child(m), ply + 1, states);
            }
        });
    }
}
fn main() {
    let net = Network::load("pikafish.nnue").unwrap();
    let mut states = Vec::new();
    for fen in include_str!("../tests/positions.fen").lines() {
        corpus(Board::parse(fen).unwrap(), 0, &mut states);
    }
    let mut e = Evaluator::default();
    for rep in 0..8 {
        let start = Instant::now();
        let mut sum = 0i64;
        for _ in 0..4 {
            for (b, ply) in &states {
                sum = sum
                    .wrapping_mul(31)
                    .wrapping_add(black_box(e.score(b, &net, *ply)) as i64);
            }
        }
        let n = 4 * states.len();
        println!(
            "{rep}: {n} evals, checksum {sum}, {:.2} ns/eval",
            start.elapsed().as_nanos() as f64 / n as f64
        );
    }
}
