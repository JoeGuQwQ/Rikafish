//! Pikafish's 1024 × 32 × 32 network. Weights are shared, accumulators are worker-local.
mod dispatch;
mod features;
#[cfg(any(
    all(
        target_arch = "arm",
        target_endian = "little",
        any(target_os = "linux", target_os = "android")
    ),
    all(
        any(target_arch = "riscv64", target_arch = "powerpc64"),
        target_os = "linux"
    ),
    target_arch = "loongarch64",
    all(target_arch = "wasm32", target_feature = "simd128")
))]
mod other;
#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
mod x86;
use dispatch::Backend;
pub(crate) use features::MIRROR;
mod kernels;
use crate::board::Board;
use features::{Active, Delta, ROWS};
use std::{
    fs::File,
    io::{self, BufReader, Read},
    path::Path,
};

const WIDTH: usize = 1024;
const VERSION: u32 = 0x6a448afa;
const NETWORK: u32 = 0xcaca41c8;
const STACK_TABLE: u32 = 0x5a7ab1e5;
const TRANSFORMER: u32 = 0xf383813b;
const LAYERS: u32 = 0x63337116;
#[repr(align(64))]
#[derive(Clone)]
struct Acc([i16; WIDTH]);
#[repr(C, align(64))]
#[derive(Clone)]
struct Row([i8; WIDTH]);
const _: () = assert!(std::mem::size_of::<Row>() == WIDTH);
#[repr(align(64))]
#[derive(Clone)]
struct Column([i8; 128]);
struct Affine {
    bias: [i32; 32],
    weights: Vec<Column>,
}
struct Stack {
    first: Affine,
    second: Affine,
    bias: i32,
    output: [i8; 128],
}
pub struct Network {
    generation: u64,
    backend: Backend,
    simd_report: String,
    bias: Acc,
    rows: Vec<Row>,
    map: [usize; 32],
    stacks: Vec<Stack>,
}
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "incompatible Pikafish K6H4/FullThreats network",
    )
}
fn bytes<const N: usize>(r: &mut impl Read) -> io::Result<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b)?;
    Ok(b)
}
fn number(r: &mut impl Read) -> io::Result<u32> {
    Ok(u32::from_le_bytes(bytes(r)?))
}
fn expect(r: &mut impl Read, n: u32) -> io::Result<()> {
    if number(r)? != n {
        return Err(invalid());
    }
    Ok(())
}
impl Affine {
    fn read(r: &mut impl Read, width: usize) -> io::Result<Self> {
        let mut bias = [0; 32];
        for x in &mut bias {
            *x = number(r)? as i32;
        }
        // Store one group of four input weights for all outputs contiguously.
        let mut weights = vec![Column([0; 128]); width / 4];
        let mut row = vec![0; width];
        for i in 0..32 {
            r.read_exact(&mut row)?;
            for (j, &v) in row.iter().enumerate() {
                weights[j / 4].0[i * 4 + j % 4] = v as i8;
            }
        }
        Ok(Self { bias, weights })
    }
}
impl Network {
    pub fn load(path: impl AsRef<Path>) -> io::Result<Self> {
        let file = BufReader::new(File::open(path)?);
        let mut stream = ruzstd::decoding::StreamingDecoder::new(file).map_err(io::Error::other)?;
        Self::read(&mut stream)
    }
    fn read(r: &mut impl Read) -> io::Result<Self> {
        expect(r, VERSION)?;
        expect(r, NETWORK)?;
        let len = number(r)? as usize;
        if len > 1048576 {
            return Err(invalid());
        }
        r.read_exact(&mut vec![0; len])?;
        expect(r, STACK_TABLE)?;
        expect(r, 32)?;
        let n = number(r)? as usize;
        if !(1..=32).contains(&n) {
            return Err(invalid());
        }
        let mut fallback = [0usize; 32];
        let mut map = [0; 32];
        let mut count = 0;
        for (i, v) in fallback.iter_mut().enumerate() {
            *v = u16::from_le_bytes(bytes(r)?) as usize;
            if *v == i {
                map[i] = count;
                count += 1;
            }
        }
        if count != n {
            return Err(invalid());
        }
        for (i, &v) in fallback.iter().enumerate() {
            if v >= 32 || fallback[v] != v {
                return Err(invalid());
            }
            map[i] = map[v];
        }
        expect(r, TRANSFORMER)?;
        let mut bias = Acc([0; WIDTH]);
        for x in &mut bias.0 {
            *x = i16::from_le_bytes(bytes(r)?);
        }
        let mut rows = vec![Row([0i8; WIDTH]); ROWS];
        // SAFETY: size is asserted above, each C row is entirely signed bytes;
        // i8 and u8 have identical layout and all bit patterns are valid.
        let raw =
            unsafe { std::slice::from_raw_parts_mut(rows.as_mut_ptr().cast::<u8>(), ROWS * WIDTH) };
        r.read_exact(raw)?;
        kernels::prepare(&mut bias.0, raw);
        let mut stacks = Vec::with_capacity(n);
        for _ in 0..n {
            expect(r, LAYERS)?;
            stacks.push(Stack {
                first: Affine::read(r, WIDTH)?,
                second: Affine::read(r, 64)?,
                bias: number(r)? as i32,
                output: bytes::<128>(r)?.map(|x| x as i8),
            });
        }
        if r.read(&mut [0])? != 0 {
            return Err(invalid());
        }
        use crate::AtomicU64;
        use std::sync::atomic::Ordering;
        static GENERATION: AtomicU64 = AtomicU64::new(1);
        let mut net = Self {
            generation: GENERATION.fetch_add(1, Ordering::Relaxed),
            backend: Backend::SCALAR,
            simd_report: String::new(),
            bias,
            rows,
            map,
            stacks,
        };
        (net.backend, net.simd_report) = dispatch::select(&net);
        Ok(net)
    }
    pub fn simd_report(&self) -> &str {
        &self.simd_report
    }
}

