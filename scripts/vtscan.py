#!/usr/bin/env python3
"""VirusTotal check of release files (stdlib only). Part of every release, see docs/release-checks.md.

  python scripts/vtscan.py dist/windows/Tether_0.5.31_x64-setup.exe dist/quick/TetherQS-0.5.29.exe ...

Per file: look the SHA-256 up on VirusTotal; if unknown, upload it (files over 32 MB through an
upload URL) and wait for the analysis. A known file is scanned again, the same bytes, when its report
no longer counts: a clean one after 24 hours, a flagged one after 2 hours (from a day after the first
scan on, once a day). Earlier it only names the time. The full report is saved as
tools/release/virustotal/<file name>/<sha256 prefix>.json plus one line per scan in summary.md there.
Exit 1 when a file is FLAGGED (a Microsoft detection, or two or more engines); a single detection by
another engine is WARN (reported, exit 0). 2 on errors, which includes a file without a finished
analysis newer than the last one, or without an answer from Microsoft in it (verdict ERROR): no result
is never CLEAN. Self-check: python -I scripts/vtscan.py --selftest

API key: env VT_API_KEY, else the file C:\\vms\\virustotal\\api-key.txt (never printed or saved).
Uploading shares the file with VirusTotal's partners; release files are public anyway.
"""
import contextlib
import hashlib
import io
import json
import os
import sys
import tempfile
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

API = "https://www.virustotal.com/api/v3"
KEY_FILE = Path(r"C:\vms\virustotal\api-key.txt")
OUT = Path(__file__).resolve().parent.parent / "tools" / "release" / "virustotal"
DIRECT_LIMIT = 32 * 1024 * 1024


def key() -> str:
    k = os.environ.get("VT_API_KEY", "").strip()
    if not k and KEY_FILE.exists():
        k = KEY_FILE.read_text(encoding="utf-8").strip()
    if not k:
        sys.exit(f"no VirusTotal API key: set VT_API_KEY or write it to {KEY_FILE}")
    return k


_last = [0.0]
GAP = 15.5  # free API: 4 requests a minute (500 a day): never send faster


def call(method: str, url: str, k: str, body: bytes | None = None, ctype: str | None = None) -> dict:
    wait = _last[0] + GAP - time.monotonic()
    if wait > 0:
        time.sleep(wait)
    _last[0] = time.monotonic()
    req =urllib.request.Request(url if url.startswith("http") else API + url, data=body, method=method)
    req.add_header("x-apikey", k)
    req.add_header("accept", "application/json")
    if ctype:
        req.add_header("content-type", ctype)
    for attempt in range(6):
        try:
            with urllib.request.urlopen(req, timeout=600) as r:
                return json.loads(r.read() or b"{}")
        except urllib.error.HTTPError as e:
            if e.code == 404:
                return {}
            if e.code == 429 and attempt < 5:  # free API: 4 requests a minute
                time.sleep(20)
                continue
            raise RuntimeError(f"VirusTotal {method} {url}: HTTP {e.code} {e.read()[:200]!r}") from None
    return {}


def upload(path: Path, k: str) -> str:
    url = "/files"
    if path.stat().st_size > DIRECT_LIMIT:
        url = call("GET", "/files/upload_url", k)["data"]
    b = uuid.uuid4().hex
    body = (f"--{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{path.name}\"\r\n"
            "Content-Type: application/octet-stream\r\n\r\n").encode() + path.read_bytes() + f"\r\n--{b}--\r\n".encode()
    return call("POST", url, k, body, f"multipart/form-data; boundary={b}")["data"]["id"]


def verdict(stats: dict, microsoft: str | None) -> str:
    """CLEAN; WARN for a single detection by an engine other than Microsoft (ML guesses of small
    engines are common for unsigned remote-access tools); FLAGGED for a Microsoft detection (Defender
    blocks downloads with it) or two or more engines; ERROR when Microsoft did not answer (`microsoft`:
    its category; also "timeout" or "failure") and the others do not flag the file: unknown file, or
    the analysis did not finish in time."""
    bad = stats.get("malicious", 0) + stats.get("suspicious", 0)
    if bad > 1 or microsoft in ("malicious", "suspicious"):
        return "FLAGGED"
    if microsoft not in ("undetected", "harmless"):
        return "ERROR"
    return "WARN" if bad else "CLEAN"


HOUR = 3600


def attrs(rep: dict) -> dict:
    return rep.get("data", {}).get("attributes", {})


def judge(rep: dict) -> tuple[str, list[str]]:
    """Verdict and detections ("engine: name") of a report."""
    results = attrs(rep).get("last_analysis_results", {})
    hits = sorted(f"{eng}: {r.get('result')}" for eng, r in results.items() if r.get("category") in ("malicious", "suspicious"))
    return verdict(attrs(rep).get("last_analysis_stats", {}), results.get("Microsoft", {}).get("category")), hits


