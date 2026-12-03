"""Verify artwork in the two signed Windows drivers' actual file-port captures."""

import json
import pathlib
import subprocess
import sys
import tempfile

from PIL import Image, ImageChops


def raster(source, output):
    subprocess.run(
        [
            "gs", "-q", "-dSAFER", "-dBATCH", "-dNOPAUSE", "-sDEVICE=png16m",
            "-r72", f"-sOutputFile={output}-%d.png", str(source),
        ],
        check=True,
    )
    pages = sorted(output.parent.glob(f"{output.name}-*.png"))
    assert pages, source
    result = []
    for page in pages:
        with Image.open(page) as image:
            result.append(image.convert("RGB"))
    return result


def marks(image, neutral_y=None):
    bounds = {"blue": [], "red": [], "neutral_dark": []}
    for index, (r, g, b) in enumerate(image.getdata()):
        color = None
        if b > r + 45 and b > g + 35:
            color = "blue"
        elif r > g + 40 and r > b + 40:
            color = "red"
        elif neutral_y is not None and abs(index // image.width - neutral_y) <= 20 and max(r, g, b) - min(r, g, b) <= 8 and max(r, g, b) < 120:
            color = "neutral_dark"
        if color is not None:
            bounds[color].append((index % image.width, index // image.width))
    return {
        color: {
            "pixels": len(points),
            "center": [round(sum(axis) / len(points), 1) for axis in zip(*points)] if points else [],
        }
        for color, points in bounds.items()
    }


root = pathlib.Path(sys.argv[1])
with tempfile.TemporaryDirectory() as work:
    work = pathlib.Path(work)
    for driver in ("imagesetter", "ps-class"):
        folder = root / driver
        order_centers = None
        layouts = ("all", "range", "mono") if (folder / "mono-configuration.json").exists() else ("all", "range")
        for layout in layouts:
            prefix = f"{driver}-{layout}"
            expected_boards = [4, 2] if layout == "range" else [1, 2, 3, 4]
            source = folder / f"{layout}-candidate-composed.pdf"
            subprocess.run(["qpdf", "--check", str(source)], check=True)
            composed = list(map(marks, raster(source, work / f"{prefix}-source")))
            assert len(composed) == len(expected_boards)
            centers = [page["blue"]["center"][0] for page in composed]
            if layout == "all":
                order_centers = centers
                assert all(right - left > 20 for left, right in zip(centers, centers[1:])), centers
            assert centers == [order_centers[index - 1] for index in expected_boards], (prefix, centers)
            assert [page["red"]["pixels"] > 100 for page in composed] == [index % 2 == 0 for index in expected_boards]
            images = {}
            proof = {"composed": composed}
            for case in ("baseline", "candidate"):
                captured = (folder / f"{layout}-{case}.prn").read_bytes()
                header = captured.find(b"%!")
                assert 0 <= header <= 1024, (prefix, case, captured[:32])
                ps = work / f"{prefix}-{case}.ps"
                ps.write_bytes(captured[header:])
                images[case] = raster(ps, work / f"{prefix}-{case}")
                assert len(images[case]) == len(expected_boards), (prefix, case)
                proof[case] = [marks(image, original["blue"]["center"][1] if layout == "mono" else None) for image, original in zip(images[case], composed)]
            for case in ("baseline", "candidate"):
                for original, printed in zip(composed, proof[case]):
                    marker = "neutral_dark" if layout == "mono" and printed["blue"]["pixels"] < 15 else "blue"
                    assert printed[marker]["pixels"] > 100, (prefix, case, printed)
                    assert abs(printed[marker]["center"][0] - original["blue"]["center"][0]) <= 4, (prefix, case, printed)
            if layout != "mono":
                assert [page["red"]["pixels"] > 100 for page in proof["candidate"]] == [index % 2 == 0 for index in expected_boards]
            if driver == "ps-class":
                assert all(ImageChops.difference(a, b).getbbox() is None for a, b in zip(images["baseline"], images["candidate"])), prefix
            else:
                prepared = folder / f"{layout}-candidate-prepared.pdf"
                subprocess.run(["qpdf", "--check", str(prepared)], check=True)
                proof["prepared"] = list(map(marks, raster(prepared, work / f"{prefix}-prepared")))
                assert len(proof["prepared"]) == len(composed)
                for expected, actual in zip(composed, proof["prepared"]):
                    for color in ("blue", "red"):
                        if expected[color]["pixels"] == 0:
                            assert actual[color]["pixels"] == 0, (prefix, color, actual)
                            continue
                        assert 0.85 <= actual[color]["pixels"] / expected[color]["pixels"] <= 1.15, (prefix, color, actual)
                        assert max(abs(a - b) for a, b in zip(actual[color]["center"], expected[color]["center"])) <= 2, (prefix, color, actual)
            if layout == "mono":
                result = {}
                for case in ("baseline", "candidate"):
                    result[case] = all(
                        max(r, g, b) - min(r, g, b) <= 8 for page in images[case] for r, g, b in page.getdata()
                    )
                print(driver, "queue-default monochrome applied", json.dumps(result, sort_keys=True))
            print(prefix, json.dumps({"order": expected_boards, "marks": proof}, sort_keys=True))
        if "mono" not in layouts:
            print(driver, "queue default monochrome unavailable", (folder / "mono-unavailable.txt").read_text(encoding="utf-8-sig"))
