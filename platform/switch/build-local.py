#!/usr/bin/env python3
"""Build a Switch NRO in the official devkitPro arm64 Linux toolchain on Apple silicon."""

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import fcntl
import gzip
import hashlib
import json
import platform
import re
import shlex
import signal
import shutil
import subprocess
import sys
import urllib.request
import zlib


ROOT = Path(__file__).resolve().parents[2]
LOCAL = ROOT / ".local" / "devkitpro"
GUEST = LOCAL / "guest"
REPO = "devkitpro/devkita64"
REGISTRY = f"https://registry-1.docker.io/v2/{REPO}"
IMAGE_DIGEST = "645416b7ca52cbeccec64423d8a536e7f856521eceb964d4e7feeff54c5001f4"
ALPINE = "https://dl-cdn.alpinelinux.org/alpine/v3.23/releases/aarch64"
ALPINE_ISO = "alpine-virt-3.23.8-aarch64.iso"
BASE_FILES = (
    ("vfkit", "https://api.github.com/repos/crc-org/vfkit/releases/assets/469356258",
     "0ed83fc8ca7aa708598835480dba1362406aa7cd1dab3b27464eb76327d9652d",
     {"Accept": "application/octet-stream"}),
    (ALPINE_ISO, f"{ALPINE}/{ALPINE_ISO}",
     "a7a629b626a7bb9e72590b5ff37261aea99cf3fa5ddd395ca4681f15465a6f94", {}),
)
INIT = """#!/bin/sh
set -e
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
bb=/bin/busybox
$bb mount -t proc proc /proc
$bb mount -t sysfs sysfs /sys
$bb mount -t devtmpfs devtmpfs /dev
modprobe virtio_pci
modprobe virtiofs
$bb mkdir -p /workspace
$bb mount -t virtiofs workspace /workspace
root=/workspace/.local/devkitpro/guest
for dir in workspace proc sys dev; do
    case "$dir" in
        workspace) source=/workspace ;;
        *) source=/$dir ;;
    esac
    $bb mount -o bind "$source" "$root/$dir"
done
status=0
$bb chroot "$root" /bin/bash /workspace/.local/devkitpro/guest-build.sh || status=$?
echo "SWITCH_GUEST_STATUS=$status"
$bb sync
$bb poweroff -f
"""


def checksum(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def fetch(item):
    name, url, digest, headers = item
    target = LOCAL / name
    if target.is_file() and checksum(target) == digest:
        return target
    pending = target.with_suffix(".download")
    print(f"Downloading {name}", flush=True)
    with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=60) as response:
        with pending.open("wb") as output:
            shutil.copyfileobj(response, output, length=1024 * 1024)
    if checksum(pending) != digest:
        pending.unlink()
        raise RuntimeError(f"Checksum mismatch for {name}")
    pending.replace(target)
    return target


def prepare_guest():
    stamp = GUEST / ".image-digest"
    if stamp.is_file() and stamp.read_text() == IMAGE_DIGEST:
        return
    # Untagged directories from earlier local runs remain available outside the new image.
    if GUEST.exists():
        GUEST.rename(LOCAL / ("guest-previous-" + str(GUEST.stat().st_mtime_ns)))
    token_url = f"https://auth.docker.io/token?service=registry.docker.io&scope=repository:{REPO}:pull"
    with urllib.request.urlopen(token_url, timeout=30) as response:
        headers = {"Authorization": f"Bearer {json.load(response)['token']}"}
    manifest_url = f"{REGISTRY}/manifests/sha256:{IMAGE_DIGEST}"
    request = urllib.request.Request(manifest_url, headers={
        **headers, "Accept": "application/vnd.oci.image.manifest.v1+json"
    })
    with urllib.request.urlopen(request, timeout=30) as response:
        manifest = response.read()
    if hashlib.sha256(manifest).hexdigest() != IMAGE_DIGEST:
        raise RuntimeError("The devkitPro image manifest did not match its digest")

    layers = []
    for i, layer in enumerate(json.loads(manifest)["layers"]):
        digest = layer["digest"]
        layers.append((f"image-{i}.tar.gz", f"{REGISTRY}/blobs/{digest}",
                       digest.removeprefix("sha256:"), headers))
    with ThreadPoolExecutor(max_workers=4) as pool:
        archives = list(pool.map(fetch, layers))

    GUEST.mkdir()
    for archive in archives:
        print(f"Extracting {archive.name}", flush=True)
        subprocess.run(["/usr/bin/bsdtar", "--no-same-owner", "--exclude", "dev/*",
                        "-xf", str(archive), "-C", str(GUEST)], check=True)
    for directory in ("workspace", "proc", "sys", "dev"):
        (GUEST / directory).mkdir(exist_ok=True)
    stamp.write_text(IMAGE_DIGEST)


