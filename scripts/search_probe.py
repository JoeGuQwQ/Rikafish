"""Cold searches from development games. Diagnostics only, not adjudication."""
import argparse
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import re
from statistics import median

import arena
from compare import Engine
from speed import NET, digest, pin


def search(engine, moves, budget, only=None):
    engine.run('ucinewgame\nposition startpos moves ' + ' '.join(moves) + '\nisready', 'readyok')
    cmd = f'go nodes {budget}' + (f' searchmoves {only}' if only else '')
    text = engine.run(cmd, 'bestmove ')
    move = text.splitlines()[-1].split()[1]
    arena.require(only is None or move == only, (cmd, text))
    its = []
    for line in text.splitlines():
        if line.startswith('info depth ') and ' pv ' in line:
            kind, val = re.search(r' score (cp|mate) (-?\d+)', line).groups()
            its.append(dict(depth=int(line.split()[2]), kind=kind, score=int(val),
                            nodes=int(re.search(r' nodes (\d+)', line)[1]), pv=line.split(' pv ')[1]))
    arena.require(its and its[-1]['pv'].split()[0] == move, text)
    return dict(move=move, iterations=its)


def lane(job):
    cpu, cfg, out, files = job
    pin([cpu])
    e = Engine(cfg['exe'], NET.resolve())
    try:
        for path in files:
            game = arena.load(path)
            start = len(game['moves']) - len(game['time_ns'])
            records = []
            for turn in cfg['turns']:
                i = start + 2 * turn + game['rust_side']
                if i >= len(game['moves']):
                    continue
                moves = game['moves'][:i]
                played = game['moves'][i]
                short = search(e, moves, cfg['short'])
                deep = search(e, moves, cfg['deep'])
                checks = {}
                if short['move'] != deep['move']:
                    for m in [short['move'], deep['move']]:
                        checks[m] = search(e, moves, cfg['deep'], m)
                records.append(dict(turn=turn, side=game['rust_side'], moves=moves, played=played,
                                    short=short, deep=deep, checks=checks))
            arena.saved(out / path.name, dict(game=digest(path), records=records))
    finally:
        e.close()


def summarize(rows):
    gaps = []
    for r in rows:
        if not r['checks']:
            continue
        a, b = [r['checks'][r[k]['move']]['iterations'][-1] for k in ['short', 'deep']]
        if a['kind'] == b['kind'] == 'cp':
            gaps.append(b['score'] - a['score'])
    return dict(n=len(rows), changed=sum(bool(r['checks']) for r in rows),
                cp_pairs=len(gaps), deep_better_50=sum(g >= 50 for g in gaps),
                short_better_50=sum(g <= -50 for g in gaps),
                median_gap=median(gaps) if gaps else None,
                depths=[median(r[k]['iterations'][-1]['depth'] for r in rows) for k in ['short','deep']])


def main():
    p = argparse.ArgumentParser()
    p.add_argument('games', type=Path)
    p.add_argument('out', type=Path)
    p.add_argument('exe')
    args = p.parse_args()
    plan = arena.load(args.games / 'plan.json')
    files = sorted(args.games.glob('g*.json'))
    arena.require(plan['pilot'] and len(files) == 2 * plan['pairs'], 'need complete development games')
    cpus = plan['cpus']
    cfg = dict(exe=args.exe, sha256=digest(args.exe), source=digest(args.games / 'plan.json'),
               network=digest(NET), turns=[5, 20, 40], short=30000, deep=300000, script=digest(__file__))
    arena.require(cfg['network'] == plan['network'], 'wrong network')
    args.out.mkdir(parents=True, exist_ok=False)
    arena.saved(args.out / 'config.json', cfg)
    jobs = [(cpu, cfg, args.out, files[i::len(cpus)]) for i, cpu in enumerate(cpus)]
    with ProcessPoolExecutor(max_workers=len(cpus)) as pool:
        list(pool.map(lane, jobs))
    rows = [r for f in files for r in arena.load(args.out / f.name)['records']]
    result = {'all': summarize(rows)}
    for field in ['turn', 'side']:
        for v in sorted({r[field] for r in rows}):
            result[f'{field}-{v}'] = summarize([r for r in rows if r[field] == v])
    arena.saved(args.out / 'result.json', result)
    print(result)


if __name__ == '__main__':
    main()
