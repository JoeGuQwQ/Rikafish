"""UCI differential tests and warm, alternating, fixed-budget timings. Python 3.10+."""
import argparse
import os
from pathlib import Path
import queue
import re
import statistics
import subprocess
import threading
import time


class Engine:
    def __init__(self, path, net):
        self.name = Path(path).stem
        self.p = subprocess.Popen([str(Path(path).resolve())], stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, text=True, encoding='utf8', errors='replace')
        self.lines = queue.Queue()
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()
        self.run('uci', 'uciok')
        self.run(f'setoption name EvalFile value {net}\nsetoption name Threads value 1\n'
                 'setoption name Hash value 16\nisready', 'readyok')
        self.run('position startpos\ngo nodes 10000', 'bestmove ')

    def read(self):
        for line in self.p.stdout:
            self.lines.put(line.strip())
        self.lines.put(None)

    def run(self, command, end):
        print(command, file=self.p.stdin, flush=True)
        out = []
        while True:
            line = self.lines.get(timeout=60)
            if line is None or 'ERROR:' in line:
                raise RuntimeError((self.name, command, line))
            out.append(line)
            if line.startswith(end):
                return '\n'.join(out)

    def close(self):
        if self.p.poll() is None:
            print('quit', file=self.p.stdin, flush=True)
            self.p.wait(timeout=10)

    def verify(self, fen):
        text = self.run(f'position fen {fen}\neval\ngo perft 3', 'Nodes searched:')
        raw = re.search(r'NNUE evaluation\s+([+-]?\d+) \(side to move', text)
        if raw is None and 'none (in check)' not in text:
            raise RuntimeError(text)
        moves = dict(re.findall(r'^([a-i]\d[a-i]\d): (\d+)$', text, flags=re.M))
        return raw and int(raw[1]), moves, int(text.split('Nodes searched:')[-1])

    def measure(self, fen, nodes):
        self.run(f'ucinewgame\nposition fen {fen}\nisready', 'readyok')
        start = time.perf_counter()
        if nodes:
            text = self.run(f'go nodes {nodes}', 'bestmove ')
        else:
            text = self.run('go perft 5', 'Nodes searched:')
        seconds = time.perf_counter() - start
        if not nodes and not text.endswith('133312995'):
            raise RuntimeError(text)
        if nodes and ('bestmove 0000' in text or 'score mate' in text):
            raise RuntimeError('Search ended before budget: ' + text[-256:])
        return seconds


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('reference')
    parser.add_argument('--rust', default='target/release/rikafish' + ('.exe' if os.name == 'nt' else ''))
    parser.add_argument('--net', type=Path, default=Path('pikafish.nnue'))
    parser.add_argument('--rounds', type=int, default=3, help='0 to skip timing')
    parser.add_argument('--nodes', type=int, default=300000)
    parser.add_argument('--cpu', type=int, help='Pin this script and both children to one logical CPU (Windows/Linux)')
    args = parser.parse_args()
    if args.cpu is not None:
        if os.name == 'nt':
            import ctypes as ct
            api = ct.windll.kernel32
            api.GetCurrentProcess.restype = ct.c_void_p
            api.SetProcessAffinityMask.argtypes = [ct.c_void_p, ct.c_size_t]
            if not api.SetProcessAffinityMask(api.GetCurrentProcess(), 1 << args.cpu):
                raise ct.WinError()
        else:
            os.sched_setaffinity(0, {args.cpu})
    fens = Path('tests/positions.fen').read_text().splitlines()
    engines = []
    try:
        for path in (args.reference, args.rust):
            engines.append(Engine(path, args.net.resolve(strict=True)))
        checked = 0
        for fen in fens:
            a, b = [e.verify(fen) for e in engines]
            if a != b:
                raise AssertionError((fen, a, b))
            checked += int(a[0] is None)
        print(f'{len(fens)} perft(3) divides, {len(fens)-checked} raw NNUE scores, {checked} in check: OK', flush=True)
        if args.rounds <= 0:
            return
        for index, nodes in [(0, 0), (0, args.nodes), (1, args.nodes), (3, args.nodes)]:
            times = {e: [] for e in engines}
            for i in range(args.rounds):
                for e in engines[::1 if i % 2 == 0 else -1]:
                    times[e].append(e.measure(fens[index], nodes))
            a, b = (statistics.median(times[e]) for e in engines)
            print(f'FEN #{index+1} {"nodes " + str(nodes) if nodes else "perft 5"}: '
                  f'reference {a:.4f}s, Rust {b:.4f}s, relative speed {a/b:.3f}x', flush=True)
    finally:
        for e in engines:
            e.close()


if __name__ == '__main__':
    main()
