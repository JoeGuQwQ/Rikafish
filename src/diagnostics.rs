//! UCI diagnostics (no effect on the search hot path).
use super::{Arc, Board, Engine, Evaluator, History, Instant, Limits, Table, scale, uci_out};
use std::fmt::Write;

pub fn compiler() -> String {
    format!(
        "Compiled by                : {}\nCompilation architecture   : {}\nCompilation settings       : {}",
        env!("RIKA_COMPILER"),
        env!("RIKA_TARGET"),
        env!("RIKA_CARGO_CFG_TARGET_FEATURE")
    )
}
pub fn help() {
    uci_out!(
        "Rikafish is a Xiangqi engine for playing and analyzing via UCI.\nDerived from Pikafish and Stockfish. GNU GPLv3 or later; see LICENSE and AUTHORS.\nNetwork license: https://github.com/official-pikafish/Networks#nnue-license\nUse uci, isready, position startpos, go depth 10, stop, quit.\nDiagnostics: d, flip, eval, compiler, simd, bench, speedtest. See README.md."
    );
}
impl Engine {
    pub fn trace(&mut self) -> Result<(), String> {
        if self.b.checked {
            uci_out!("Final evaluation: none (in check)");
            return Ok(());
        }
        let net = self.network()?;
        let (index, scores) = Evaluator::default().trace(&self.b, &net);
        let raw = scores[index];
        let sign = 1 - 2 * self.b.side as i32;
        let side = if self.b.side == 0 { "White" } else { "Black" };
        let cp = |v| self.score_type.display(v, &self.b) as f64 / 100.;
        let border = "+------------+------------+";
        let mut text = format!(
            "\nNNUE network contributions (Normalized, {side} to move)\n{border}\n|   Bucket   | Evaluation |\n{border}\n"
        );
        for (i, &v) in scores.iter().enumerate() {
            let marker = if i == index {
                " <-- this bucket is used"
            } else {
                ""
            };
            let prefix = match v.signum() {
                -1 => '-',
                0 => ' ',
                _ => '+',
            };
            writeln!(text, "|  {i:<10}|  {prefix}{:6.2}   |{marker}", cp(v).abs()).unwrap();
        }
        uci_out!(
            "{text}{border}\n\nNNUE evaluation          {raw:+} (side to move, internal units)\nNNUE evaluation        {:+.2} (white side)\nFinal evaluation      {:+.2} (white side) [with scaled NNUE, ...]",
            cp(sign * raw),
            cp(sign * scale(raw, &self.b, self.rules))
        );
        Ok(())
    }
    pub fn speedtest(&mut self, args: &[&str]) -> Result<(), String> {
        let param = |idx: usize, default: usize, max: usize| -> Result<usize, String> {
            let Some(text) = args.get(idx) else {
                return Ok(default.clamp(1, max));
            };
            Ok(text
                .parse::<i64>()
                .map_err(|_| format!("invalid speedtest argument {text}"))?
                .clamp(1, max as i64) as usize)
        };
        let threads = param(
            0,
            std::thread::available_parallelism().map_or(1, usize::from),
            *rikafish::protocol::MAX_THREADS,
        )?;
        let mb = param(1, 128 * threads, rikafish::protocol::MAX_HASH_MB)?;
        let seconds = param(2, 150, i32::MAX as usize / 1000)?;
        let net = self.network()?;
        let mut runner = Self::new();
        runner.policy = self.policy.clone();
        runner.tt = Arc::new(Table::try_new(mb)?);
        runner.pool.configure(&runner.policy, threads)?;
        // Same five games, in order, as BenchmarkPositions from the pinned revision.
        let mut cases = vec![];
        let mut ply = 0;
        let mut sum = 0f32;
        for fen in include_str!("../tests/speedtest.fen").lines() {
            if fen.is_empty() {
                ply = 0;
                continue;
            }
            ply += 1;
            let weight = 50000.0 / (15 + ply) as f64;
            sum += weight as f32;
            cases.push((ply, Board::parse(fen)?, weight));
        }
        let scale = (1000 * seconds) as f32 / sum;
        let mut hash_total = [0usize; 2];
        let mut hash_max = [0usize; 2];
        let mut nodes = 0u64;
        let mut elapsed = std::time::Duration::ZERO;
        for warmup in [true, false] {
            let count = if warmup { 3 } else { cases.len() };
            for (i, &(ply, b, weight)) in cases[..count].iter().enumerate() {
                if ply == 1 {
                    runner.clear();
                }
                let l = Limits {
                    threads,
                    hard_limit: ((weight * f64::from(scale)) as u64).max(1),
                    silent: true,
                    rules: self.rules,
                    ..Limits::default()
                };
                eprint!(
                    "\r{} {}/{count}",
                    if warmup {
                        "Warmup position"
                    } else {
                        "Position"
                    },
                    i + 1
                );
                let start = Instant::now();
                let job =
                    runner
                        .pool
                        .start(b, History::default(), l, net.clone(), runner.tt.clone())?;
                let searched = job.join(false)?;
                if !warmup {
                    elapsed += start.elapsed();
                    nodes += searched;
                    for (i, v) in [runner.tt.hashfull(), runner.tt.touched()]
                        .into_iter()
                        .enumerate()
                    {
                        hash_total[i] += v;
                        hash_max[i] = hash_max[i].max(v);
                    }
                }
            }
            eprintln!();
        }
        let ms = elapsed.as_millis().max(1);
        let binding = runner.policy.assignments(threads);
        let binding = if binding.iter().all(|&m| m == 0) {
            "none".to_owned()
        } else {
            format!("{binding:x?}")
        };
        eprintln!(
            "===========================\nVersion                    : Rikafish {}\n{}\nLarge pages                : no\nUser invocation            : speedtest {}\nFilled invocation          : speedtest {threads} {mb} {seconds}\nAvailable processors       : {}\nThread count               : {threads}\nThread binding             : {binding}\nTT size [MiB]              : {mb}\nHash max, avg [per mille]  :\n    single search          : {}, {}\n    single game            : {}, {}\nTotal nodes searched       : {nodes}\nTotal search time [s]      : {:.3}\nNodes/second               : {}",
            env!("CARGO_PKG_VERSION"),
            compiler(),
            args.join(" "),
            runner.policy,
            hash_max[0],
            hash_total[0] / cases.len(),
            hash_max[1],
            hash_total[1] / cases.len(),
            elapsed.as_secs_f64(),
            1000 * nodes as u128 / ms
        );
        Ok(())
    }
}
