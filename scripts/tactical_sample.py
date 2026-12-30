"""Small fixed-node comparison, not a playing-strength estimate. Run from repo root."""
import argparse
import json
from pathlib import Path
import re
import subprocess

import net

# The first two answers come from tests/regression.rs::tactical_pvs_end_in_mate.
# In the third, a4a9 checks along rank 9; the pawn on f8 covers e8.
# In the fourth the e-file check leaves only a3e3: d0 faces the opposing
# king, f0 is attacked by the other rook, and e1 remains in check.
positions = Path('tests/positions.fen').read_text().splitlines()
CASES = [
    ('mate4', positions[37], 'd8d9'),
    ('mate2', positions[43], 'c9d7'),
    ('escape-mate', '4k4/5P3/9/9/2n1P4/R8/9/9/9/4K4 w - - 0 1', 'a4a9'),
    ('block', '3krr3/9/9/9/9/9/R8/9/9/4K4 w - - 0 1', 'a3e3'),
]
NODES = 30000


def run(exe):
    assert net.digest(net.DEST) == net.SHA256
    commands = ['setoption name Threads value 1', 'setoption name Hash value 16',
                'setoption name LU_Output value false',
                f'setoption name EvalFile value {net.DEST}', 'isready']
    for _, fen, _ in CASES:
        commands.extend(['ucinewgame', f'position fen {fen}', f'go nodes {NODES}', 'wait'])
    commands.append('quit')
    text = subprocess.run([exe], input='\n'.join(commands) + '\n', text=True,
                          capture_output=True, check=True, timeout=30).stdout
    if 'ERROR' in text:
        raise RuntimeError(text)
    results = []
    history = []
    for line in text.splitlines():
        if line.startswith('info depth ') and ' pv ' in line:
            nodes = int(re.search(r' nodes (\d+)', line)[1])
            history.append((nodes, line.split(' pv ')[1].split()[0], line))
        if line.startswith('bestmove '):
            name, fen, answer = CASES[len(results)]
            best = line.split()[1]
            stable = None
            if best == answer:
                for nodes, move, _ in reversed(history):
                    if move != answer:
                        break
                    stable = nodes
            results.append(dict(name=name, fen=fen, answer=answer, best=best,
                                stable=stable, iterations=[item[2] for item in history]))
            print(name, 'expected', answer, 'best', best, 'stable from', stable, history[-1][2])
            history = []
    assert len(results) == len(CASES)
    return dict(binary=net.digest(Path(exe)), network=net.SHA256, nodes=NODES,
                threads=1, hash_mb=16, results=results)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('exe')
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    args.output.write_text(json.dumps(run(args.exe), indent=2), encoding='utf8')