#[derive(Clone, Default)]
struct Frame {
    active: Active,
    acc: [Acc; 2],
    slot: usize,
}
pub struct Evaluator {
    // Frame indices let the current ply borrow either the parent's sums or
    // the last compatible mirror/bucket, without copying a second snapshot.
    generation: u64,
    recent: [usize; 32],
    // These 32 indices are disjoint from live ply indices and the spare.
    // An overwritten frame can remain useful after king or mirror changes.
    evicted: [usize; 32],
    at_ply: Vec<usize>,
    path: Vec<Frame>,
    spare: usize,
    deltas: [Delta; 2],
    // Both halves are overwritten before use; no need to zero them at every node.
    input: [u8; WIDTH],
}
impl Default for Evaluator {
    fn default() -> Self {
        Self {
            generation: 0,
            recent: [0; 32],
            evicted: std::array::from_fn(|i| i + 1),
            path: vec![Frame::default(); 33],
            at_ply: Vec::new(),
            spare: 0,
            deltas: Default::default(),
            input: [0; WIDTH],
        }
    }
}
impl Default for Acc {
    fn default() -> Self {
        Self([0; WIDTH])
    }
}
impl Evaluator {
    pub fn raw(&mut self, b: &Board, net: &Network) -> i32 {
        self.raw_at(b, net, 0)
    }
    pub(crate) fn raw_at(&mut self, b: &Board, net: &Network, ply: usize) -> i32 {
        let selected = self.prepare_input(b, net, ply);
        Self::propagate(&net.stacks[selected], &self.input, net.backend)
    }
    fn prepare_input(&mut self, b: &Board, net: &Network, ply: usize) -> usize {
        let (slot, views) = features::views(b);
        if self.generation != net.generation {
            // A caller may change EvalFile while keeping its evaluator alive.
            if self.generation != 0 {
                *self = Self::default();
            }
            self.generation = net.generation;
        }
        if self.at_ply.len() <= ply {
            self.at_ply.extend(self.path.len()..ply + 34);
            self.path.resize_with(ply + 34, Frame::default);
        }
        let parent = self.at_ply[ply.saturating_sub(1)];
        // A depth index may still point at a distant sibling if its real
        // parent was skipped on a TT hit. Rank nearby frames by color masks,
        // with a large penalty for changing an orientation or a king bucket.
        // The exact piece diff is always calculated on the selected source.
        let mut prev = parent;
        let mut distance = self.path[prev].active.distance(b, views);
        if distance > 2 {
            for idx in [
                self.at_ply[ply],
                self.recent[slot],
                self.evicted[slot],
                self.at_ply[ply.saturating_sub(2)],
                self.at_ply[ply.saturating_sub(3)],
                self.spare,
            ] {
                let d = self.path[idx].active.distance(b, views);
                if d < distance {
                    prev = idx;
                    distance = d;
                    if d <= 2 {
                        break;
                    }
                }
            }
        }
        // Rotate indices rather than swapping two 4.5 KiB frames on sibling updates.
        let old_slot = self.path[self.at_ply[ply]].slot;
        if old_slot != slot && prev != self.evicted[old_slot] {
            std::mem::swap(&mut self.evicted[old_slot], &mut self.at_ply[ply]);
        } else if prev == self.at_ply[ply] {
            std::mem::swap(&mut self.spare, &mut self.at_ply[ply]);
        }
        let current = self.at_ply[ply];
        self.recent[slot] = current;
        let (source, dest) = if prev < current {
            let (l, r) = self.path.split_at_mut(current);
            (&l[prev], &mut r[0])
        } else {
            let (l, r) = self.path.split_at_mut(prev);
            (&r[0], &mut l[current])
        };
        source.active.changes(b, views, &mut self.deltas);
        dest.active = Active::new(b, views);
        dest.slot = slot;
        let acc = &mut dest.acc;
        let halves = self.input.as_chunks_mut::<512>().0;
        for (c, a) in acc.iter_mut().enumerate() {
            let d = &self.deltas[c];
            let seed = if d.reset {
                &net.bias.0
            } else {
                &source.acc[c].0
            };
            kernels::update(seed, &mut a.0, &net.rows, d);
            kernels::transform(&a.0, &mut halves[c ^ b.side]);
        }
        net.map[features::stack(b)]
    }
    pub fn trace(&mut self, b: &Board, net: &Network) -> (usize, Vec<i32>) {
        let selected = self.prepare_input(b, net, 0);
        let buckets = net
            .stacks
            .iter()
            .map(|stack| Self::propagate(stack, &self.input, net.backend))
            .collect();
        (selected, buckets)
    }
    #[inline]
    fn propagate(stack: &Stack, input: &[u8; WIDTH], backend: Backend) -> i32 {
        let l1 = backend.apply(&stack.first, input);
        let mut output = [0u8; 128];
        let pair = output.as_chunks_mut::<64>().0;
        kernels::activate::<7, 5>(&l1, &mut pair[0]);
        let l2 = backend.apply(&stack.second, &pair[0]);
        kernels::activate::<6, 3>(&l2, &mut pair[1]);
        let sum = kernels::output(&output, &stack.output);
        let v = stack
            .bias
            .wrapping_add(sum)
            .wrapping_add(l1[30])
            .wrapping_sub(l1[31]);
        (v as i64 * 600 / 16384) as i32
    }
    pub fn score(&mut self, b: &Board, net: &Network, ply: usize) -> i32 {
        scale(self.raw_at(b, net, ply), b)
    }
}
pub fn scale(raw: i32, b: &Board) -> i32 {
    scale_with_rules(raw, b, crate::rules::Rules::default())
}
#[inline]
pub fn scale_with_rules(raw: i32, b: &Board, rules: crate::rules::Rules) -> i32 {
    let v = raw as i64;
    let v = v + v * b.material as i64 / 80030;
    let decay = match rules.clock_limit() {
        u16::MAX => 0,
        120 => v * b.clock as i64 / 244,
        limit => v * i64::from(b.clock.min(limit)) / (2 * i64::from(limit) + 4),
    };
    (v - decay).clamp(-31000, 31000) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Move;
    #[test]
    fn integer_kernels_match_scalar_boundaries() {
        let x: [i16; WIDTH] = std::array::from_fn(|i| ((i * 8191) as i16).wrapping_sub(100));
        let mut out = [0; 512];
        let mut permuted = x;
        kernels::prepare(&mut permuted, &mut []);
        kernels::transform(&permuted, &mut out);
        for i in 0..512 {
            assert_eq!(
                out[i],
                ((x[i].clamp(0, 255) as i32 * x[i + 512].clamp(0, 255) as i32) / 512) as u8
            );
        }
        let d: [i32; 32] = std::array::from_fn(|i| {
            [
                i32::MIN,
                -32769,
                -32768,
                -12345,
                -1,
                0,
                1,
                63,
                64,
                127,
                128,
                129,
                255,
                256,
                32767,
                i32::MAX,
            ][i % 16]
                + if i >= 16 && i % 16 != 15 { 1 } else { 0 }
        });
        for shift in [6, 7] {
            let mut out = [0; 64];
            if shift == 7 {
                kernels::activate::<7, 5>(&d, &mut out);
            } else {
                kernels::activate::<6, 3>(&d, &mut out);
            }
            for (i, &v) in d.iter().enumerate() {
                let v = v.clamp(-32768, 32767);
                assert_eq!(out[i], ((v.pow(2) >> (shift * 2 + 7)).min(127)) as u8);
                assert_eq!(out[i + 32], (v >> shift).clamp(0, 127) as u8);
            }
        }
        let input = std::array::from_fn(|i| ((i * 71) % 128) as u8);
        let weights = std::array::from_fn(|i| (i * 45) as i8);
        assert_eq!(
            kernels::output(&input, &weights),
            input
                .iter()
                .zip(weights)
                .map(|(&x, w)| i32::from(x) * i32::from(w))
                .sum::<i32>()
        );
    }
    #[test]
    fn bad_header() {
        assert!(Network::read(&mut [0; 16].as_slice()).is_err());
    }
    #[test]
    #[ignore = "requires pinned pikafish.nnue"]
    fn reference() {
        let n = Network::load("pikafish.nnue").unwrap();
        let mut e = Evaluator::default();
        let mut b = Board::start();
        for (mv, v) in [("", 79), ("h2e2", -91), ("h9g7", 93)] {
            if !mv.is_empty() {
                b.play(Move::parse(mv).unwrap());
            }
            assert_eq!(e.raw(&b, &n), v);
        }
        // Mix non-adjacent plies, returning to old positions after arbitrary
        // captures. Compare *all* accumulator lanes, not just the integer output.
        for (index, fen) in include_str!("../../tests/positions.fen")
            .lines()
            .enumerate()
        {
            let parent = Board::parse(fen).unwrap();
            parent.generate(false, |m| {
                let child = parent.child(m);
                let ply = (index + usize::from(m.0)) % 15;
                let mut fresh = Evaluator::default();
                assert_eq!(e.raw_at(&child, &n, ply), fresh.raw(&child, &n));
                for c in 0..2 {
                    assert_eq!(
                        e.path[e.at_ply[ply]].acc[c].0, fresh.path[fresh.at_ply[0]].acc[c].0,
                        "{fen} {m}"
                    );
                }
            });
        }
        let mut seed = 77u64;
        for _ in 0..300 {
            let mut moves = Vec::new();
            b.generate(false, |m| moves.push(m));
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            if moves.is_empty() {
                b = Board::start();
            } else {
                b.play(moves[seed as usize % moves.len()]);
            }
            assert_eq!(
                e.raw(&b, &n),
                Evaluator::default().raw(&b, &n),
                "{}",
                b.fen()
            );
        }
    }
}
