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
    pages = list(output.parent.glob(f"{output.name}-*.png"))
    assert len(pages) == 1, (source, pages)
    with Image.open(pages[0]) as image:
        return image.convert("RGB")


def marks(image):
    bounds = {"blue": [], "red": [], "green": []}
    for index, (r, g, b) in enumerate(image.getdata()):
        color = None
        if b > r + 45 and b > g + 35:
            color = "blue"
        elif r > g + 40 and r > b + 40:
            color = "red"
        elif g > r + 35 and g > b + 30:
            color = "green"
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
        images = {}
        proof = {}
        for case in ("baseline", "candidate"):
            captured = (folder / f"{case}.prn").read_bytes()
            header = captured.find(b"%!")
            assert 0 <= header <= 1024, (driver, case, captured[:32])
            ps = work / f"{driver}-{case}.ps"
            ps.write_bytes(captured[header:])
            images[case] = raster(ps, work / f"{driver}-{case}")
            proof[case] = marks(images[case])
        source = folder / "candidate-composed.pdf"
        subprocess.run(["qpdf", "--check", str(source)], check=True)
        reference = raster(source, work / f"{driver}-source")
        proof["composed"] = marks(reference)
        for color in ("blue", "red", "green"):
            expected = proof["composed"][color]
            actual = proof["candidate"][color]
            assert expected["pixels"] > 30, (driver, color, expected)
            assert 0.65 <= actual["pixels"] / expected["pixels"] <= 1.35, (driver, color, proof)
        if driver == "ps-class":
            assert ImageChops.difference(images["baseline"], images["candidate"]).getbbox() is None
        else:
            prepared = folder / "candidate-prepared.pdf"
            subprocess.run(["qpdf", "--check", str(prepared)], check=True)
            proof["prepared"] = marks(raster(prepared, work / "prepared"))
            for color in ("blue", "red", "green"):
                expected = proof["composed"][color]
                actual = proof["prepared"][color]
                assert 0.85 <= actual["pixels"] / expected["pixels"] <= 1.15, (color, proof)
                assert max(abs(a - b) for a, b in zip(actual["center"], expected["center"])) <= 2, (color, proof)
        print(driver, json.dumps(proof, sort_keys=True))