def a_day_old(rep: dict) -> bool:
    """The last scan was a day or more after the first one."""
    date = attrs(rep).get("last_analysis_date", 0)
    return date - attrs(rep).get("first_submission_date", date) >= 24 * HOUR


def counts_until(rep: dict) -> int:
    """From then on the file is scanned again; before, the report stands."""
    v = judge(rep)[0]
    if v == "ERROR":
        return 0
    return attrs(rep).get("last_analysis_date", 0) + (2 if v == "FLAGGED" and not a_day_old(rep) else 24) * HOUR


def scan(path: Path, k: str) -> tuple[str, dict]:
    """SHA-256 and report; an empty report when there is none that counts."""
    sha = hashlib.sha256(path.read_bytes()).hexdigest()
    old = call("GET", f"/files/{sha}", k)
    if time.time() < counts_until(old):
        return sha, old
    # The bytes stay, the question is asked again: a report belongs to them, not to the version.
    aid = call("POST", f"/files/{sha}/analyse", k)["data"]["id"] if old else upload(path, k)
    for _ in range(30):  # one status query a minute, up to 30 min (quota)
        time.sleep(45)
        a = call("GET", f"/analyses/{aid}", k)
        if a.get("data", {}).get("attributes", {}).get("status") == "completed":
            break
    for _ in range(10):  # the file object can lag behind the finished analysis
        rep = call("GET", f"/files/{sha}", k)
        if attrs(rep).get("last_analysis_stats") and attrs(rep).get("last_analysis_date", 0) > attrs(old).get("last_analysis_date", 0):
            return sha, rep
        time.sleep(30)
    return sha, {}  # never the old verdict


def main(files: list[str]) -> int:
    if not files:
        print(__doc__)
        return 2
    k = key()
    worst = 0
    for f in files:
        p = Path(f)
        try:
            sha, rep = scan(p, k)
        except Exception as e:  # noqa: BLE001 - report and go on with the next file
            print(f"ERROR {p.name}: {e}")
            worst = max(worst, 2)
            continue
        stats = attrs(rep).get("last_analysis_stats", {})
        v, hits = judge(rep)
        if rep:
            d = OUT / p.name
            d.mkdir(parents=True, exist_ok=True)
            (d / f"{sha[:16]}.json").write_text(json.dumps(rep, indent=1, sort_keys=True), encoding="utf-8")
        local = lambda t: time.strftime("%Y-%m-%d %H:%M", time.localtime(t))  # noqa: E731
        line = (f"| {local(attrs(rep).get('last_analysis_date', time.time()))} | {p.name} | `{sha[:16]}` | {v} | "
                f"{stats.get('malicious', 0)} malicious, {stats.get('suspicious', 0)} suspicious, "
                f"{stats.get('undetected', 0)} undetected | {'; '.join(hits) or '-'} |")
        summary = OUT / "summary.md"
        if not summary.exists():
            OUT.mkdir(parents=True, exist_ok=True)
            summary.write_text("# VirusTotal results of release files\n\n| Checked | File | SHA-256 | Verdict | Engines | Detections |\n"
                               "| --- | --- | --- | --- | --- | --- |\n", encoding="utf-8")
        if line not in summary.read_text(encoding="utf-8"):  # one line per scan, not per question
            with summary.open("a", encoding="utf-8") as s:
                s.write(line + "\n")
        print(f"{v} {p.name} {sha[:16]} {stats}" + (f"\n  " + "\n  ".join(hits) if hits else ""))
        print(f"  https://www.virustotal.com/gui/file/{sha}")
        if v == "ERROR" and rep:
            print("  Microsoft gave no answer in this scan. Run this again with the same file.")
        if v == "FLAGGED":
            print(f"  Do not build again. Scan the same file again after {local(counts_until(rep))}.")
            microsoft = [h for h in hits if h.lower().startswith("microsoft:")]
            if microsoft and a_day_old(rep):
                print(f"  Still flagged a day after the first scan. Report it to Microsoft (docs/release-checks.md): {p.name}, {sha}, {microsoft[0]}")
        worst = max(worst, {"FLAGGED": 1, "ERROR": 2}.get(v, 0))
    return worst


def selftest() -> None:
    assert verdict({}, None) == "ERROR"
    assert verdict({"malicious": 0, "undetected": 70}, "undetected") == "CLEAN"
    assert verdict({"malicious": 1, "undetected": 69}, "undetected") == "WARN"
    assert verdict({"malicious": 1, "undetected": 69}, "malicious") == "FLAGGED"
    assert verdict({"malicious": 1, "suspicious": 1, "undetected": 68}, "undetected") == "FLAGGED"
    for none in ("timeout", "confirmed-timeout", "failure", "type-unsupported", None):
        assert verdict({"malicious": 0, "timeout": 1, "undetected": 69}, none) == "ERROR"
        assert verdict({"malicious": 1, "timeout": 1, "undetected": 68}, none) == "ERROR"
        assert verdict({"malicious": 2, "timeout": 1, "undetected": 67}, none) == "FLAGGED"
    with tempfile.TemporaryDirectory() as tmp:
        selftest_again(Path(tmp))
    print("selftest ok")


