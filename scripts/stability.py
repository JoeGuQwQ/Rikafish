"""Cold, deterministic 1T search regressions, not a strength estimate."""
import argparse
import hashlib
import json
from pathlib import Path
import re
from compare import Engine
from speed import pin


def result(e, fen, nodes):
    e.run(f'ucinewgame\nposition fen {fen}\nisready', 'readyok')
    text = e.run(f'go nodes {nodes}', 'bestmove ')
    lines = [line for line in text.splitlines() if line.startswith('info depth ') and ' pv ' in line]
    if not lines:
        raise ValueError(text)
    line = lines[-1]
    best = text.splitlines()[-1].split()[1]
    if best == '0000':
        raise ValueError(text)
    return dict(move=best, depth=int(line.split()[2]), score=re.search(r'score (cp -?\d+|mate -?\d+)',line)[1],
                pv=line.split(' pv ')[1], nodes=int(re.findall(r' nodes (\d+)',text)[-1]))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('exe', type=Path)
    parser.add_argument('log', type=Path)
    parser.add_argument('--nodes', type=int, default=30000)
    args = parser.parse_args()
    pin([4])
    e = Engine(args.exe, Path('pikafish.nnue').resolve())
    try:
        with args.log.open('x') as out:
            print(json.dumps(dict(engine=str(args.exe),sha256=hashlib.sha256(args.exe.read_bytes()).hexdigest(), budget=args.nodes)),file=out)
            for i,fen in enumerate(Path('tests/positions.fen').read_text().splitlines(),1):
                a, b = [result(e,fen,args.nodes) for _ in range(2)]
                print(json.dumps(dict(index=i,fen=fen,first=a,second=b)),file=out,flush=True)
                if a!=b:
                    raise AssertionError((i,a,b))
                if a['score'].startswith('mate'):
                    print(i,a['score'],a['move'])
        print(f'{i} pairs of cold searches reproduced')
    finally:
        e.close()


if __name__=='__main__':
    main()
