"""Frozen, paired Xiangqi match. No engine scores are used for adjudication."""
import argparse
import collections
import json
import math
import os
from pathlib import Path
import queue
import random
import re
import subprocess
import sys
import threading
import time

from speed import affinity, digest, pin

sys.path.insert(0, str(Path('.local/arena').resolve()))
import pyffish as ff

VARIANT = 'xiangqi'
START = ff.start_fen(VARIANT)
RUST = 'Rikafish.exe'
REF = '.local/pikafish.exe'
NET = 'pikafish.nnue'
BOOK = ('b2e2 h2e2 b0c2 h0g2 c3c4 g3g4 c0e2 g0e2 '
        'b2c2 h2g2 b2d2 h2f2 b2a2 h2i2').split()


def require(condition, detail):
    if not condition:
        raise RuntimeError(detail)


def convert(m):
    require(re.fullmatch('[a-i][0-9][a-i][0-9]', m), m)
    return m[0]+str(int(m[1])+1)+m[2]+str(int(m[3])+1)


def mirror(m):
    return m[0]+str(9-int(m[1]))+m[2]+str(9-int(m[3]))


def saved(path, data):
    # Publish only complete records. Refuse to overwrite results on resume.
    require(not path.exists(), f'already recorded: {path}')
    tmp = path.with_suffix('.tmp')
    with tmp.open('w', encoding='utf8') as out:
        json.dump(data, out, separators=(',', ':'))
        out.write('\n')
        out.flush()
        os.fsync(out.fileno())
    tmp.replace(path)


def load(path):
    return json.loads(path.read_text(encoding='utf8'))


def openings(seed, n):
    # Select quiet development moves using legal geometry only. Reject
    # captures, checks, repeated final positions and reflected duplicates.
    rng = random.Random(seed)
    lines, seen = [], set()
    for _ in range(100*n):
        moves, history = [], []
        for ply in range(rng.choice([6, 8, 10])):
            legal = set(ff.legal_moves(VARIANT, START, history))
            pool = list(BOOK)
            if ply >= 2:
                pool += 'a0b0 i0h0 a0a1 i0i1 b0a2 h0i2 d0e1 f0e1 a3a4 i3i4 b2b6 h2h6 b2b4 h2h4'.split()
            rng.shuffle(pool)
            for move in pool:
                m = mirror(move) if ply % 2 else move
                s = convert(m)
                if s not in legal or ff.is_capture(VARIANT, START, history, s):
                    continue
                if ff.gives_check(VARIANT, START, history+[s]):
                    continue
                moves.append(m)
                history.append(s)
                break
            else:
                break
        if len(moves) < 6 or len(moves) % 2:
            continue
        fen = ff.get_fen(VARIANT, START, history)
        board = fen.split()[0]
        key = min(board, '/'.join(rank[::-1] for rank in board.split('/')))
        if key not in seen:
            seen.add(key)
            lines.append({'moves': moves, 'fen': fen})
        if len(lines) == n:
            return lines
    raise RuntimeError('not enough distinct openings')


def judge(history, plies, cap):
    legal = ff.legal_moves(VARIANT, START, history)
    # Values are from the perspective of the side to move. Stalemate loses.
    if not legal:
        return -1, 'mate' if ff.gives_check(VARIANT, START, history) else 'stalemate', legal
    for method, reason in ((ff.is_immediate_game_end, 'terminal'),
                           (ff.is_optional_game_end, 'repetition-or-rule60')):
        done, value = method(VARIANT, START, history)
        if done:
            return (value > 0)-(value < 0), reason, legal
    if all(ff.has_insufficient_material(VARIANT, START, history)):
        return 0, 'insufficient', legal
    if plies >= cap:
        return 0, 'ply-limit', legal
    return None, None, legal


def selftest():
    for fen, line, score in [
        ('3k5/9/9/n8/9/9/9/9/1R7/4K4 w - - 0 1', 'b1a1 a6b4 a1b1 b4a6 '*2, -32000),
        ('4k4/3R5/9/9/4P4/9/9/9/9/4K4 w - - 0 1', 'd8e8 e9d9 e8d8 d9e9 '*2, -32000),
        (START, 'b0c2 b9c7 c2b0 c7b9 '*2, 0), (START.replace('0 1','119 1'), 'b0c2', 0)]:
        seq = [convert(m) for m in line.split()]
        require(ff.is_optional_game_end(VARIANT, fen, seq)==(True,score), (fen,line))
    require(not ff.legal_moves(VARIANT, '4k4/3R5/9/9/4P4/9/9/9/9/5K3 b - - 1 1', []), 'stalemate')
    require(len(ff.legal_moves(VARIANT, START, []))==44, 'startpos')


