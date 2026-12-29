"""Fetch the pinned Pikafish network without replacing a good file on failure."""
import hashlib
from pathlib import Path
import shutil
import tempfile
import urllib.request

URL = 'https://github.com/official-pikafish/Networks/releases/download/master-net/pikafish.nnue'
SHA256 = '071aefc0730e124876a97609a4a75624d62fa5d3155858c9646a1a8272e9e458'
DEST = Path(__file__).resolve().parents[1] / 'pikafish.nnue'


def digest(path):
    h = hashlib.sha256()
    with path.open('rb') as f:
        for block in iter(lambda: f.read(1024 * 1024), b''):
            h.update(block)
    return h.hexdigest()


def main():
    print('Pikafish NNUE license: https://github.com/official-pikafish/Networks#nnue-license')
    if DEST.is_file() and digest(DEST) == SHA256:
        print(f'OK: {DEST} ({SHA256})')
        return
    with tempfile.TemporaryDirectory(dir=DEST.parent) as temp:
        part = Path(temp) / 'network.part'
        with urllib.request.urlopen(URL, timeout=300) as src, part.open('wb') as f:
            shutil.copyfileobj(src, f)
        actual = digest(part)
        if actual != SHA256:
            raise SystemExit(f'Expected {SHA256}, received {actual}. Check for a master-net update; see UPSTREAM.md.')
        part.replace(DEST)
    print(f'OK: {DEST} ({SHA256})')


if __name__ == '__main__':
    main()
