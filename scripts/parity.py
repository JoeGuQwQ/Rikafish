"""Compare board, flip, keys, evaluations, rules and Xiangqi diagnostics with upstream."""
import argparse
from pathlib import Path
import re
import subprocess
from compare import Engine
from protocol_test import check, options
from speed import digest


def command(path, *args):
    return subprocess.check_output([str(path.resolve()), *args], text=True, stderr=subprocess.STDOUT,timeout=35)


def display(e, position, flip=False):
    text=e.run(position+'\n'+('flip\n' if flip else '')+'d','Checkers:')
    return [l for l in text.splitlines() if l.startswith(('Fen:', 'Key:', 'Checkers:', '| ', '+---'))]


def evaluate(e):
    text=e.run('eval','Final evaluation')
    raw=re.search(r'NNUE evaluation\s+([-+]?\d+) \(side to move',text)
    buckets=re.findall(r'^\|\s*(\d+)\s*\|\s*([+-]?)\s*(\d+\.\d+)\s*\|\s*(<-- this bucket is used)?$',text,re.M)
    if 'none (in check)' in text:
        return None
    check(len(buckets)==32 and raw and sum(bool(x[-1]) for x in buckets)==1,text)
    return (int(raw[1]),buckets,re.search(r'Final evaluation\s+([-+]?\d+\.\d+)',text)[1])


def main():
    p=argparse.ArgumentParser()
    p.add_argument('--reference',type=Path,default=Path('.local/pikafish.exe'))
    p.add_argument('--rust',type=Path,default=Path('target/release/rikafish.exe'))
    args=p.parse_args()
    paths=[args.reference,args.rust]
    print('candidate',digest(paths[1]),'reference',digest(paths[0]))
    check(options(paths[0])==options(paths[1]),'UCI option mismatch')
    engines=[]
    try:
        for path in paths:
            engines.append(Engine(path,Path('pikafish.nnue').resolve()))
        fens=Path('tests/positions.fen').read_text().splitlines()
        extra=[s for s in Path('tests/speedtest.fen').read_text().splitlines() if s]
        count=0
        for i,fen in enumerate(fens+extra):
            for flip in (False,True):
                a,b=[display(e,'position fen '+fen,flip) for e in engines]
                check(a==b and len(a)==24,(i,fen,flip,a,b))
                a,b=[evaluate(e) for e in engines]
                check(a==b,(i,fen,flip,a,b))
                count+=int(a is not None)
        print('Diagrams, FEN, keys, checkers, flips:',2*(len(fens)+len(extra)),'OK')
        print('Full NNUE traces (32 buckets, selected bucket, raw, final):',count,'OK')
        for name,pos,moves,expected in [
            ('chase','fen 3k5/9/9/n8/9/9/9/9/1R7/4K4 w - - 0 1','b1a1 a6b4 a1b1 b4a6 '*2,'mate 1'),
            ('perpetual check','fen 4k4/3R5/9/9/4P4/9/9/9/9/4K4 w - - 0 1','d8e8 e9d9 e8d8 d9e9 '*2,'mate 1'),
            ('repetition','startpos','b0c2 b9c7 c2b0 c7b9 '*2,'cp 0'),
            ('rule60','fen '+fens[0]+' - - 119 1','b0c2','cp 0'),
            ('insufficient','fen 3k5/9/9/9/9/9/9/9/9/4K4 w - - 0 1','e0f0','cp 0'),
            ('stalemate','fen 4k4/3R5/9/9/4P4/9/9/9/9/4K4 w - - 0 1','e0f0','mate 1'),
        ]:
            *prior,last=moves.split()
            pos='position '+pos+(' moves '+' '.join(prior) if prior else '')
            results=[]
            for e in engines:
                text=e.run('ucinewgame\n'+pos+'\ngo depth 1 searchmoves '+last,'bestmove ')
                check('bestmove '+last in text,text)
                results.append(re.findall(r'score ((?:mate|cp) -?\d+)',text)[-1])
            check(results==[expected]*2,(name,results))
            print(name,results,'OK')
        for moves in ('b0c2 b9c7 c2b0 c7b9', 'h2h9 i9h9', 'h2e2 h9g7'):
            a,b=[display(e,'position startpos moves '+moves) for e in engines]
            check(a==b,(moves,a,b))
        for e in engines:
            line=e.run(f'ucinewgame\nposition fen {fens[43]}\ngo mate 2','bestmove ')
            check('score mate 2' in line and 'bestmove c9d7' in line,line)
            line=e.run('position fen 4k4/3R5/9/9/4P4/9/9/9/9/5K3 b - - 1 1\ngo depth 1','bestmove ')
            check('score mate 0' in line and 'bestmove (none)' in line,line)
            line=e.run('position startpos\ngo depth 2 searchmoves a0a0','bestmove ')
            check('bestmove (none)' not in line and ' tbhits 0 ' in line,line)
            def depth8(cmd):
                text=e.run(cmd+'\ngo depth 8','bestmove ')
                return re.findall(r'depth 8 seldepth .*? nodes (\d+)',text)[-1],text.splitlines()[-1]
            cold=depth8('ucinewgame\nposition startpos')
            depth8('position startpos')
            check(depth8('setoption name Clear Hash')==cold,'Clear Hash mismatch')
            print(e.name,'go mate, no legal move, empty searchmoves fallback, clear hash: OK')
        for d,count in [(5,133312995)]:
            for e in engines:
                text=e.run('position startpos\ngo perft '+str(d),'Nodes searched:')
                check(text.endswith(str(count)),text)
            print('perft',d,count,'OK')
    finally:
        for e in engines:
            e.close()
    for exe in paths:
        out=command(exe,'bench','16','1','3','default','perft')
        check(re.search(r'Nodes searched\s+: 2450899',out),out[-512:])
        print('bench perft',exe,'2450899 OK')
        for name in ('help','--help','license','--license'):
            check('GPL' in command(exe,name),name)
        check('Compiled by' in command(exe,'compiler'),'compiler')
        out=command(exe,'speedtest','1','16','1')
        check('Position 258/258' in out and 'Warmup position 3/3' in out and re.search(r'Nodes/second\s+: [1-9]',out),out[-1024:])
        print('help/license/compiler/speedtest',exe,'OK')


if __name__=='__main__':
    main()