def files():
    module = next(Path(ff.__file__).parent.glob('_pyffish.*'))
    return {str(p):digest(p) for p in [RUST, REF, NET, module, 'scripts/arena.py','scripts/speed.py']}


def freeze(folder, pilot):
    selftest()
    require(not folder.exists(), 'use a fresh output directory')
    folder.mkdir(parents=True)
    seed = 732038 if pilot else 652611
    n = 4 if pilot else 1000
    book = openings(seed,n)
    saved(folder/'openings.json',book)
    hashes=files()
    speed=load(Path('reports/speed/signs-confirm/speed.json'))
    require(hashes[RUST]==speed['sha256']['.local/signs.exe'] and
            all(hashes[p]==speed['sha256'][p] for p in [REF, NET]), 'unexpected binary/network')
    plan=dict(pilot=pilot, created=time.strftime('%Y-%m-%dT%H:%M:%S%z'), files=hashes,
              upstream=speed['upstream'], variant=VARIANT, referee=list(ff.version()),
              seed=seed, openings=digest(folder/'openings.json'), pairs=n,
              cpus=[4,6] if pilot else [2,4,6,8,10,12,14,*range(16,26)],
              base_ms=300 if pilot else 5000, inc_ms=5 if pilot else 50,
              overhead_ms=10, threads=1, hash_mb=16, ponder=False, cap=400,
              ordering='even pair Rust red first; odd pair Rust black first',
              clock='wall ns from sending go to reception of bestmove; increment after legal move',
              adjudication='pyffish immediate and optional (including chase/check), both insufficient, no moves loses; cap drawn; timeout/illegal/crash loses',
              stats='paired percentile bootstrap, no early stopping', bootstrap_seed=953208,
              resamples=30000, threshold=-10)
    saved(folder/'plan.json',plan)
    saved(folder/'frozen.json',{'sha256':digest(folder/'plan.json')})
    print('plan',digest(folder/'plan.json'),plan,flush=True)


def verify(folder):
    require(load(folder/'frozen.json')['sha256']==digest(folder/'plan.json'), 'plan changed')
    plan=load(folder/'plan.json')
    require(plan['files']==files() and plan['referee']==list(ff.version()), 'manifest drift')
    require(plan['openings']==digest(folder/'openings.json'), 'opening file changed')
    book=load(folder/'openings.json')
    require(len(book)==plan['pairs'], 'opening count mismatch')
    return plan,book


class Player:
    def __init__(self, path, plan, cpu):
        self.p=subprocess.Popen([str(Path(path).resolve())], stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,encoding='utf8',errors='replace')
        self.q=queue.Queue()
        self.thread=threading.Thread(target=self.read,daemon=True)
        self.thread.start()
        try:
            require(affinity(self.p)==[cpu], 'engine affinity mismatch')
            self.exchange('uci','uciok')
            opts={'Threads':plan['threads'],'Hash':plan['hash_mb'],'Move Overhead':plan['overhead_ms'],
                  'Ponder':'false','MultiPV':1,'nodestime':0,'EvalFile':Path(NET).resolve()}
            self.exchange(''.join(f'setoption name {k} value {v}\n' for k,v in opts.items())+'isready','readyok')
            self.exchange('position startpos\ngo nodes 10000','bestmove ')
        except BaseException:
            self.close()
            raise

    def read(self):
        for line in self.p.stdout:
            self.q.put((time.perf_counter_ns(),line.strip()))
        self.q.put((time.perf_counter_ns(),None))

    def exchange(self,cmd,end,timeout=30):
        start=time.perf_counter_ns()
        print(cmd,file=self.p.stdin,flush=True)
        deadline=start+int(timeout*1e9)
        while True:
            instant,line=self.q.get(timeout=max(0,(deadline-time.perf_counter_ns())/1e9))
            if line is None:
                raise EOFError('engine exited')
            require('ERROR:' not in line and 'Unknown command' not in line, line)
            if line.startswith(end):
                return line,instant-start

    def close(self):
        if self.p.poll() is None:
            try:
                print('stop\nquit',file=self.p.stdin,flush=True)
            except OSError:
                pass
        self.p.wait(timeout=15)
        self.thread.join(timeout=5)