def selftest_again(tmp: Path) -> None:
    """Made-up answers of VirusTotal and a clock of our own: nothing is sent, nothing waits."""
    global OUT
    os.environ["VT_API_KEY"] = "none"
    OUT = tmp / "out"
    file = tmp / "Tether 1.exe"
    file.write_bytes(b"release")
    now, sent, found = [1_800_000_000.0], [], {}
    time.time = lambda: now[0]
    time.sleep = lambda s: now.__setitem__(0, now[0] + s)

    def report(flagged: bool, date: float, first: float, microsoft: str = "undetected") -> dict:
        return {"data": {"attributes": {
            "last_analysis_date": int(date), "first_submission_date": int(first),
            "last_analysis_stats": {"malicious": int(flagged), "undetected": 69},
            "last_analysis_results": {"Microsoft": {"category": "malicious", "result": "Trojan!ml"} if flagged else {"category": microsoft, "result": None}}}}}

    def run(known: dict, then: dict) -> tuple[int, str, list[str]]:
        """Exit code, output and what was asked of VirusTotal, which has `known` and `then` after a scan."""
        found.clear(), sent.clear()
        found.update(known)

        def answer(method, url, _k, body=None, _ctype=None):
            if method == "POST":
                sent.append(f"upload {b'release' in body}" if url == "/files" else url.rsplit("/", 1)[1])
                return {"data": {"id": "a1"}}
            if url == "/analyses/a1":
                found.clear(), found.update(then)
                return {"data": {"attributes": {"status": "completed"}}}
            assert url == f"/files/{hashlib.sha256(b'release').hexdigest()}", url
            return dict(found)

        globals()["call"] = answer
        with contextlib.redirect_stdout(io.StringIO()) as out:
            rc = main([str(file)])
        return rc, out.getvalue(), list(sent)

    t = now[0]
    clean = report(False, t + 30 * HOUR, t)
    rc, _, asked = run({}, report(True, t + 60, t))
    assert (rc, asked) == (1, ["upload True"]), "unknown: uploaded"
    # An hour later: not asked again, the time is named.
    now[0] = t + HOUR
    rc, out, asked = run(report(True, t + 60, t), clean)
    assert (rc, asked) == (1, []) and time.strftime("%Y-%m-%d %H:%M", time.localtime(t + 60 + 2 * HOUR)) in out, out
    assert "Microsoft (docs" not in out
    # Three hours later: the same bytes once more, and one clean scan is enough.
    now[0] = t + 3 * HOUR
    assert run(report(True, t + 60, t), clean)[::2] == (0, ["analyse"])
    # Flagged, then scanned again without an answer from Microsoft: no result, and asked again at once.
    silent = report(False, t + 3 * HOUR, t, "timeout")
    rc, out, asked = run(report(True, t + 60, t), silent)
    assert (rc, asked) == (2, ["analyse"]) and out.startswith("ERROR") and "Microsoft gave no answer" in out, out
    assert run(silent, clean)[::2] == (0, ["analyse"])
    lines = [x for x in (OUT / "summary.md").read_text(encoding="utf-8").splitlines() if "Tether 1.exe" in x]
    assert [x.split(" | ")[3] for x in lines] == ["FLAGGED", "CLEAN", "ERROR"], lines
    # The analysis is finished, its report still the old one.
    now[0] = t + 3 * HOUR
    assert run(report(True, t + 60, t), report(True, t + 60, t))[::2] == (2, ["analyse"])
    assert run(report(False, t - 25 * HOUR, t), report(False, t - 25 * HOUR, t))[::2] == (2, ["analyse"]), "a clean one neither"
    # A clean report counts for a day.
    now[0] = t + 23 * HOUR
    assert run(report(False, t, t), {})[::2] == (0, [])
    now[0] = t + 25 * HOUR
    assert run(report(False, t, t), report(True, t + 26 * HOUR, t))[::2] == (1, ["analyse"])
    # Still flagged after a day: to be reported, and asked once a day from then on.
    now[0] = t + 30 * HOUR
    rc, out, asked = run(report(True, t + 25 * HOUR, t), clean)
    assert (rc, asked) == (1, []) and f"Microsoft (docs/release-checks.md): Tether 1.exe, {hashlib.sha256(b'release').hexdigest()}, Microsoft: Trojan!ml" in out, out
    now[0] = t + 50 * HOUR
    assert run(report(True, t + 25 * HOUR, t), report(False, t + 50 * HOUR, t))[::2] == (0, ["analyse"])
    # Known, but never scanned to the end.
    assert run({"data": {"attributes": {}}}, report(False, t + 51 * HOUR, t))[::2] == (0, ["analyse"])


if __name__ == "__main__":
    sys.exit(selftest() if sys.argv[1:] == ["--selftest"] else main(sys.argv[1:]))
