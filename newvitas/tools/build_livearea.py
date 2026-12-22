"""Puts the package's own artwork (art/, drawn by draw_art.py) where a picture is missing:
`build_livearea.py <static folder>`. Artwork already there is kept."""

import pathlib
import shutil
import sys


def main():
    art = pathlib.Path(__file__).resolve().parent.parent / "art"
    root = pathlib.Path(sys.argv[1]) / "sce_sys"
    for f in sorted(art.rglob("*.png")):
        to = root / f.relative_to(art)
        if not to.exists():
            to.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(f, to)


if __name__ == "__main__":
    main()
