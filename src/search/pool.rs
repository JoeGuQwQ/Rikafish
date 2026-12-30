//! Persistent, NUMA-bound workers. State stays local between moves of a game.
//! No search references escape a job, and only worker zero publishes a result.
use super::{Control, Histories, Limits, MAX, Picker, Shared, Worker, format_score, wdl};
use crate::{
    board::{Board, Move},
    nnue::{Evaluator, Network},
    numa::Policy,
    rules::History,
    tt::Table,
    uci_out,
};
use std::{
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

pub(super) struct State {
    pub eval: Evaluator,
    pub stats: Histories,
    pub pickers: Vec<Picker>,
}
impl Default for State {
    fn default() -> Self {
        Self {
            eval: Evaluator::default(),
            stats: Histories::default(),
            pickers: vec![Picker::default(); MAX],
        }
    }
}
pub(super) struct ResultLine {
    pub line: Vec<Move>,
    pub depth: usize,
    pub score: i32,
    pub seldepth: usize,
}
struct Job {
    root: Board,
    history: History,
    limits: Limits,
    moves: Vec<(Move, bool)>,
    control: Arc<Control>,
    net: Arc<Network>,
    tt: Arc<Table>,
}
enum Role {
    Main(Receiver<ResultLine>, Sender<()>),
    Helper(Sender<ResultLine>),
}
enum Message {
    Run(Arc<Job>, Role),
    Clear(Sender<()>),
    Exit,
}
struct Thread {
    tx: Sender<Message>,
    join: Option<JoinHandle<()>>,
}
impl Drop for Thread {
    fn drop(&mut self) {
        let _ = self.tx.send(Message::Exit);
        if let Some(h) = self.join.take() {
            let _ = h.join();
        }
    }
}
#[derive(Default)]
pub struct Pool {
    workers: Vec<Thread>,
}
pub struct Running {
    pub control: Arc<Control>,
    done: Receiver<()>,
}
impl Running {
    pub fn join(self, stop: bool) -> Result<u64, String> {
        if stop {
            self.control.stop();
        }
        self.done
            .recv()
            .map_err(|_| "worker stopped without a search result".to_string())?;
        Ok(self.control.nodes())
    }
}
impl Pool {
    pub fn configure(&mut self, policy: &Policy, n: usize) -> Result<(), String> {
        if self.workers.len() == n {
            return Ok(());
        }
        let mut workers = Vec::with_capacity(n);
        for (id, mask) in policy.assignments(n).into_iter().enumerate() {
            let (tx, rx) = mpsc::channel();
            let (ready, init) = mpsc::channel();
            let h = thread::Builder::new()
                .name(format!("rikafish-{id}"))
                .stack_size(4 << 20)
                .spawn(move || {
                    if let Err(err) = Policy::bind(mask) {
                        let _ = ready.send(Err(err));
                        return;
                    }
                    let mut state = State::default();
                    if ready.send(Ok(())).is_err() {
                        return;
                    }
                    while let Ok(command) = rx.recv() {
                        match command {
                            Message::Exit => break,
                            Message::Clear(done) => {
                                state = State::default();
                                let _ = done.send(());
                            }
                            Message::Run(job, role) => run(&job, id, role, &mut state),
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
            workers.push(Thread { tx, join: Some(h) });
            init.recv()
                .map_err(|_| "worker initialization failed".to_string())??;
        }
        self.workers = workers;
        Ok(())
    }
    pub fn clear(&self) {
        let (tx, rx) = mpsc::channel();
        for w in &self.workers {
            let _ = w.tx.send(Message::Clear(tx.clone()));
        }
        drop(tx);
        for _ in rx {}
    }
    pub fn start(
        &self,
        root: Board,
        history: History,
        limits: Limits,
        net: Arc<Network>,
        tt: Arc<Table>,
    ) -> Result<Running, String> {
        let Some((main, others)) = self.workers.split_first() else {
            return Err("empty worker pool".into());
        };
        let control = Arc::new(Control::new(limits.ponder));
        let mut moves = Vec::new();
        if let Some(requested) = &limits.moves {
            for &m in requested {
                if root.is_legal(m) && !moves.contains(&m) {
                    moves.push(m);
                }
            }
        }
        if moves.is_empty() {
            root.generate(false, |m| moves.push(m));
        }
        // Compute check flags once, shared by all threads and iterations.
        let moves = moves
            .into_iter()
            .map(|m| (m, root.child(m).checked))
            .collect();
        tt.new_search();
        let job = Arc::new(Job {
            root,
            history,
            limits,
            moves,
            control: control.clone(),
            net,
            tt,
        });
        let (tx, rx) = mpsc::channel();
        let (done, wait) = mpsc::channel();
        for thread in others {
            if thread
                .tx
                .send(Message::Run(job.clone(), Role::Helper(tx.clone())))
                .is_err()
            {
                control.stop();
                return Err("helper unavailable".into());
            }
        }
        drop(tx);
        if main
            .tx
            .send(Message::Run(job, Role::Main(rx, done)))
            .is_err()
        {
            control.stop();
            return Err("main worker unavailable".into());
        }
        Ok(Running {
            control,
            done: wait,
        })
    }
}
fn run(job: &Job, id: usize, role: Role, state: &mut State) {
    let b = &job.root;
    let c = &job.control;
    let s = Shared {
        net: &job.net,
        tt: &job.tt,
        control: c,
        limits: &job.limits,
    };
    if job.moves.is_empty() {
        if let Role::Main(_, done) = role {
            if job.limits.silent {
                let _ = done.send(());
                return;
            }
            uci_out!("info depth 0 score mate 0");
            wait_release(job);
            uci_out!("bestmove (none)");
            let _ = done.send(());
        }
        return;
    }
    let mut worker = Worker::new(&s, id, job.history.clone(), &job.moves, state);
    let result = worker.run(b);
    match role {
        Role::Helper(tx) => {
            let _ = tx.send(result);
        }
        Role::Main(rx, done) => {
            c.halt();
            let mut results = vec![result];
            results.extend(rx);
            wait_release(job);
            let limits = &job.limits;
            if limits.silent {
                let _ = done.send(());
                return;
            }
            let pick = if limits.skill.is_none()
                && limits.multipv <= 1
                && limits.depth == 0
                && limits.mate == 0
            {
                choose(&results)
            } else {
                0
            };
            let chosen = &results[pick];
            let ms = s.elapsed().max(1);
            let nodes = c.nodes();
            let nps = nodes.saturating_mul(1000) / ms;
            if pick != 0 {
                let w = if limits.wdl {
                    format!(" wdl {}", wdl(chosen.score, b))
                } else {
                    String::new()
                };
                uci_out!(
                    "info depth {} seldepth {} multipv 1 score {}{w} nodes {nodes} nps {nps} hashfull {} tbhits 0 time {ms} pv {}",
                    chosen.depth,
                    chosen.seldepth,
                    format_score(chosen.score, b, limits.score_type),
                    job.tt.hashfull(),
                    chosen
                        .line
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
            uci_out!(
                "info nodes {nodes} nps {nps} time {ms} hashfull {}",
                s.tt.hashfull()
            );
            let best = &chosen.line;
            let ponder = best.get(1).copied().or_else(|| {
                let next = b.child(best[0]);
                s.tt.get(super::tt_key(&next), 1)
                    .map(|e| e.mv)
                    .filter(|&m| next.is_legal(m))
            });
            if let Some(m) = ponder {
                uci_out!("bestmove {} ponder {m}", best[0]);
            } else {
                uci_out!("bestmove {}", best[0]);
            }
            let _ = done.send(());
        }
    }
}
fn wait_release(job: &Job) {
    while job.control.waiting(job.limits.infinite) {
        thread::sleep(Duration::from_millis(1));
    }
}
// Weight complete iterations only. Do not let a shallow consensus outvote a
// forced win or prefer an already proven shorter loss.
fn choose(results: &[ResultLine]) -> usize {
    if results.len() == 1 {
        return 0;
    }
    let mut candidates: Vec<_> = results
        .iter()
        .enumerate()
        .filter(|(_, r)| r.depth != 0)
        .collect();
    if let Some((i, _)) = candidates
        .iter()
        .filter(|(_, r)| r.score > 31000)
        .max_by_key(|(_, r)| r.score)
    {
        return *i;
    }
    if candidates.iter().all(|(_, r)| r.score < -31000) {
        return candidates
            .iter()
            .max_by_key(|(_, r)| r.score)
            .map_or(0, |(i, _)| *i);
    }
    candidates.retain(|(_, r)| r.score >= -31000);
    let floor = candidates.iter().map(|(_, r)| r.score).min().unwrap_or(0);
    let mut winner = 0;
    let mut high = 0;
    for &(i, r) in &candidates {
        let votes: usize = candidates
            .iter()
            .filter(|(_, v)| v.line[0] == r.line[0])
            .map(|(_, v)| v.depth * (v.score - floor + 32).min(480) as usize)
            .sum();
        if votes > high || votes == high && r.depth > results[winner].depth {
            high = votes;
            winner = i;
        }
    }
    winner
}