def go(clocks,inc):
    red,black=[max(1,t//1000000) for t in clocks]
    return f'go wtime {red} btime {black} winc {inc} binc {inc}'


def play(plan,opening,pair,leg,players,cpu):
    rust_side=(pair+leg)%2
    clocks=[plan['base_ms']*1000000]*2
    inc=plan['inc_ms']
    moves=list(opening['moves'])
    history=list(map(convert,moves))
    require(ff.get_fen(VARIANT,START,history)==opening['fen'], 'opening replay mismatch')
    for player in players:
        player.exchange('ucinewgame\nisready','readyok')
    times=[]
    fault=None
    while True:
        side=len(history)%2
        value,reason,legal=judge(history,len(times),plan['cap'])
        if value is not None:
            break
        player=players[side^rust_side]
        try:
            player.exchange('position startpos moves '+' '.join(moves)+'\nisready','readyok')
            reply,ns=player.exchange(go(clocks,inc),'bestmove ',clocks[side]/1e9+2)
        except (EOFError,OSError,queue.Empty) as err:
            reason='timeout' if isinstance(err,queue.Empty) else 'crash'
            value=-1
            fault={'error':repr(err)}
            break
        m=reply.split()[1]
        if ns>clocks[side] or not re.fullmatch('[a-i][0-9][a-i][0-9]',m) or convert(m) not in legal:
            value=-1
            reason='timeout' if ns>clocks[side] else 'illegal'
            fault={'reply':reply,'ns':ns,'remaining':clocks[side]}
            break
        clocks[side]+=inc*1000000-ns
        moves.append(m)
        history.append(convert(m))
        times.append(ns)
    return dict(pair=pair,leg=leg,cpu=cpu,rust_side=rust_side,moves=moves,time_ns=times,
                score=(1+(value if side==rust_side else -value))/2,reason=reason,fault=fault,
                final=ff.get_fen(VARIANT,START,history),clocks_ns=clocks)


def lane(folder,number):
    plan,book=verify(folder)
    cpu=plan['cpus'][number]
    pin([cpu])
    players=[]
    try:
        for pair in range(number,len(book),len(plan['cpus'])):
            for leg in (0,1):
                dest=folder/f'g{pair:04d}-{leg}.json'
                if dest.exists():
                    continue
                if not players:
                    for path in [RUST,REF]:
                        players.append(Player(path,plan,cpu))
                game=play(plan,book[pair],pair,leg,players,cpu)
                saved(dest,game)
                if game['fault']:
                    for player in players:
                        player.close()
                    players.clear()
    finally:
        for player in players:
            player.close()


def run(folder):
    plan,book=verify(folder)
    lock=folder/'running.pid'
    with lock.open('x') as out:
        print(os.getpid(),file=out)
    processes=[]
    try:
        for i in range(len(plan['cpus'])):
            processes.append(subprocess.Popen([sys.executable,__file__,'lane',str(folder),str(i)]))
        print('workers',[p.pid for p in processes],flush=True)
        status=[p.wait() for p in processes]
        require(not any(status),status)
    finally:
        for p in processes:
            p.wait()
        lock.unlink()


def replay(args):
    folder,plan,items=args
    scores=[]
    reasons=collections.Counter()
    faults=collections.Counter()
    wdl=collections.Counter()
    for i,opening in items:
        prefix=opening['moves']
        require(len(prefix)%2==0 and ff.get_fen(VARIANT,START,list(map(convert,prefix)))==opening['fen'],i)
        pair=0
        for leg in (0,1):
            g=load(folder/f'g{i:04d}-{leg}.json')
            require(g['cpu']==plan['cpus'][i%len(plan['cpus'])],i)
            require((g['pair'],g['leg'],g['rust_side'])==(i,leg,(i+leg)%2), (i,leg))
            moves=g['moves']
            prefix=opening['moves']
            require(moves[:len(prefix)]==prefix and len(moves)==len(prefix)+len(g['time_ns']),i)
            history=list(map(convert,prefix))
            clocks=[plan['base_ms']*1000000]*2
            for j,ns in enumerate(g['time_ns']):
                side=j%2
                move=convert(moves[len(prefix)+j])
                value,reason,legal=judge(history,j,plan['cap'])
                require(value is None and move in legal and 0<=ns<=clocks[side], (i,leg,j))
                clocks[side]+=plan['inc_ms']*1000000-ns
                history.append(move)
            require(g['final']==ff.get_fen(VARIANT,START,history) and clocks==g['clocks_ns'],i)
            value,reason,legal=judge(history,len(g['time_ns']),plan['cap'])
            side=len(history)%2
            if g['fault']:
                require(value is None and g['reason'] in ('timeout','crash','illegal'),i)
                reason=g['reason']
                if 'ns' in g['fault']:
                    if reason=='timeout':
                        require(g['fault']['ns']>clocks[side],i)
                    else:
                        m=g['fault']['reply'].split()[1]
                        require(not re.fullmatch('[a-i][0-9][a-i][0-9]',m) or convert(m) not in legal,i)
                faults[('rust' if side==g['rust_side'] else 'reference')+' '+reason]+=1
                value=-1
            require(reason==g['reason'] and value is not None,i)
            score=(1+(value if side==g['rust_side'] else -value))/2
            require(score==g['score'],i)
            reasons[reason]+=1
            wdl[{0:'loss',.5:'draw',1:'win'}[score]]+=1
            pair+=score
        scores.append(pair/2)
    return scores,reasons,faults,wdl


def audit(folder):
    from concurrent.futures import ProcessPoolExecutor
    import numpy as np
    plan,book=verify(folder)
    require(not (folder/'running.pid').exists(), 'match in progress')
    require(len(list(folder.glob('g*.json')))==2*plan['pairs'], 'incomplete match')
    scores=[]
    reasons=collections.Counter()
    faults=collections.Counter()
    wdl=collections.Counter()
    jobs=[(folder,plan,[(i,opening)]) for i,opening in enumerate(book)]
    with ProcessPoolExecutor(max_workers=len(plan['cpus'])) as pool:
        for values,endings,errors,results in pool.map(replay,jobs):
            scores.extend(values)
            reasons.update(endings)
            faults.update(errors)
            wdl.update(results)
            if len(scores)%100==0:
                print('replayed pairs',len(scores),flush=True)
    require(len(scores)==plan['pairs'], 'incomplete replay')
    counts=np.bincount((np.asarray(scores)*4).astype(int),minlength=5)
    rng=np.random.default_rng(plan['bootstrap_seed'])
    samples=rng.multinomial(len(scores),counts/len(scores),size=plan['resamples'])
    rates=samples@np.arange(5)/(4*len(scores))
    def elo(p):
        return 400*math.log10(p/(1-p)) if 0<p<1 else math.copysign(math.inf,p-.5)
    lo,hi=map(elo,np.quantile(rates,[.025,.975]))
    result=dict(plan=digest(folder/'plan.json'),pairs=len(scores),wdl=dict(wdl),reasons=dict(reasons),
                faults=dict(faults),pentanomial=counts.tolist(),elo=elo(sum(scores)/len(scores)),
                lower=lo,upper=hi,passed=not plan['pilot'] and len(scores)>=1000 and lo<hi and lo>=plan['threshold'])
    print(json.dumps(result,indent=2))
    if not (folder/'result.json').exists():
        saved(folder/'result.json',result)
    else:
        require(load(folder/'result.json')==result, 'result mismatch')


if __name__=='__main__':
    parser=argparse.ArgumentParser()
    parser.add_argument('action',choices=['pilot','freeze','run','lane','audit'])
    parser.add_argument('folder',type=Path)
    parser.add_argument('number',type=int,nargs='?')
    args=parser.parse_args()
    if args.action in ('freeze','pilot'):
        freeze(args.folder,args.action=='pilot')
    elif args.action=='run':
        run(args.folder)
    elif args.action=='lane':
        lane(args.folder,args.number)
    else:
        audit(args.folder)
