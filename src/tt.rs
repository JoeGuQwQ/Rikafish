//! Four entries per cache line. A torn concurrent read fails the key check.
use crate::board::Move;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering::Relaxed};
pub const LOWER: u8 = 1;
pub const UPPER: u8 = 2;
pub const EXACT: u8 = 3;
#[derive(Clone, Copy)]
pub struct Entry {
    pub mv: Move,
    pub value: i32,
    pub eval: i32,
    pub depth: u8,
    pub bound: u8,
}
#[derive(Default)]
struct Slot {
    lock: AtomicU64,
    data: AtomicU64,
}
#[repr(align(64))]
#[derive(Default)]
struct Cluster([Slot; 4]);
pub struct Table {
    clusters: Vec<Cluster>,
    generation: AtomicU8,
}
fn adjust(v: i32, p: i32) -> i32 {
    if v.abs() > 31000 {
        v + v.signum() * p
    } else {
        v
    }
}
fn free_memory_mb() -> Option<u64> {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct Status {
            length: u32,
            load: u32,
            total: u64,
            available: u64,
            remaining: [u64; 5],
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GlobalMemoryStatusEx(status: *mut Status) -> i32;
        }
        let mut s = Status {
            length: std::mem::size_of::<Status>() as u32,
            load: 0,
            total: 0,
            available: 0,
            remaining: [0; 5],
        };
        // SAFETY: Status matches MEMORYSTATUSEX, including its length field.
        if unsafe { GlobalMemoryStatusEx(&mut s) } != 0 {
            return Some(s.available >> 20);
        }
    }
    #[cfg(target_os = "linux")]
    {
        let contents = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = contents
            .lines()
            .find_map(|v| v.strip_prefix("MemAvailable:"))?;
        let available = line.split_whitespace().next()?.parse::<u64>().ok()?;
        return Some(available >> 10);
    }
    #[cfg(not(target_os = "linux"))]
    None
}
impl Table {
    pub fn new(mb: usize) -> Self {
        Self::try_new(mb).expect("initial hash allocation failed")
    }
    pub fn try_new(mb: usize) -> Result<Self, String> {
        // Reject impossible commitments without destroying the current table.
        if mb > 64 && mb as u64 > free_memory_mb().unwrap_or(4096).saturating_sub(256) {
            return Err(format!("insufficient available memory for Hash={mb} MiB"));
        }
        let count = mb.max(1).checked_mul(16384).ok_or("Hash size overflow")?;
        let mut clusters = Vec::new();
        clusters
            .try_reserve_exact(count)
            .map_err(|e| e.to_string())?;
        clusters.resize_with(count, Cluster::default);
        Ok(Self {
            clusters,
            generation: AtomicU8::new(0),
        })
    }
    pub fn megabytes(&self) -> usize {
        self.clusters.len() / 16384
    }
    pub fn new_search(&self) {
        self.generation.fetch_add(1, Relaxed);
    }
    #[inline]
    fn epoch(&self) -> u8 {
        self.generation.load(Relaxed) & 63
    }
    #[inline]
    pub(crate) fn prefetch(&self, key: u64) {
        #[cfg(target_arch = "x86_64")]
        // SAFETY: x86-64 guarantees SSE. The hinted cluster belongs to the
        // immutable allocation shared by the search workers.
        unsafe {
            use std::arch::x86_64::*;
            _mm_prefetch::<_MM_HINT_T0>(self.cluster(key).as_ptr().cast());
        }
        #[cfg(not(target_arch = "x86_64"))]
        let _ = key;
    }
    fn cluster(&self, key: u64) -> &[Slot; 4] {
        &self.clusters[((key as u128 * self.clusters.len() as u128) >> 64) as usize].0
    }
    pub fn clear(&self) {
        for c in &self.clusters {
            for s in &c.0 {
                s.data.store(0, Relaxed);
                s.lock.store(0, Relaxed);
            }
        }
    }
    pub fn touched(&self) -> usize {
        self.clusters[..250]
            .iter()
            .flat_map(|c| &c.0)
            .filter(|s| s.data.load(Relaxed) != 0)
            .count()
    }
    pub fn hashfull(&self) -> usize {
        let generation = self.epoch();
        self.clusters[..250]
            .iter()
            .flat_map(|c| &c.0)
            .filter(|s| {
                let d = s.data.load(Relaxed);
                d != 0 && (d >> 58) as u8 == generation
            })
            .count()
    }
    pub fn get(&self, key: u64, ply: usize) -> Option<Entry> {
        for s in self.cluster(key) {
            let data = s.data.load(Relaxed);
            // Inserts fill slots in order, and clear() runs only between
            // jobs. An empty slot therefore terminates the entire probe.
            if data == 0 {
                return None;
            }
            if s.lock.load(Relaxed) ^ data == key {
                return Some(Entry {
                    mv: Move(data as u16),
                    value: adjust((data >> 16) as i16 as i32, -(ply as i32)),
                    eval: (data >> 32) as i16 as i32,
                    depth: (data >> 48) as u8,
                    bound: (data >> 56) as u8 & EXACT,
                });
            }
        }
        None
    }
    pub fn put(&self, key: u64, ply: usize, mut e: Entry) {
        let slots = self.cluster(key);
        let mut target = &slots[0];
        let mut shallow = i32::MAX;
        let generation = self.epoch();
        for s in slots {
            let d = s.data.load(Relaxed);
            let depth = (d >> 48) as u8 as i32;
            let age = generation.wrapping_sub((d >> 58) as u8) & 63;
            if d == 0 {
                target = s;
                break;
            }
            if s.lock.load(Relaxed) ^ d == key {
                if e.bound == 0 || (age == 0 && e.bound != EXACT && depth > i32::from(e.depth) + 3)
                {
                    return;
                }
                if e.mv.0 == 0 {
                    e.mv = Move(d as u16);
                }
                target = s;
                break;
            }
            let keep = depth + 2 * i32::from(d >> 56 & 3 == 3) - 4 * i32::from(age);
            if keep < shallow {
                shallow = keep;
                target = s;
            }
        }
        let data = e.mv.0 as u64
            | ((adjust(e.value, ply as i32) as u16 as u64) << 16)
            | ((e.eval as u16 as u64) << 32)
            | ((e.depth as u64) << 48)
            | ((e.bound as u64) << 56)
            | ((generation as u64) << 58);
        target.data.store(data, Relaxed);
        target.lock.store(key ^ data, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aging_depth_and_mate_distance() {
        let tt = Table::new(1);
        let e = Entry {
            mv: Move::new(19, 22),
            value: 31992,
            eval: -111,
            depth: 16,
            bound: EXACT,
        };
        tt.new_search();
        tt.put(1, 4, e);
        assert_eq!(tt.hashfull(), 1);
        assert_eq!(tt.get(1, 2).unwrap().value, 31994);
        tt.put(
            1,
            0,
            Entry {
                value: 20,
                depth: 0,
                bound: LOWER,
                ..e
            },
        );
        assert_eq!(tt.get(1, 4).unwrap().depth, 16);
        for _ in 0..8 {
            tt.new_search();
        }
        assert_eq!(tt.hashfull(), 0);
        for key in 2..=5 {
            tt.put(
                key,
                0,
                Entry {
                    depth: 1,
                    value: 123,
                    ..e
                },
            );
        }
        assert!(tt.get(1, 0).is_none());
        for key in 2..=5 {
            let hit = tt.get(key, 0).unwrap();
            assert_eq!((hit.bound, hit.value, hit.eval), (EXACT, 123, -111));
        }
        tt.clear();
        assert!(tt.get(2, 0).is_none());
    }
}
