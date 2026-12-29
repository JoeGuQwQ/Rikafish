"""Rebuild with a profile from the disjoint 258-position speedtest corpus.

Windows GNU, Rust 1.101 / LLVM 23. The GNU sysroot lacks profiler_builtins;
use MSYS2 UCRT compiler-rt for the instrumentation build only. See UPSTREAM.md.
No environment changes are made outside the child processes.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    p = argparse.ArgumentParser()
    p.add_argument('--out', type=Path, default=Path('Rikafish.exe'))
    p.add_argument('--root', type=Path, default=Path('.local/pgo'))
    p.add_argument('--profdata', type=Path, help='Existing llvm-profdata.exe')
    p.add_argument('--rt', type=Path, help='Existing libclang_rt.profile-x86_64.a')
    p.add_argument('--flags', default='-Ctarget-cpu=native')
    args = p.parse_args()
    root = args.root.resolve()
    rt = args.rt or root/'libprofile.a'
    tool = args.profdata or next((root/'verified').rglob('llvm-profdata.exe'))
    target = 'x86_64-pc-windows-gnu'
    cargo = shutil.which('cargo') or str(Path.home()/'.cargo/bin/cargo.exe')
    net = Path('pikafish.nnue')
    training = Path('tests/speedtest.fen')
    training_boards = {line.split()[0] for line in training.read_text().splitlines() if line}
    measured = Path('tests/positions.fen').read_text().splitlines()
    if any(measured[i].split()[0] in training_boards for i in (0, 1, 3)):
        raise ValueError('overlap between optimization corpus and speed test')
    if sha(net) != '071aefc0730e124876a97609a4a75624d62fa5d3155858c9646a1a8272e9e458':
        raise ValueError('wrong network')
    command = [cargo, 'build', '--release', '--locked', '--offline', '--target',target,
               '--target-dir',str(root/'build'), '--bin','rikafish']
    exe = root/'build'/target/'release/rikafish.exe'
    folder = root/'training'
    folder.mkdir(exist_ok=True, parents=True)
    for f in folder.glob('*.profraw'):
        f.unlink()
    profile = root/'rikafish.profdata'
    def build(flags,bootstrap=False):
        env=os.environ.copy()
        env.pop('RUSTFLAGS',None)
        if bootstrap:
            env['RUSTC_BOOTSTRAP']='1'
        else:
            env.pop('RUSTC_BOOTSTRAP',None)
        env['CARGO_ENCODED_RUSTFLAGS']='\x1f'.join(args.flags.split()+flags)
        subprocess.run(command,check=True,env=env)
    build(['-Zno-profiler-runtime',f'-Cprofile-generate={folder.as_posix()}',
           '-Clink-arg=-Wl,-u,__llvm_profile_runtime,--start-group,' + rt.resolve().as_posix() +
           ',-lmingwex,-lmingw32,-lmsvcrt,-lkernel32,-lgcc,--end-group'],True)
    with (root/'training.log').open('w') as out:
        subprocess.run([exe,'bench','16','1','12500',training,'nodes'],stdout=out,check=True,timeout=180)
    traces=list(folder.glob('*.profraw'))
    if not traces:
        raise RuntimeError('no training profile')
    subprocess.run([tool,'merge','-o',profile,*traces],check=True)
    build([f'-Cprofile-use={profile.as_posix()}'])
    subprocess.run([exe,'uci'],stdout=subprocess.DEVNULL,check=True,timeout=10)
    args.out.parent.mkdir(exist_ok=True,parents=True)
    shutil.copyfile(exe,args.out)
    print(json.dumps({'flags':args.flags,'runtime':sha(rt),'tool':sha(tool),'corpus':sha(training),
        'training':'bench 16 1 12500 tests/speedtest.fen nodes','profile':sha(profile),'exe':sha(args.out)}))


if __name__=='__main__':
    main()
