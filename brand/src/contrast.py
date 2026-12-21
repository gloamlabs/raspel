"""Check WCAG 2.x contrast for every text and mark pairing the identity uses.

    python3 brand/src/contrast.py

Exits with status 1 if a pairing falls below its required ratio.
Body and label text need 4.5:1. Large text (24 px+, or 18.66 px+ bold)
and graphical marks such as cells, rules and outlines need 3:1.
"""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).parent))
from tokens import LIGHT, DARK  # noqa: E402


def luminance(hex_color):
    rgb = [int(hex_color.lstrip("#")[i:i + 2], 16) / 255 for i in (0, 2, 4)]
    lin = [c / 12.92 if c <= 0.03928 else ((c + 0.055) / 1.055) ** 2.4 for c in rgb]
    return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2]


def ratio(a, b):
    la, lb = sorted((luminance(a), luminance(b)), reverse=True)
    return (la + 0.05) / (lb + 0.05)


# (foreground key, background key, minimum ratio, what it is used for)
PAIRS = [
    ("ink", "bg", 4.5, "body text"),
    ("ink", "surface", 4.5, "text in boxes"),
    ("ink2", "bg", 4.5, "labels and captions"),
    ("ink2", "surface", 4.5, "labels in boxes"),
    ("blue", "bg", 4.5, "links and permitted labels"),
    ("blue", "surface", 4.5, "links in boxes"),
    ("ink", "tint", 4.5, "text on a permitted region"),
    ("witness_text", "bg", 4.5, "witness labels and values"),
    ("witness_text", "surface", 4.5, "witness labels in boxes"),
    ("witness", "bg", 3.0, "witness outline and cells"),
    ("witness", "surface", 3.0, "witness outline in boxes"),
    ("blue", "mute", 3.0, "probability share against the rest of a cell"),
    ("ink", "mute", 3.0, "cell against its unshaded part"),
]


def main():
    failed = False
    for name, t in (("light", LIGHT), ("dark", DARK)):
        print(f"{name}")
        for fg, bg, need, use in PAIRS:
            r = ratio(t[fg], t[bg])
            ok = r >= need
            failed |= not ok
            print(f"  {'pass' if ok else 'FAIL'}  {r:5.2f}:1  need {need}:1  {fg} on {bg}  ({use})")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
