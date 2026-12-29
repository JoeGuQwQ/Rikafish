//! Logical CPU groups. Bind the worker before its private tables are first touched.
//! A policy never changes the caller's affinity or any machine-wide setting.
use std::fmt;

#[cfg(all(windows, target_pointer_width = "64"))]
mod os {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetCurrentThread() -> isize;
        fn GetProcessAffinityMask(handle: isize, process: *mut u64, system: *mut u64) -> i32;
        fn SetThreadAffinityMask(handle: isize, mask: u64) -> u64;
        fn GetNumaHighestNodeNumber(highest: *mut u32) -> i32;
        fn GetNumaNodeProcessorMask(node: u8, mask: *mut u64) -> i32;
    }
    pub fn masks() -> (u64, u64, Vec<u64>) {
        let (mut allowed, mut system, mut last) = (0, 0, 0);
        let mut nodes = Vec::new();
        // SAFETY: current-process pseudo-handle and writable output pointers.
        unsafe {
            if GetProcessAffinityMask(GetCurrentProcess(), &mut allowed, &mut system) == 0 {
                return (0, 0, nodes);
            }
            if GetNumaHighestNodeNumber(&mut last) != 0 {
                for i in 0..=last.min(255) {
                    let mut m = 0;
                    if GetNumaNodeProcessorMask(i as u8, &mut m) != 0 && m != 0 {
                        nodes.push(m);
                    }
                }
            }
        }
        (allowed, system, nodes)
    }
    pub fn bind(mask: u64) -> bool {
        // SAFETY: caller selected a nonempty allowed mask. The pseudo-handle
        // refers only to this persistent worker and is never closed.
        unsafe { SetThreadAffinityMask(GetCurrentThread(), mask) != 0 }
    }
}
#[cfg(target_os = "linux")]
mod os {
    unsafe extern "C" {
        fn sched_getaffinity(pid: i32, size: usize, set: *mut u64) -> i32;
        fn sched_setaffinity(pid: i32, size: usize, set: *const u64) -> i32;
    }
    pub fn masks() -> (u64, u64, Vec<u64>) {
        let mut set = [0u64; 16];
        // SAFETY: pid 0 is the current thread, buffer size matches the array.
        if unsafe { sched_getaffinity(0, std::mem::size_of_val(&set), set.as_mut_ptr()) } != 0 {
            return (0, 0, vec![]);
        }
        let mut groups = vec![];
        for i in 0..64 {
            if let Ok(s) =
                std::fs::read_to_string(format!("/sys/devices/system/node/node{i}/cpulist"))
                && let Ok(m) = super::parse_mask(s.trim())
            {
                groups.push(m);
            }
        }
        (set[0], set[0], groups)
    }
    pub fn bind(mask: u64) -> bool {
        // SAFETY: only this thread; one word for logical CPU IDs 0..63.
        unsafe { sched_setaffinity(0, 8, &mask) == 0 }
    }
}
#[cfg(not(any(all(windows, target_pointer_width = "64"), target_os = "linux")))]
mod os {
    pub fn masks() -> (u64, u64, Vec<u64>) {
        (0, 0, vec![])
    }
    pub fn bind(_: u64) -> bool {
        false
    }
}

fn parse_mask(s: &str) -> Result<u64, String> {
    let number = |v: &str| {
        v.parse::<u32>()
            .ok()
            .filter(|&n| n < 64)
            .ok_or_else(|| format!("invalid CPU {v}, expected 0..63"))
    };
    let mut mask = 0;
    for part in s.split(',') {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        let (a, b) = (number(a)?, number(b)?);
        if a > b {
            return Err("descending CPU range".into());
        }
        for cpu in a..=b {
            if mask >> cpu & 1 != 0 {
                return Err("duplicate CPU".into());
            }
            mask |= 1u64 << cpu;
        }
    }
    Ok(mask)
}
#[derive(Clone, Debug)]
pub struct Policy {
    groups: Vec<u64>,
    bind: bool,
}
impl Default for Policy {
    fn default() -> Self {
        Self::parse("auto").expect("auto permits OS scheduling")
    }
}
impl Policy {
    pub fn parse(text: &str) -> Result<Self, String> {
        let (allowed, system, groups) = os::masks();
        Self::from_masks(text, allowed, system, groups)
    }
    fn from_masks(text: &str, allowed: u64, system: u64, groups: Vec<u64>) -> Result<Self, String> {
        match text {
            "none" => Ok(Self {
                groups: vec![allowed],
                bind: false,
            }),
            "auto" | "system" | "hardware" => {
                // Respect the process cpuset even if the requested physical
                // topology is wider. Never escape a GUI/benchmark constraint.
                let usable = if text == "hardware" {
                    system & allowed
                } else {
                    allowed
                };
                let mut nodes: Vec<_> = groups
                    .into_iter()
                    .map(|m| m & usable)
                    .filter(|&m| m != 0)
                    .collect();
                if nodes.is_empty() {
                    nodes.push(usable);
                }
                Ok(Self {
                    bind: nodes.len() > 1,
                    groups: nodes,
                })
            }
            _ => {
                let mut used = 0;
                let mut nodes = vec![];
                for group in text.split(':') {
                    let m = parse_mask(group)?;
                    if m & !allowed != 0 || m & used != 0 {
                        return Err("NumaPolicy: unavailable or repeated CPU".into());
                    }
                    nodes.push(m);
                    used |= m;
                }
                Ok(Self {
                    groups: nodes,
                    bind: true,
                })
            }
        }
    }
    pub fn assignments(&self, n: usize) -> Vec<u64> {
        let mut assigned = vec![0u64; self.groups.len()];
        (0..n)
            .map(|_| {
                if !self.bind {
                    return 0;
                }
                let i = (0..self.groups.len())
                    .min_by_key(|&i| assigned[i] * 65536 / u64::from(self.groups[i].count_ones()))
                    .unwrap();
                assigned[i] += 1;
                self.groups[i]
            })
            .collect()
    }
    pub(crate) fn bind(mask: u64) -> Result<(), String> {
        if mask == 0 || os::bind(mask) {
            Ok(())
        } else {
            Err(format!(
                "could not bind worker to {mask:#x}: {}",
                std::io::Error::last_os_error()
            ))
        }
    }
}
impl fmt::Display for Policy {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let groups: Vec<_> = self
            .groups
            .iter()
            .map(|&m| {
                if m == 0 {
                    "OS".to_string()
                } else {
                    (0..64)
                        .filter(|&i| m & (1u64 << i) != 0)
                        .map(|i| i.to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                }
            })
            .collect();
        write!(
            f,
            "{} ({})",
            groups.join(":"),
            if self.bind { "bound" } else { "OS scheduling" }
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn group_assignment() {
        let policy = Policy::from_masks("auto", 0b111111, 0xff, vec![0b11, 0b11111100]).unwrap();
        let a = policy.assignments(6);
        assert_eq!(a.iter().filter(|&&x| x == 3).count(), 2);
        assert_eq!(a.iter().filter(|&&x| x == 60).count(), 4);
        let manual = Policy::from_masks("0,3:1-2", 15, 15, vec![15]).unwrap();
        assert_eq!(manual.assignments(4), [9, 6, 9, 6]);
        for bad in ["0,3:1-3", "1-0", "4", "0::1", "0,0", "64"] {
            assert!(Policy::from_masks(bad, 15, 15, vec![15]).is_err());
        }
    }
}
