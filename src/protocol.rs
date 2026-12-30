//! Single source for the UCI option schema. Keep registration order identical
//! to Pikafish 2026-09-25 standard (not Complex or GitHub master).
use std::{
    fmt,
    fs::File,
    io::{self, Write},
    sync::{LazyLock, Mutex},
};

#[derive(Clone, Copy)]
pub enum Kind {
    String(&'static str),
    Check(bool),
    Combo(&'static [&'static str]),
    Spin(usize, usize, usize),
    Button,
}
use Kind::*;
pub const MAX_HASH_MB: usize = if usize::BITS == 64 { 33_554_432 } else { 2048 };

fn thread_limit(logical_cpus: usize) -> usize {
    logical_cpus.saturating_mul(4).max(1024)
}

pub static MAX_THREADS: LazyLock<usize> = LazyLock::new(|| {
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    #[cfg(all(windows, target_pointer_width = "64"))]
    let cpus = {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetActiveProcessorCount(group: u16) -> u32;
        }
        // SAFETY: ALL_PROCESSOR_GROUPS queries every active Windows group.
        cpus.max(unsafe { GetActiveProcessorCount(u16::MAX) } as usize)
    };
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    let cpus = {
        unsafe extern "C" {
            fn get_nprocs() -> std::ffi::c_int;
        }
        // SAFETY: glibc reports online CPUs independently of process affinity.
        cpus.max(unsafe { get_nprocs() }.max(0) as usize)
    };
    thread_limit(cpus)
});

pub const MOVE_OVERHEAD: usize = 30;
pub static OPTIONS: LazyLock<[(&str, Kind); 20]> = LazyLock::new(|| {
    [
        ("Debug Log File", String("<empty>")),
        ("NumaPolicy", String("auto")),
        ("Threads", Spin(1, 1, *MAX_THREADS)),
        ("Hash", Spin(16, 1, MAX_HASH_MB)),
        ("Clear Hash", Button),
        ("Ponder", Check(false)),
        ("MultiPV", Spin(1, 1, 128)),
        ("Move Overhead", Spin(MOVE_OVERHEAD, 0, 5000)),
        ("nodestime", Spin(0, 0, 10000)),
        ("Skill Level", Spin(20, 0, 20)),
        ("Mate Threat Depth", Spin(10, 0, 10)),
        (
            "Repetition Rule",
            Combo(&[
                "AsianRule",
                "ChineseRule",
                "SkyRule",
                "ComputerRule",
                "YitianRule",
                "AllowChase",
                "NoJudgement",
            ]),
        ),
        (
            "Draw Rule",
            Combo(&[
                "None",
                "DrawAsBlackWin",
                "DrawAsRedWin",
                "DrawRepAsBlackWin",
                "DrawRepAsRedWin",
            ]),
        ),
        ("Sixty Move Rule", Check(true)),
        ("Rule60MaxPly", Spin(120, 1, 150)),
        ("UCI_LimitStrength", Check(false)),
        ("UCI_Elo", Spin(1280, 1280, 3133)),
        ("ScoreType", Combo(&["Elo", "PawnValueNormalized", "Raw"])),
        ("LU_Output", Check(true)),
        ("EvalFile", String("pikafish.nnue")),
    ]
});
impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::String(v) => write!(f, "string default {v}"),
            Self::Check(v) => write!(f, "check default {v}"),
            Self::Combo(values) => {
                write!(f, "combo default {}", values[0])?;
                for value in *values {
                    write!(f, " var {value}")?;
                }
                Ok(())
            }
            Self::Spin(d, lo, hi) => write!(f, "spin default {d} min {lo} max {hi}"),
            Self::Button => write!(f, "button"),
        }
    }
}
pub struct Setting<'a> {
    pub name: &'static str,
    pub text: &'a str,
    pub number: usize,
}
pub fn setting(line: &str) -> Result<Setting<'_>, std::string::String> {
    let mut rest = line.trim();
    let mut word = || {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let w = &rest[..end];
        rest = rest[end..].trim_start();
        w
    };
    if word() != "setoption" || word() != "name" {
        return Err("expected setoption name".into());
    }
    let mut words = Vec::new();
    loop {
        let token = word();
        if token == "value" || token.is_empty() {
            break;
        }
        words.push(token);
    }
    let given = words.join(" ");
    let &(name, kind) = OPTIONS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(&given))
        .ok_or_else(|| format!("No such option: {given}"))?;
    let number = match kind {
        Spin(_, lo, hi) => rest
            .parse::<usize>()
            .ok()
            .filter(|v| (lo..=hi).contains(v))
            .ok_or_else(|| format!("{name} requires {lo}..{hi}"))?,
        Combo(values) => {
            rest = values
                .iter()
                .copied()
                .find(|v| v.eq_ignore_ascii_case(rest))
                .ok_or_else(|| format!("{name} requires one of {}", values.join(", ")))?;
            0
        }
        Check(_) if !matches!(rest, "true" | "false") => {
            return Err(format!("{name} requires true or false"));
        }
        _ => 0,
    };
    Ok(Setting {
        name,
        text: if rest == "<empty>" { "" } else { rest },
        number,
    })
}

static LOG: Mutex<Option<File>> = Mutex::new(None);
pub fn log_file(path: &str) -> io::Result<()> {
    let file = if path.is_empty() {
        None
    } else {
        Some(File::create(path)?)
    };
    *LOG.lock().unwrap() = file;
    Ok(())
}
fn record(file: &mut Option<File>, prefix: &str, text: &str) {
    if let Some(f) = file {
        for line in text.split('\n') {
            if let Err(err) = writeln!(f, "{prefix} {line}") {
                *file = None;
                eprintln!("Debug Log File: {err}");
                return;
            }
        }
    }
}
pub fn input(line: &str) {
    record(&mut LOG.lock().unwrap(), ">>", line);
}
pub fn output(args: fmt::Arguments<'_>) {
    let mut log = LOG.lock().unwrap();
    if log.is_some() {
        record(&mut log, "<<", &args.to_string());
    }
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{args}");
    let _ = out.flush();
}
#[macro_export]
macro_rules! uci_out {($($arg:tt)*)=>{$crate::protocol::output(format_args!($($arg)*))}}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parser() {
        assert_eq!(
            setting("setoption name debug log file value a   b value x")
                .unwrap()
                .text,
            "a   b value x"
        );
        assert_eq!(
            setting("setoption name Debug Log File value <empty>")
                .unwrap()
                .text,
            ""
        );
        assert_eq!(thread_limit(16), 1024);
        assert_eq!(thread_limit(512), 2048);
        for &(name, kind) in OPTIONS.iter() {
            if let Spin(_, lo, hi) = kind {
                for n in [lo, hi] {
                    assert_eq!(
                        setting(&format!("setoption name {name} value {n}"))
                            .unwrap()
                            .number,
                        n
                    );
                }
                assert!(setting(&format!("setoption name {name} value {}", hi + 1)).is_err());
            }
        }
        assert!(setting("setoption name Ponder value FALSE").is_err());
        assert_eq!(
            setting("setoption name scoretype value raw").unwrap().text,
            "Raw"
        );
        assert!(setting("setoption name Draw Rule value AsianRule").is_err());
        assert!(setting("setoption name UCI_ShowWDL value true").is_err());
    }
}
