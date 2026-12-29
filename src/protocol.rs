//! Single source for the UCI option schema. Keep registration order identical
//! to the pinned upstream, and use the same constraints when accepting changes.
use std::{
    fmt,
    fs::File,
    io::{self, Write},
    sync::Mutex,
};

#[derive(Clone, Copy)]
pub enum Kind {
    String(&'static str),
    Check,
    Spin(usize, usize, usize),
    Button,
}
use Kind::*;
pub const OPTIONS: [(&str, Kind); 11] = [
    ("Debug Log File", String("<empty>")),
    ("NumaPolicy", String("auto")),
    ("Threads", Spin(1, 1, 1024)),
    ("Hash", Spin(16, 1, 33554432)),
    ("Clear Hash", Button),
    ("Ponder", Check),
    ("MultiPV", Spin(1, 1, 128)),
    ("Move Overhead", Spin(10, 0, 5000)),
    ("nodestime", Spin(0, 0, 10000)),
    ("UCI_ShowWDL", Check),
    ("EvalFile", String("pikafish.nnue")),
];
impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::String(v) => write!(f, "string default {v}"),
            Self::Check => write!(f, "check default false"),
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
        Check if !matches!(rest, "true" | "false") => {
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
        for (name, kind) in OPTIONS {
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
    }
}
