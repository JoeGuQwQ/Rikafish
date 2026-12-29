mod diagnostics;
use rikafish::{
    board::{Board, Move},
    nnue::{Evaluator, Network, scale},
    numa::Policy,
    protocol::{self, OPTIONS},
    rules::History,
    search::{self, Limits, Pool, Running},
    time::Clock,
    tt::Table,
    uci_out,
};
use std::{
    env,
    io::{self, BufRead},
    path::PathBuf,
    sync::Arc,
    time::Instant,
};

struct Engine {
    b: Board,
    history: History,
    tt: Arc<Table>,
    net: Option<Arc<Network>>,
    path: PathBuf,
    job: Option<Running>,
    threads: usize,
    multipv: usize,
    clock: Clock,
    policy: Policy,
    pool: Pool,
    wdl: bool,
}
impl Engine {
    fn new() -> Self {
        let mut clock = Clock::default();
        clock.overhead = 10;
        Self {
            b: Board::start(),
            history: History::default(),
            tt: Arc::new(Table::new(16)),
            net: None,
            path: "pikafish.nnue".into(),
            job: None,
            threads: 1,
            multipv: 1,
            clock,
            policy: Policy::default(),
            pool: Pool::default(),
            wdl: false,
        }
    }
    fn join(&mut self, stop: bool) -> Result<u64, String> {
        if let Some(job) = self.job.take() {
            let nodes = job.join(stop)?;
            self.clock.finish(nodes);
            Ok(nodes)
        } else {
            Ok(0)
        }
    }
    fn clear(&mut self) {
        self.tt.clear();
        self.pool.clear();
        self.clock.clear();
    }
    fn network(&mut self) -> Result<Arc<Network>, String> {
        if let Some(n) = &self.net {
            return Ok(n.clone());
        }
        let mut path = self.path.clone();
        if path.is_relative()
            && !path.exists()
            && let Ok(exe) = env::current_exe()
        {
            path = exe.with_file_name(&path);
        }
        let net = Arc::new(
            Network::load(&path).map_err(|e| format!("EvalFile {}: {e}", path.display()))?,
        );
        uci_out!(
            "info string NNUE evaluation using {} (62083, 1024, 32, 32, 1)",
            path.display()
        );
        self.net = Some(net.clone());
        Ok(net)
    }
    fn position(&mut self, args: &[&str]) -> Result<(), String> {
        let i = args
            .iter()
            .position(|&x| x == "moves")
            .unwrap_or(args.len());
        let mut b = match &args[..i] {
            ["startpos"] => Board::start(),
            ["fen", fen @ ..] => Board::parse(&fen.join(" "))?,
            _ => return Err("expected startpos or fen".into()),
        };
        let mut h = History::default();
        for &text in args.iter().skip(i + 1) {
            let m = Move::parse(&text.to_ascii_lowercase())
                .filter(|&m| b.is_legal(m))
                .ok_or_else(|| format!("illegal move {text}"))?;
            h.push(&b, m);
            b.play(m);
        }
        self.b = b;
        self.history = h;
        Ok(())
    }
    fn allocation(&self) {
        uci_out!("info string Available processors: {}", self.policy);
        uci_out!(
            "info string Using {} thread{}",
            self.threads,
            if self.threads == 1 { "" } else { "s" }
        );
    }
    fn option(&mut self, line: &str) -> Result<(), String> {
        let setting = protocol::setting(line)?;
        let v = setting.text;
        let n = setting.number;
        match setting.name {
            "Debug Log File" => {
                protocol::log_file(v).map_err(|e| format!("Debug Log File: {e}"))?
            }
            "NumaPolicy" => {
                let policy = Policy::parse(v)?;
                let mut pool = Pool::default();
                pool.configure(&policy, self.threads)?;
                self.policy = policy;
                self.pool = pool;
                self.tt.clear();
                self.allocation();
            }
            "Threads" => {
                self.pool.configure(&self.policy, n)?;
                if n != self.threads {
                    self.tt.clear();
                }
                self.threads = n;
                self.allocation();
            }
            "Hash" => {
                if self.tt.megabytes() != n {
                    self.tt = Arc::new(Table::try_new(n)?);
                }
            }
            "Clear Hash" => self.clear(),
            "MultiPV" => self.multipv = n,
            "UCI_ShowWDL" => self.wdl = v == "true",
            "Ponder" => self.clock.ponder = v == "true",
            "Move Overhead" => self.clock.overhead = n as u64,
            "nodestime" => self.clock.set_rate(n as u64),
            "EvalFile" => {
                self.path = v.into();
                self.net = None;
                self.clear();
            }
            _ => unreachable!("unregistered option"),
        }
        Ok(())
    }
    fn go(&mut self, args: &[&str]) -> Result<(), String> {
        if let Some(i) = args.iter().position(|&s| s == "perft") {
            let d = args
                .get(i + 1)
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|&d| d <= 10)
                .ok_or("perft depth must be 0..10")?;
            let start = Instant::now();
            let mut nodes = 0;
            if d == 0 {
                nodes = 1;
            } else {
                self.b.generate(false, |m| {
                    let n = self.b.child(m).perft(d - 1);
                    nodes += n;
                    uci_out!("{m}: {n}");
                });
            }
            uci_out!("info string perft time {} us", start.elapsed().as_micros());
            uci_out!("Nodes searched: {nodes}");
            return Ok(());
        }
        let mut l = Limits {
            threads: self.threads,
            multipv: self.multipv,
            wdl: self.wdl,
            ..Limits::default()
        };
        let net = self.network()?;
        self.pool.configure(&self.policy, self.threads)?;
        self.clock.configure(&self.b, args, &mut l)?;
        self.allocation();
        self.job = Some(
            self.pool
                .start(self.b, self.history.clone(), l, net, self.tt.clone())?,
        );
        Ok(())
    }
    fn bench(&mut self, args: &[&str]) -> Result<(), String> {
        let mut runner = Self::new();
        let arg = |i: usize, default: &str| args.get(i).copied().unwrap_or(default).to_owned();
        runner.option(&format!("setoption name Hash value {}", arg(0, "16")))?;
        runner.option(&format!("setoption name Threads value {}", arg(1, "1")))?;
        let limit = arg(2, "13")
            .parse::<u64>()
            .ok()
            .filter(|&n| n > 0)
            .ok_or("expected positive limit")?;
        let source = match arg(3, "default").as_str() {
            "default" => include_str!("../tests/positions.fen").to_owned(),
            "current" => self.b.fen(),
            path => std::fs::read_to_string(path).map_err(|e| e.to_string())?,
        };
        let kind = arg(4, "depth");
        if !matches!(
            kind.as_str(),
            "depth" | "nodes" | "movetime" | "eval" | "perft"
        ) {
            return Err("unknown bench limit type".into());
        }
        if kind == "perft" && limit > 10 {
            return Err("perft depth must be <= 10".into());
        }
        if kind != "perft" {
            runner.net = Some(self.network()?);
        }
        let mut nodes = 0u64;
        let start = Instant::now();
        for (i, fen) in source.lines().filter(|s| !s.trim().is_empty()).enumerate() {
            if fen.starts_with("setoption ") {
                runner.option(fen)?;
                continue;
            }
            runner.b = Board::parse(fen)?;
            uci_out!("info string bench position {}: {fen}", i + 1);
            match kind.as_str() {
                "eval" => runner.command("eval")?,
                "perft" => nodes += runner.b.perft(limit as u32),
                _ => {
                    runner.go(&[&kind, &limit.to_string()])?;
                    nodes += runner.join(false)?;
                }
            }
        }
        let ms = start.elapsed().as_millis().max(1);
        uci_out!(
            "Total time (ms) : {ms}\nNodes searched  : {nodes}\nNodes/second    : {}",
            nodes as u128 * 1000 / ms
        );
        Ok(())
    }
    fn command(&mut self, line: &str) -> Result<(), String> {
        let words = line.split_whitespace().collect::<Vec<_>>();
        let Some((&cmd, args)) = words.split_first() else {
            return Ok(());
        };
        if cmd.starts_with('#') {
            return Ok(());
        }
        if !matches!(cmd, "isready" | "ponderhit" | "uci" | "wait" | "d") {
            self.join(true)?;
        }
        match cmd {
            "uci" => {
                uci_out!(
                    "id name Rikafish {}\nid author Rikafish contributors\n",
                    env!("CARGO_PKG_VERSION")
                );
                for (name, kind) in OPTIONS {
                    uci_out!("option name {name} type {kind}");
                }
                uci_out!("uciok");
            }
            "isready" => {
                if let Err(e) = self.network() {
                    uci_out!("info string ERROR: {e}");
                }
                self.pool.configure(&self.policy, self.threads)?;
                uci_out!("readyok");
            }
            "ucinewgame" => self.clear(),
            "position" => self.position(args)?,
            "setoption" => self.option(line)?,
            "go" => {
                if let Err(e) = self.go(args) {
                    uci_out!("info string ERROR: {e}\nbestmove 0000");
                }
            }
            "bench" => self.bench(args)?,
            "speedtest" => self.speedtest(args)?,
            "compiler" => uci_out!("{}", diagnostics::compiler()),
            "help" | "--help" | "license" | "--license" => diagnostics::help(),
            "flip" => {
                self.b = self.b.flipped()?;
                self.history = History::default();
            }
            "stop" => {}
            "wait" => {
                self.join(false)?;
            }
            "ponderhit" => {
                if let Some(job) = &self.job {
                    job.control.ponderhit();
                }
            }
            "d" => uci_out!("{}", self.b.diagram(self.history.position_key(&self.b))),
            "eval" => self.trace()?,
            _ => return Err(format!("unknown command {cmd}")),
        }
        Ok(())
    }
}
fn main() {
    let mut engine = Engine::new();
    let args = env::args().skip(1).collect::<Vec<_>>();
    if !args.is_empty() {
        if let Err(e) = engine
            .command(&args.join(" "))
            .and_then(|_| engine.join(false))
        {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return;
    }
    for line in io::stdin().lock().lines().map_while(Result::ok) {
        protocol::input(&line);
        if line.trim() == "quit" {
            break;
        }
        if let Err(e) = engine.command(&line) {
            uci_out!("info string ERROR: {e}");
        }
    }
    if let Err(e) = engine.join(true) {
        eprintln!("{e}");
    }
}
