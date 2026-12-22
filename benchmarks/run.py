"""Sizes on public logs (Loghub, CC BY 4.0), against xz and zstd if they are installed.

python benchmarks/run.py [NAME...]     needs `cargo build --release` first; downloads to .data/
"""

import io
import shutil
import subprocess
import sys
import tarfile
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).parent.parent
DATA = ROOT / ".data"
SOURCE = "https://zenodo.org/api/records/8196385/files/{}/content"
# The development logs that fit into a quick run. They were used to choose the method.
LOGS = {
    "Apache": "Apache.tar.gz",
    "HealthApp": "HealthApp.tar.gz",
    "HPC": "HPC.zip",
    "Linux": "Linux.tar.gz",
    "Mac": "Mac.tar.gz",
    "Proxifier": "Proxifier.tar.gz",
    "Zookeeper": "Zookeeper.tar.gz",
}


def fetch(name: str) -> Path:
    target = DATA / f"{name}.log"
    if not target.exists():
        DATA.mkdir(exist_ok=True)
        with urllib.request.urlopen(SOURCE.format(LOGS[name]), timeout=300) as response:
            archive = io.BytesIO(response.read())
        target.write_bytes(only_log(archive, LOGS[name]))
    return target


def only_log(archive: io.BytesIO, name: str) -> bytes:
    if name.endswith(".zip"):
        with zipfile.ZipFile(archive) as z:
            return z.read(next(n for n in z.namelist() if n.endswith(".log")))
    with tarfile.open(fileobj=archive) as tar:
        file = tar.extractfile(next(m for m in tar if m.name.endswith(".log")))
        assert file is not None
        return file.read()


def main() -> None:
    program = shutil.which("dejalog", path=str(ROOT / "target/release"))
    if program is None:
        sys.exit("run cargo build --release first")
    rivals = {"xz -9e": ["xz", "-9e", "-T1", "-kc"], "zstd -22": ["zstd", "--ultra", "-22", "-qc"]}
    rivals = {name: command for name, command in rivals.items() if shutil.which(command[0])}
    print("| Log | Bytes | " + " | ".join([*rivals, "dejalog"]) + " |")
    print("|---" * (len(rivals) + 3) + "|")
    for name in sys.argv[1:] or LOGS:
        path = fetch(name)
        size = path.stat().st_size
        sizes = [len(subprocess.run([*c, path], capture_output=True, check=True).stdout) for c in rivals.values()]
        packed = subprocess.run([program, "compress", path, "-q", "-o", "-"], capture_output=True, check=True).stdout
        restored = subprocess.run([program, "decompress", "-", "-q"], input=packed, capture_output=True, check=True)
        assert restored.stdout == path.read_bytes(), f"{name} does not come back"
        ratios = [f"{size / s:.1f}" for s in [*sizes, len(packed)]]
        print(f"| {name} | {size} | " + " | ".join(ratios) + " |", flush=True)


if __name__ == "__main__":
    main()
