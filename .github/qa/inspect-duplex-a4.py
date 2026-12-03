"""Verify the duplex controls and rendered order of the signed A4 spool output."""

import json
import pathlib
import re
import subprocess
import sys
import tempfile

from PIL import Image


expected = {
    "simplex": (False, None),
    "long-edge": (True, False),
    "short-edge": (True, True),
}


def read_job_control(raw):
    features = re.findall(rb"^%%BeginFeature:\s*\*Duplex\s+([^\s]+)", raw, re.MULTILINE | re.IGNORECASE)
    if features:
        mapped = {
            b"none": (False, None),
            b"duplexnotumble": (True, False),
            b"duplextumble": (True, True),
        }
        modes = {mapped.get(value.lower()) for value in features}
        if len(modes) == 1 and None not in modes:
            return modes.pop(), features
    duplex = re.findall(rb"/Duplex\s+(true|false)(?=[\s/>])", raw, re.IGNORECASE)
    tumble = re.findall(rb"/Tumble\s+(true|false)(?=[\s/>])", raw, re.IGNORECASE)
    if duplex and all(value.lower() == duplex[-1].lower() for value in duplex):
        on = duplex[-1].lower() == b"true"
        if not on:
            return (False, None), (duplex, tumble)
        if tumble and all(value.lower() == tumble[-1].lower() for value in tumble):
            return (True, tumble[-1].lower() == b"true"), (duplex, tumble)
    pjl_duplex = re.findall(rb"@PJL\s+SET\s+DUPLEX\s*=\s*(ON|OFF)", raw, re.IGNORECASE)
    pjl_binding = re.findall(rb"@PJL\s+SET\s+BINDING\s*=\s*(LONGEDGE|SHORTEDGE|LEFT|TOP)", raw, re.IGNORECASE)
    if pjl_duplex:
        on = pjl_duplex[-1].upper() == b"ON"
        if not on:
            return (False, None), (pjl_duplex, pjl_binding)
        if pjl_binding:
            return (True, pjl_binding[-1].upper() in (b"SHORTEDGE", b"TOP")), (pjl_duplex, pjl_binding)
    raise AssertionError(f"Unresolved duplex controls {(features, duplex, tumble, pjl_duplex, pjl_binding)}")


def marker_ink(page):
    with Image.open(page) as image:
        return sum(min(pixel) < 225 for pixel in image.convert("RGB").getdata())



root = pathlib.Path(sys.argv[1])
load = lambda name: json.loads((root / name).read_text(encoding="utf-8-sig"))
before = load("defaults-before.json")
assert {"TwoSidedLongEdge", "TwoSidedShortEdge"} <= set(before["AdvertisedDuplex"]), before
assert before["DuplexingMode"] == "TwoSidedLongEdge", before
print("default snapshot", json.dumps(before))
with tempfile.TemporaryDirectory() as work:
    work = pathlib.Path(work)
    for mode, expected_controls in expected.items():
        report = load(f"{mode}.json")
        assert load(f"{mode}-defaults-after.json") == before, mode
        source = root / f"{mode}.prn"
        if report["outcome"] == "refused":
            assert not source.exists(), report
            print(mode, "refused before handoff", report["message"])
            continue
        assert report["outcome"] == "submitted", report
        raw = source.read_bytes()
        controls, evidence = read_job_control(raw)
        assert controls == expected_controls, (mode, controls, evidence)
        head = raw.find(b"%!")
        assert 0 <= head < 4096, (mode, raw[:32])
        ps = work / f"{mode}.ps"
        ps.write_bytes(raw[head:])
        subprocess.run(["gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=png16m", "-r72",
                        f"-sOutputFile={work / mode}-%d.png", str(ps)], check=True)
        ink = [marker_ink(page) for page in sorted(work.glob(f"{mode}-*.png"))]
        assert len(ink) == 2 and ink[0] > 250 and 3 * ink[0] < ink[1] < 6 * ink[0], (mode, ink)
        print(mode, "duplex", controls[0], "tumble", controls[1], "raw controls", evidence, "artboards", [1, 2], "marker pixels", ink, report["message"])
