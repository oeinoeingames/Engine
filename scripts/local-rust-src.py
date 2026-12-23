#!/usr/bin/env python3
"""Supply matching rust-src to nightly Cargo without modifying an installed toolchain."""
import hashlib
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
import urllib.request

root = Path(__file__).resolve().parents[1] / ".local"
source = Path(subprocess.check_output(["rustc", "+nightly", "--print", "sysroot"], text=True).strip())
lib = source / "lib/rustlib"
manifest = tomllib.loads((lib / "multirust-channel-manifest.toml").read_text())
component = manifest["pkg"]["rust-src"]["target"]["*"]
work = root / ("rust-src-" + component["xz_hash"][:16])
work.mkdir(parents=True, exist_ok=True)
archive = work / "rust-src.tar.xz"
def matches(path):
    return path.is_file() and hashlib.sha256(path.read_bytes()).hexdigest() == component["xz_hash"]


if not matches(archive):
    # Never leave a partial download at the cache path.
    with tempfile.TemporaryDirectory(dir=work) as temp:
        path = Path(temp)/archive.name
        with urllib.request.urlopen(component["xz_url"], timeout=120) as response, path.open("wb") as out:
            shutil.copyfileobj(response, out)
        if not matches(path):
            raise SystemExit(f"rust-src checksum mismatch for {archive}")
        path.replace(archive)
with tarfile.open(archive, "r:xz") as payload:
    payload.extractall(work, filter="data")
sysroot = work / "rust-src-nightly/rust-src"
(sysroot / "bin").mkdir(exist_ok=True)
shutil.copy2(source / "bin/rustc",sysroot / "bin/rustc")
for path in [*(source / "lib").glob("*.dylib"),*(source / "lib").glob("*.so*"),*lib.glob("*")]:
    dst = sysroot / path.relative_to(source)
    if dst.parent == sysroot / "lib":
        if dst.is_symlink():
            dst.unlink()
        shutil.copy2(path, dst)
    elif not dst.exists() and not dst.is_symlink():
        dst.symlink_to(path)
(root / "nightly-rustc").write_text(str(sysroot / "bin/rustc"))
print(sysroot)
