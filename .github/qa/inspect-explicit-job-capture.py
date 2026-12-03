"""Verify explicit grayscale and restored colour in captured PostScript jobs."""

import json
import pathlib
import subprocess
import sys
import tempfile

from PIL import Image


root = pathlib.Path(sys.argv[1])
with tempfile.TemporaryDirectory() as scratch:
    scratch = pathlib.Path(scratch)
    for driver in ("imagesetter", "ps-class"):
        folder = root / driver
        configuration = folder / "queue-monochrome.json"
        if configuration.exists():
            print(driver, "queue default", json.loads(configuration.read_text(encoding="utf-8-sig")))
        for case in ("monochrome", "color"):
            report = json.loads((folder / f"{case}.json").read_text())
            print(driver, case, report)
            assert report["grayscaleComposed"] == (case == "monochrome")
            source = folder / f"{case}.prn"
            if report["outcome"] == "refused":
                assert driver == "ps-class" and case == "monochrome" and not source.exists(), report
                continue
            assert report["outcome"] == "submitted", report
            captured = source.read_bytes()
            header = captured.find(b"%!")
            assert 0 <= header <= 1024, (driver, case, captured[:32])
            ps = scratch / f"{driver}-{case}.ps"
            ps.write_bytes(captured[header:])
            image_prefix = scratch / f"{driver}-{case}"
            subprocess.run(
                ["gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=png16m", "-r72",
                 f"-sOutputFile={image_prefix}-%d.png", str(ps)],
                check=True,
            )
            pages = sorted(scratch.glob(f"{image_prefix.name}-*.png"))
            assert len(pages) == 2, (driver, case, pages)
            for page in pages:
                with Image.open(page) as image:
                    pixels = list(image.convert("RGB").getdata())
                ink = sum(min(rgb) < 225 for rgb in pixels)
                chroma = sum(max(rgb) - min(rgb) > 18 for rgb in pixels)
                assert ink > 250, (driver, case, page, ink)
                assert (chroma > 250 if case == "color" else chroma == 0), (driver, case, page, chroma)
                print(driver, case, page.name, "ink", ink, "non-neutral", chroma)
