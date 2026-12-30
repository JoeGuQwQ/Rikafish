"""Compare UCI option registration, then exercise a live Rust session. Run at repo root."""
import argparse
import json
from pathlib import Path
import queue
import re
import subprocess
import tempfile
import time
from compare import Engine
from speed import digest, pin


def check(ok, msg):
    if not ok:
        raise AssertionError(msg)


def options(exe):
    data = subprocess.check_output([str(Path(exe).resolve()), 'uci'], text=True, timeout=15)
    check(data.rstrip().endswith('uciok'), data)
    return [s for s in data.splitlines() if s.startswith('option ')]


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--reference', default='.local/pikafish.exe')
    p.add_argument('--rust', default='target/release/rikafish.exe')
    p.add_argument('--cpus', default='4,6,8,10')
    args = p.parse_args()
    cpus = list(map(int, args.cpus.split(',')))
    pin(cpus)
    expected = options(args.reference)
    actual = options(args.rust)
    check(actual == expected and len(expected) == 20, (expected, actual))
    print(json.dumps(dict(reference=digest(args.reference),candidate=digest(args.rust),cpus=cpus)))
    print('UCI option lines match in order:')
    print('\n'.join(actual))
    e = Engine(args.rust, Path('pikafish.nnue').resolve())

    def send(cmd):
        print(cmd, file=e.p.stdin, flush=True)

    def ready(cmd):
        return e.run(cmd+'\nisready','readyok')

    def search(cmd, expected_nodes=0, allowed=0):
        start = time.perf_counter()
        text = e.run(cmd,'bestmove ')
        seconds = time.perf_counter()-start
        count = int(re.findall(r'^info nodes (\d+)', text, flags=re.M)[-1])
        check(re.match('bestmove [a-i][0-9][a-i][0-9]',text.splitlines()[-1]), text)
        if expected_nodes:
            check(expected_nodes <= count <= expected_nodes+allowed, (cmd, count))
        print(json.dumps(dict(cmd=cmd, nodes=count, seconds=round(seconds,5), end=text.splitlines()[-1])))
        return text, seconds

    def no_result(seconds):
        end = time.monotonic()+seconds
        while time.monotonic()<end:
            try:
                line=e.lines.get(timeout=max(0,end-time.monotonic()))
            except queue.Empty:
                return
            check(line is not None and not line.startswith('bestmove') and 'ERROR:' not in line, line)

    try:
        with tempfile.TemporaryDirectory() as td:
            log=Path(td)/'测试  UCI log.txt'
            ready(f'setoption name Debug Log File value {log}')
            e.run('position startpos moves h2e2\nd','Key:')
            ready('setoption name Debug Log File value <empty>')
            saved=log.read_text(encoding='utf8')
            check('>> position startpos moves h2e2' in saved and '<< Fen: ' in saved,saved)
            check(saved.count('<< readyok')==1,saved)
            check('1C2C4' in e.run('ucinewgame\nd','Key:'),'ucinewgame lost position')
            print('log on/off, consecutive spaces, Unicode, new game position preservation: OK')
        for mode in ('auto','system','hardware','none',':'.join(map(str,cpus))):
            text=ready('setoption name NumaPolicy value '+mode)
            check('Available processors:' in text,text)
            print(mode,text.splitlines()[0])
        ready('setoption name Threads value 4\nsetoption name Hash value 32\nsetoption name ScoreType value Elo\nsetoption name MultiPV value 3\nposition startpos')
        text,_=search('go depth 5 searchmoves h2e2 b2e2 h0g2')
        lines = [l for l in text.splitlines() if l.startswith('info depth 5 ')]
        check(len(lines)==3 and {l.split(' pv ')[1].split()[0] for l in lines}=={'h2e2','b2e2','h0g2'},lines)
        for line in lines:
            check(sum(map(int,re.search(r'wdl (\d+) (\d+) (\d+)',line).groups()))==1000,line)
        ready('setoption name MultiPV value 1\nsetoption name LU_Output value false')
        for n in [1,4,1,4]:
            ready(f'setoption name Threads value {n}\nsetoption name Clear Hash\nposition startpos')
            text,_=search('go nodes 60000',60000,64*(n-1))
            check(' wdl ' in text and 'lowerbound' not in text and 'upperbound' not in text,text)
            for i in range(4):
                send('go infinite')
                no_result(0.02)
                check('bestmove ' not in ready(''),'premature bestmove while infinite')
                _,dt=search('stop')
                check(dt<0.5,dt)
        ready('setoption name Ponder value true')
        send('go ponder depth 3')
        no_result(0.06)
        search('ponderhit')
        send('go ponder movetime 100')
        no_result(0.15)
        _,dt=search('ponderhit')
        check(.075<dt<.5,dt)
        ready('setoption name Ponder value false\nsetoption name Move Overhead value 20')
        _,dt=search('go movetime 180')
        check(.155<dt<.55,dt)
        for pos,cmd in [('startpos','go wtime 900 btime 10000 winc 50 movestogo 12'),('startpos moves h2e2','go wtime 10000 btime 900 binc 50 movestogo 12')]:
            ready('position '+pos)
            _,dt=search(cmd)
            check(0<dt<.9,dt)
        ready('setoption name Threads value 1\nsetoption name nodestime value 80\nposition startpos')
        search('go movetime 100',8000)
        ready('setoption name nodestime value 0\nsetoption name Hash value 16\nsetoption name NumaPolicy value auto')
        e.run(f'setoption name EvalFile value {Path("pikafish.nnue").resolve()}\neval','Final evaluation')
        check('+79 (side to move' in e.run('eval','Final evaluation'),'wrong evaluation')
        no_result(.02)
        print('Option list, clocks, 1/4T stress, ponder and stop: OK')
    finally:
        e.close()


if __name__=='__main__':
    main()