def prepare_boot_files():
    version = "2"
    stamp = LOCAL / "boot-files-version"
    if stamp.is_file() and stamp.read_text() == version:
        return
    with ThreadPoolExecutor(max_workers=2) as pool:
        tuple(pool.map(fetch, BASE_FILES))
    (LOCAL / "vfkit").chmod(0o755)
    source = ["/usr/bin/bsdtar", "-xOf", str(LOCAL / ALPINE_ISO)]
    packed = subprocess.check_output([*source, "boot/vmlinuz-virt"])
    for match in re.finditer(rb"\x1f\x8b\x08", packed):
        try:
            image = zlib.decompress(packed[match.start():], wbits=31)
        except zlib.error:
            continue
        if image[56:60] == b"ARM\x64":
            (LOCAL / "Image").write_bytes(image)
            break
    else:
        raise RuntimeError("Could not extract the ARM64 Linux kernel")

    overlay = LOCAL / "init-overlay"
    overlay.mkdir(exist_ok=True)
    init = overlay / "engine-init"
    init.write_text(INIT)
    init.chmod(0o755)
    archive = subprocess.run(["/usr/bin/cpio", "-o", "-H", "newc"],
                             input=b"engine-init\n", cwd=overlay, check=True,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE).stdout
    initramfs = gzip.decompress(subprocess.check_output([*source, "boot/initramfs-virt"]))
    (LOCAL / "switch-initramfs").write_bytes(gzip.compress(initramfs + archive, mtime=0))
    stamp.write_text(version)


def guest_argument(argument):
    name, has_value, value = argument.partition("=")
    if not has_value or name not in {"GAME_LIB", "ZIG_OBJ", "PAK", "STAGE_PAK", "APP_ICON", "VIDEO"} or not value:
        return argument
    try:
        relative = Path(value).resolve().relative_to(ROOT)
    except ValueError as error:
        raise ValueError(f"{name} must be inside the workspace") from error
    return f"{name}=/workspace/{relative.as_posix()}"


def build(arguments):
    command = ["make", "-C", "/workspace/platform/switch",
               *(guest_argument(argument) for argument in arguments)]
    (LOCAL / "guest-build.sh").write_text(
        "#!/bin/bash\nset -eu\n"
        "export DEVKITPRO=/opt/devkitpro\n"
        "export PATH=/opt/devkitpro/tools/bin:/usr/bin:/bin\n"
        + shlex.join(command) + "\n"
    )
    log = LOCAL / "guest.log"
    log.write_text("")
    print(shlex.join(command), flush=True)
    vm = [
        str(LOCAL / "vfkit"), "--cpus", "4", "--memory", "2048",
        "--kernel", str(LOCAL / "Image"), "--initrd", str(LOCAL / "switch-initramfs"),
        "--kernel-cmdline", "console=hvc0 rdinit=/engine-init panic=-1",
        "--device", f"virtio-serial,logFilePath={log}",
        "--device", f"virtio-fs,sharedDir={ROOT},mountTag=workspace",
        "--device", "virtio-rng",
    ]
    with subprocess.Popen(vm) as process:
        try:
            result = process.wait()
        except KeyboardInterrupt:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
            raise
    if result:
        raise subprocess.CalledProcessError(result, vm)
    output = log.read_text(errors="replace").replace("\0", "")
    start = output.find("make: Entering directory")
    print(output[start:] if start != -1 else output, end="")
    status = re.search(r"^SWITCH_GUEST_STATUS=(\d+)$", output, flags=re.MULTILINE)
    if not status:
        raise RuntimeError(f"The Linux build VM stopped before returning a status. See {log}")
    return int(status[1])


def main():
    if platform.system() != "Darwin" or platform.machine() != "arm64":
        raise RuntimeError("This launcher requires macOS on Apple silicon. Use make with DEVKITPRO.")
    LOCAL.mkdir(parents=True, exist_ok=True)
    with (LOCAL / "build.lock").open("w") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        prepare_boot_files()
        prepare_guest()
        return build(sys.argv[1:])


def interrupt(_signal, _frame):
    raise KeyboardInterrupt


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, interrupt)
    try:
        sys.exit(main())
    except KeyboardInterrupt:
        sys.exit(130)
    except (OSError, ValueError, RuntimeError, subprocess.CalledProcessError) as error:
        print(f"Switch build failed: {error}", file=sys.stderr)
        sys.exit(1)
