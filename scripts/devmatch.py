"""Small independent development matches. Never pooled with a formal trial."""
import argparse
from collections import Counter
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
import arena
from speed import digest, pin


def worker(job):
    folder, cfg, number, games = job
    cpu = cfg['cpus'][number]
    pin([cpu])
    players = []
    try:
        for i, opening in games:
            for leg in (0, 1):
                if not players:
                    for path in cfg['engines']:
                        arena.require(digest(path) == cfg['engines'][path], 'binary drift')
                        players.append(arena.Player(path, cfg, cpu))
                g = arena.play(cfg, opening, i, leg, players, cpu)
                arena.saved(folder / f'g{i:04d}-{leg}.json', g)
                if g['fault']:
                    for player in players:
                        player.close()
                    players.clear()
    finally:
        for player in players:
            player.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('folder', type=Path)
    parser.add_argument('candidate')
    parser.add_argument('opponent')
    parser.add_argument('--pairs', type=int, default=32)
    parser.add_argument('--seed', type=int, default=821507)
    parser.add_argument('--base', type=int, default=1000)
    parser.add_argument('--inc', type=int, default=15)
    parser.add_argument('--cpus', default='2,4,6,8,10,12,14,16,17,18,19,20,21,22,23,24')
    args = parser.parse_args()
    cpus = list(map(int, args.cpus.split(',')))[:args.pairs]
    arena.require(len(cpus) == len(set(cpus)) and len(cpus)>0, 'invalid CPU assignment')
    folder = args.folder
    folder.mkdir(parents=True, exist_ok=False)
    cfg = dict(pilot=True, threads=1, hash_mb=16, overhead_ms=10, cap=400,
               pairs=args.pairs, seed=args.seed, base_ms=args.base, inc_ms=args.inc,
               cpus=cpus, network=digest(arena.NET), referee=digest('scripts/arena.py'),
               engines={path:digest(path) for path in [args.candidate,args.opponent]})
    arena.require(len(cfg['engines'])==2, 'need two programs')
    arena.selftest()
    book = arena.openings(args.seed,args.pairs)
    arena.saved(folder/'openings.json',book)
    cfg['openings']=digest(folder/'openings.json')
    arena.saved(folder/'plan.json',cfg)
    print('development match',cfg,flush=True)
    jobs=[(folder,cfg,i,list(enumerate(book))[i::len(cpus)]) for i in range(len(cpus))]
    with ProcessPoolExecutor(max_workers=len(cpus)) as pool:
        list(pool.map(worker,jobs))
    pairs=[]
    counts=Counter()
    faults=Counter()
    for i in range(args.pairs):
        legs=[arena.load(folder/f'g{i:04d}-{j}.json') for j in (0,1)]
        for g in legs:
            counts[{0:'loss',.5:'draw',1:'win'}[g['score']]]+=1
            if g['fault']:
                faults[g['reason']]+=1
        pairs.append(sum(g['score'] for g in legs)/2)
    result=dict(pairs=len(pairs),wdl=dict(counts),faults=dict(faults),
                pentanomial=[pairs.count(i/4) for i in range(5)],score=sum(pairs)/len(pairs))
    arena.saved(folder/'summary.json',result)
    print(result,flush=True)


if __name__=='__main__':
    main()
