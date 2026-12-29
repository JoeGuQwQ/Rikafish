"""Fixed-node head-to-head protocol. Run from the project root. Python 3.10+."""
import argparse
import ctypes as ct
import hashlib
import json
import os
from pathlib import Path
import platform
import statistics
import subprocess
import time

from compare import Engine

NET = Path('pikafish.nnue')
FENS = Path('tests/positions.fen')
NET_SHA = '071aefc0730e124876a97609a4a75624d62fa5d3155858c9646a1a8272e9e458'


def digest(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def pin(cpus):
    if os.name == 'nt':
        k = ct.windll.kernel32
        k.GetCurrentProcess.restype = ct.c_void_p
        k.SetProcessAffinityMask.argtypes = [ct.c_void_p, ct.c_size_t]
        if not k.SetProcessAffinityMask(k.GetCurrentProcess(), sum(1 << i for i in cpus)):
            raise ct.WinError()
    else:
        os.sched_setaffinity(0, cpus)


def affinity(process):
    if os.name != 'nt':
        return sorted(os.sched_getaffinity(process.pid))
    k = ct.windll.kernel32
    mask, system = ct.c_size_t(), ct.c_size_t()
    if not k.GetProcessAffinityMask(ct.c_void_p(int(process._handle)), ct.byref(mask), ct.byref(system)):
        raise ct.WinError()
    return [i for i in range(64) if (mask.value >> i) & 1]


def run(args, threads, out):
    cpus = [4, 6, 8, 10][:threads]
    pin(cpus)
    fens = FENS.read_text().splitlines()
    engines = {}
    samples = []
    try:
        for role, path in [('reference', args.reference), ('rust', args.rust)]:
            e = engines[role] = Engine(path, NET.resolve(strict=True))
            ready = e.run(f'setoption name Threads value {threads}\nsetoption name Hash value 16\nisready', 'readyok')
            if any(x in ready.lower() for x in ['error', 'unknown', 'invalid']):
                raise RuntimeError(ready)
            e.run('position startpos\ngo nodes 50000', 'bestmove ')
            if affinity(e.p) != cpus:
                raise RuntimeError(f'{role}: affinity {affinity(e.p)} != {cpus}')
        for index in [1, 2, 4]:
            times = {role: [] for role in engines}
            for i in range(args.rounds):
                for role in list(engines)[::1 if i % 2 == 0 else -1]:
                    e = engines[role]
                    e.run(f'ucinewgame\nposition fen {fens[index-1]}\nisready', 'readyok')
                    start = time.perf_counter_ns()
                    text = e.run(f'go nodes {args.nodes}', 'bestmove ')
                    ns = time.perf_counter_ns() - start
                    if any(bad in text for bad in ['bestmove 0000', 'score mate', 'ERROR:']) or ' nodes ' not in text:
                        raise RuntimeError(text)
                    if affinity(e.p) != cpus:
                        raise RuntimeError('Process affinity changed')
                    item = dict(threads=threads, cpus=cpus, fen=index, round=i+1, role=role,
                                ns=ns, result=text.splitlines()[-2:])
                    print(json.dumps(item), file=out, flush=True)
                    times[role].append(ns * 1e-9)
            r, s = [statistics.median(t) for t in times.values()]
            samples.append(dict(fen=index, reference=r, rust=s, ratio=r/s))
            print(f'{threads}T #{index}: {r:.4f}s / {s:.4f}s = {r/s:.4f}x', flush=True)
        ratio = statistics.geometric_mean(x['ratio'] for x in samples)
        print(f'{threads}T geometric mean: {ratio:.4f}x', flush=True)
        return dict(threads=threads, cpus=cpus, medians=samples, ratio=ratio)
    finally:
        for e in engines.values():
            e.close()


def main():
    p = argparse.ArgumentParser()
    p.add_argument('out', type=Path)
    p.add_argument('--rust', default='target/release/rikafish.exe')
    p.add_argument('--reference', default='.local/pikafish.exe')
    p.add_argument('--rounds', type=int, default=5)
    p.add_argument('--nodes', type=int, default=500000)
    p.add_argument('--threads', nargs='+', type=int, choices=[1, 4], default=[1, 4])
    args = p.parse_args()
    args.out.mkdir(exist_ok=True, parents=True)
    metadata = dict(sha256={str(f): digest(f) for f in [NET, FENS, args.rust, args.reference, __file__]},
                    host=platform.platform(), nodes=args.nodes, hash_mb=16, rounds=args.rounds,
                    upstream=subprocess.check_output(['git','-C','.local/upstream','rev-parse','HEAD'], text=True).strip(),
                    timestamp=time.strftime('%Y-%m-%dT%H:%M:%S%z'))
    if metadata['sha256'][str(NET)] != NET_SHA:
        raise ValueError('Unexpected network')
    with (args.out/'speed.jsonl').open('x') as out:
        print(json.dumps(metadata), file=out, flush=True)
        metadata['measurements'] = [run(args, t, out) for t in args.threads]
    (args.out/'speed.json').write_text(json.dumps(metadata, indent=2)+'\n')


if __name__ == '__main__':
    main()
