"""Check the packaged binaries against the local generator output."""

from pathlib import Path
import sys
import zlib


def check_archive(binary, data):
    # Older mod builds included a gzip stream containing a ZIP of the reports.
    start = 0
    while (start := data.find(b"\x1f\x8b\x08", start)) >= 0:
        try:
            header = zlib.decompressobj(wbits=31).decompress(data[start : start + 32768], 65536)
        except zlib.error:
            header = b""
        if header.startswith(b"PK\x03\x04") and b"version.json" in header:
            raise SystemExit(f"{binary} contains an archive of vanilla reports")
        start += 3


def check_reports(binary, data, root):
    # Most item reports have the same prefix. Skip a whole group after one scan.
    absent = set()
    reports = (root / "reports").rglob("*.json")
    extracted = (root / "glowberry").glob("*.json")
    for path in [root / "version.json", *reports, *extracted]:
        report = path.read_bytes()
        prefix = report[:32]
        if prefix in absent:
            continue
        if prefix not in data:
            absent.add(prefix)
        elif report in data:
            raise SystemExit(f"{binary} contains {path}")


for name in sys.argv[1:]:
    payload = Path(name).read_bytes()
    check_archive(name, payload)
    check_reports(name, payload, Path("data/generated"))
