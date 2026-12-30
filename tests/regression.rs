use rikafish::{
    board::{Board, Move},
    nnue::{Evaluator, Network, scale},
    rules::has_moves,
};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn cases() -> impl Iterator<Item = (Board, u64, Option<i32>)> {
    let fens = include_str!("positions.fen").lines();
    let expected = include_str!("reference.tsv").lines();
    assert_eq!(fens.clone().count(), 49);
    assert_eq!(expected.clone().count(), 49);
    fens.zip(expected).map(|(fen, line)| {
        let (count, score) = line.split_once('\t').unwrap();
        let raw = (score != "none").then(|| score.parse().unwrap());
        (Board::parse(fen).unwrap(), count.parse().unwrap(), raw)
    })
}

#[test]
fn upstream_perft() {
    for (b, n, score) in cases() {
        assert_eq!(b.checked, score.is_none());
        assert_eq!(b.perft(3), n, "{}", b.fen());
        let mut all = Vec::new();
        b.generate(false, |m| {
            assert!(b.is_legal(m));
            all.push(m);
        });
        assert_eq!(has_moves(&b), !all.is_empty());
        for f in 0..90 {
            for t in 0..90 {
                let m = Move::new(f, t);
                if b.is_legal(m) {
                    assert!(all.contains(&m));
                }
            }
        }
    }
}

#[test]
fn stalemate_loses_without_check() {
    let b = Board::parse("4k4/3R5/9/9/4P4/9/9/9/9/5K3 b - - 1 1").unwrap();
    assert!(!b.checked);
    assert!(!has_moves(&b));
}

#[test]
#[ignore = "requires pinned pikafish.nnue"]
fn upstream_evals_and_sibling_updates() {
    let net = Network::load("pikafish.nnue").unwrap();
    let mut e = Evaluator::default();
    for (b, _, score) in cases() {
        if let Some(score) = score {
            assert_eq!(e.raw(&b, &net), score, "{}", b.fen());
        }
        b.generate(false, |m| {
            let child = b.child(m);
            let mut fresh = Evaluator::default();
            assert_eq!(
                e.score(&child, &net, 1),
                scale(fresh.raw(&child, &net), &child),
                "{} {m}",
                b.fen()
            );
        });
    }
}

#[test]
#[ignore = "requires pinned pikafish.nnue"]
fn tactical_pvs_end_in_mate() {
    for (idx, mate, best) in [(38, 4, "d8d9"), (44, 2, "c9d7")] {
        let (mut board, _, _) = cases().nth(idx - 1).unwrap();
        let text = uci(&format!(
            "position fen {}\ngo nodes 30000\nwait\nquit\n",
            board.fen()
        ));
        let last = text
            .lines()
            .rfind(|l| l.starts_with("info depth "))
            .unwrap();
        assert!(last.contains(&format!("score mate {mate} ")), "{text}");
        assert!(text.contains(&format!("bestmove {best}")), "{text}");
        let line = last.split_once(" pv ").unwrap().1;
        assert_eq!(line.split_whitespace().count(), mate * 2 - 1);
        for s in line.split_whitespace() {
            let m = Move::parse(s).unwrap();
            assert!(board.is_legal(m), "{line} {s}");
            board.play(m);
        }
        assert!(!has_moves(&board));
    }
}

fn uci(commands: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rikafish"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(commands.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}
#[test]
fn standard_uci_options() {
    let output = uci("uci\nquit\n");
    let options = output
        .lines()
        .filter(|line| line.starts_with("option "))
        .collect::<Vec<_>>();
    let expected = include_str!("uci-20260925.txt")
        .replace(
            "max 1024",
            &format!("max {}", *rikafish::protocol::MAX_THREADS),
        )
        .replace(
            "max 33554432",
            &format!("max {}", rikafish::protocol::MAX_HASH_MB),
        );
    assert_eq!(options, expected.lines().collect::<Vec<_>>());
    assert!(output.trim_end().ends_with("uciok"));
}

#[test]
fn rejects_invalid_position_without_mutating_board() {
    let text =
        uci("uci\nposition startpos moves h2e2\nposition startpos moves h2e2 h2h3\nd\nquit\n");
    assert!(text.contains("uciok") && text.contains("illegal move h2h3"));
    assert!(text.contains(&Board::start().child(Move::parse("h2e2").unwrap()).fen()));
}
#[test]
#[ignore = "requires pinned pikafish.nnue"]
fn uci_search() {
    let text = uci(
        "isready\nsetoption name Threads value 2\nsetoption name MultiPV value 2\nsetoption name ScoreType value Elo\nposition startpos\ngo depth 4 searchmoves h2e2 b2e2\nwait\ngo infinite\nstop\nposition fen 4k4/3R5/9/9/4P4/9/9/9/9/4K4 w - - 0 1\ngo depth 2\nwait\nquit\n",
    );
    assert!(
        text.contains("readyok") && text.contains("multipv 2 score cp") && text.contains(" wdl ")
    );
    assert!(text.contains("score mate 1"));
    let moves: Vec<_> = text
        .lines()
        .filter_map(|s| s.strip_prefix("bestmove "))
        .collect();
    assert_eq!(moves.len(), 3, "{text}");
    assert!(matches!(
        moves[0].split_whitespace().next(),
        Some("b2e2" | "h2e2")
    ));
}
