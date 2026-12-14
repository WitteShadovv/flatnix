# SPDX-License-Identifier: GPL-3.0-or-later
"""Most frequent colour of a rectangle of a binary PPM (P6, maxval 255),
e.g. `grim -t ppm` output, as JSON.

  pixels.py <file.ppm> <x> <y> <width> <height>
"""

import collections
import json
import sys


def read_ppm(path: str) -> tuple[int, int, bytes]:
    with open(path, "rb") as f:
        data = f.read()
    fields: list[bytes] = []
    i = 0
    while len(fields) < 4:
        while data[i : i + 1].isspace():
            i += 1
        if data[i : i + 1] == b"#":
            while data[i : i + 1] not in (b"\n", b""):
                i += 1
            continue
        j = i
        while not data[j : j + 1].isspace():
            j += 1
        fields.append(data[i:j])
        i = j
    if fields[0] != b"P6" or int(fields[3]) != 255:
        sys.exit(f"{path}: not a P6 PPM with maxval 255")
    return int(fields[1]), int(fields[2]), data[i + 1 :]


def main() -> None:
    path = sys.argv[1]
    x, y, w, h = (int(v) for v in sys.argv[2:6])
    width, height, px = read_ppm(path)
    counts: collections.Counter[tuple[int, int, int]] = collections.Counter()
    for yy in range(max(y, 0), min(y + h, height)):
        row = yy * width * 3
        for xx in range(max(x, 0), min(x + w, width)):
            o = row + xx * 3
            counts[(px[o], px[o + 1], px[o + 2])] += 1
    total = sum(counts.values())
    (mode, n) = counts.most_common(1)[0] if counts else ((0, 0, 0), 0)
    print(
        json.dumps(
            {
                "mode": list(mode),
                "hex": "#{:02x}{:02x}{:02x}".format(*mode),
                "share": n / total if total else 0,
                "size": [width, height],
                "top": [[list(c), k] for c, k in counts.most_common(4)],
            }
        )
    )


if __name__ == "__main__":
    main()
