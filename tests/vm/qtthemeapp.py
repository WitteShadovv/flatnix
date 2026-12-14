# SPDX-License-Identifier: GPL-3.0-or-later
"""vm-theming-qt test app.

qtthemeapp.py 5|6    a Qt 5 / Qt 6 (PyQt) window titled flatnix-theming-qt5/6
                     whose background is the palette's Window colour; prints
                     a JSON line with the style, palette, colour scheme,
                     loaded theme plugins and the qt5ct/qt6ct configuration
                     the app sees
"""

import json
import os
import sys


def read(path: str) -> str | None:
    try:
        with open(path, errors="replace") as f:
            return f.read(8192)
    except OSError:
        return None


def main(major: str) -> None:
    if major == "5":
        from PyQt5.QtCore import QT_VERSION_STR, QTimer
        from PyQt5.QtGui import QPalette
        from PyQt5.QtWidgets import QApplication, QLabel, QPushButton, QVBoxLayout, QWidget

        roles = {"window": QPalette.Window, "button": QPalette.Button}
    else:
        from PyQt6.QtCore import QT_VERSION_STR, QTimer
        from PyQt6.QtGui import QPalette
        from PyQt6.QtWidgets import QApplication, QLabel, QPushButton, QVBoxLayout, QWidget

        roles = {"window": QPalette.ColorRole.Window, "button": QPalette.ColorRole.Button}

    title = f"flatnix-theming-qt{major}"
    app = QApplication([sys.argv[0]])
    w = QWidget()
    w.setWindowTitle(title)
    w.setAutoFillBackground(True)
    lay = QVBoxLayout(w)
    lay.addWidget(QLabel("flatnix"))
    lay.addWidget(QPushButton("button"))
    lay.addStretch(1)
    w.resize(640, 400)
    w.show()

    def report() -> None:
        pal = app.palette()
        out: dict = {
            "qt": QT_VERSION_STR,
            "platform": app.platformName(),
            "style": app.style().objectName(),
            "palette": {k: pal.color(r).name() for k, r in roles.items()},
            "env": {
                k: os.environ.get(k)
                for k in (
                    "QT_PLUGIN_PATH",
                    "QT_QPA_PLATFORMTHEME",
                    "QT_STYLE_OVERRIDE",
                    "XDG_CONFIG_HOME",
                    "XDG_DATA_DIRS",
                )
            },
        }
        if major == "6":
            out["colorScheme"] = str(app.styleHints().colorScheme())
        with open("/proc/self/maps") as f:
            maps = {ln.split()[-1] for ln in f if "/platformthemes/" in ln or "/styles/" in ln}
        out["plugins"] = sorted(maps)
        cfg = os.environ.get("XDG_CONFIG_HOME", "")
        out["conf"] = {n: read(os.path.join(cfg, n, f"{n}.conf")) for n in ("qt5ct", "qt6ct")}
        kv: dict[str, list[str]] = {}
        for d in os.environ.get("XDG_DATA_DIRS", "").split(":"):
            try:
                kv[d] = sorted(os.listdir(os.path.join(d, "Kvantum")))
            except OSError:
                pass
        out["kvantum"] = {
            "config": read(os.path.join(cfg, "Kvantum", "kvantum.kvconfig")),
            "themes": kv,
        }
        print(json.dumps(out), flush=True)

    QTimer.singleShot(500, report)
    sys.exit(app.exec() if major == "6" else app.exec_())


if __name__ == "__main__":
    if len(sys.argv) < 2 or sys.argv[1] not in ("5", "6"):
        sys.exit(__doc__)
    main(sys.argv[1])
