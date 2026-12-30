"""Build one portable UCI executable or verify a complete release set."""
import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import tomllib
from zipfile import ZIP_DEFLATED, ZIP_STORED, ZipFile, ZipInfo

import net

ROOT = Path(__file__).resolve().parents[1]
VERSION = 'v' + tomllib.loads((ROOT / 'Cargo.toml').read_text(encoding='utf8'))['package']['version']
TARGETS = {
    'x86_64-pc-windows-msvc': 'windows-x64',
    'i686-pc-windows-msvc': 'windows-x86',
    'aarch64-pc-windows-msvc': 'windows-arm64',
    'x86_64-apple-darwin': 'macos-x64',
    'aarch64-apple-darwin': 'macos-arm64',
    'x86_64-unknown-linux-gnu': 'linux-x64',
    'i686-unknown-linux-gnu': 'linux-x86',
    'aarch64-unknown-linux-gnu': 'linux-arm64',
    'armv7-unknown-linux-gnueabihf': 'linux-armv7',
    'aarch64-linux-android': 'android-arm64-v8a',
    'armv7-linux-androideabi': 'android-armeabi-v7a',
    'x86_64-linux-android': 'android-x86_64',
    'i686-linux-android': 'android-x86',
}
DOCS = ['LICENSE', 'NNUE-LICENSE.txt', 'AUTHORS', 'README.md', 'UPSTREAM.md', 'scripts/net.py']


def archive(target):
    return ROOT / 'dist' / f'Rikafish-{VERSION}-{TARGETS[target]}.zip'


def verify(target):
    name = 'Rikafish.exe' if 'windows' in target else 'rikafish'
    with ZipFile(archive(target)) as z:
        if sorted(z.namelist()) != sorted([name, net.DEST.name, *DOCS]) or z.testzip():
            raise ValueError(f'Invalid archive: {target}')
        with z.open(net.DEST.name) as weights:
            if hashlib.file_digest(weights, 'sha256').hexdigest() != net.SHA256:
                raise ValueError(f'Incorrect NNUE in {target}')
        data = z.read(name)
        arch = target.split('-')[0]
        if 'windows' in target:
            offset = int.from_bytes(data[60:64], 'little')
            machine = {'x86_64': 0x8664, 'i686': 0x14c, 'aarch64': 0xaa64}[arch]
            valid = data[:2] == b'MZ' and data[offset:offset+6] == b'PE\0\0' + machine.to_bytes(2, 'little')
        elif 'apple' in target:
            cpu = 0x100000c if arch == 'aarch64' else 0x1000007
            valid = data[:8] == b'\xcf\xfa\xed\xfe' + cpu.to_bytes(4, 'little')
        else:
            machine = {'x86_64': 62, 'i686': 3, 'armv7': 40, 'aarch64': 183}[arch]
            valid = data[:4] == b'\x7fELF' and int.from_bytes(data[18:20], 'little') == machine
            valid &= (b'/system/bin/linker' in data) == ('android' in target)
        if not valid or not z.getinfo(name).external_attr >> 16 & 0o111:
            raise ValueError(f'Wrong executable: {target}')
    print('Verified', archive(target).name)


def build(target):
    if not net.DEST.is_file() or net.digest(net.DEST) != net.SHA256:
        raise ValueError('Missing or incorrect pikafish.nnue; run python scripts/net.py first')
    env = os.environ.copy()
    for key in ('RUSTFLAGS', 'CARGO_ENCODED_RUSTFLAGS'):
        env.pop(key, None)
    linker = 'CARGO_TARGET_' + target.upper().replace('-', '_') + '_LINKER'
    runner = []
    if 'android' in target:
        ndk = Path(env.get('ANDROID_NDK_HOME') or env['ANDROID_NDK_ROOT'])
        clang = target.replace('armv7-', 'armv7a-') + '24-clang'
        env[linker] = str(ndk / 'toolchains/llvm/prebuilt/linux-x86_64/bin' / clang)
    elif target.startswith('armv7-'):
        env[linker] = 'arm-linux-gnueabihf-gcc'
        runner = ['qemu-arm', '-L', '/usr/arm-linux-gnueabihf']
    elif 'windows' in target:
        env[linker.removesuffix('LINKER') + 'RUSTFLAGS'] = '-C target-feature=+crt-static'
    output = ROOT / 'target'
    subprocess.run(['cargo', 'build', '--release', '--locked', '--bin', 'rikafish',
                    '--target', target, '--target-dir', output], env=env, cwd=ROOT, check=True)
    name = 'Rikafish.exe' if 'windows' in target else 'rikafish'
    binary = output / target / 'release' / name.lower()
    if 'apple' in target:
        arch = 'arm64' if target.startswith('aarch64') else 'x86_64'
        subprocess.run(['lipo', binary, '-verify_arch', arch], check=True)
    if 'android' not in target and target not in ('aarch64-pc-windows-msvc', 'aarch64-apple-darwin'):
        result = subprocess.run([*runner, binary], text=True, capture_output=True, timeout=60,
                                input='uci\nposition startpos\ngo perft 3\nquit\n', check=True)
        if 'uciok' not in result.stdout or 'Nodes searched: 79666' not in result.stdout:
            raise RuntimeError(result.stdout)
        print('UCI and perft(3) OK')
    package(target, binary)


def package(target, binary):
    name = 'Rikafish.exe' if 'windows' in target else 'rikafish'
    dest = archive(target)
    dest.parent.mkdir(exist_ok=True)
    with ZipFile(dest, 'w', ZIP_DEFLATED) as z:
        for item in DOCS:
            z.write(ROOT / item, item)
        # The upstream network is already Zstandard-compressed.
        z.write(net.DEST, net.DEST.name, compress_type=ZIP_STORED)
        entry = ZipInfo(name)
        entry.create_system = 3
        entry.external_attr = 0o100755 << 16
        z.writestr(entry, binary.read_bytes(), compress_type=ZIP_DEFLATED)
    verify(target)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument('target', nargs='?', choices=TARGETS)
    mode.add_argument('--verify', action='store_true')
    args = parser.parse_args()
    if os.getenv('GITHUB_REF_TYPE') == 'tag' and os.environ['GITHUB_REF_NAME'] != VERSION:
        parser.error(f'Expected tag {VERSION}')
    if args.verify:
        if set((ROOT / 'dist').glob('*.zip')) != {archive(t) for t in TARGETS}:
            parser.error('Release archive set does not match the target list')
        for target in TARGETS:
            verify(target)
    else:
        build(args.target)
