#!/usr/bin/env python3
"""Checks the color contrast of the LocalMinutes design tokens (WCAG 2.2 AA).

Reads the --lm-* tokens from apps/desktop/ui/src/styles.css for the light theme
(the first :root block) and the dark theme (:root[data-theme="dark"]). Checks:

- text on each ground: 4.5:1 (WCAG 1.4.3);
- controls, focus ring and status marks on each ground: 3:1 (WCAG 1.4.11);
- the dark tokens in @media (prefers-color-scheme: dark) are the same as in
  :root[data-theme="dark"] (the two copies must not drift).

Exit code 1 when a check fails. Run: python3 scripts/check-contrast.py
"""

import re
import sys
from pathlib import Path

CSS = Path(__file__).resolve().parent.parent / "apps/desktop/ui/src/styles.css"

GROUNDS = ["bg", "bg-subtle", "sidebar", "raised"]
TEXT = ["text", "text-2", "text-3", "accent-text", "rec-text", "warn-text", "ok"]

# (foreground, background, minimum ratio, where it is used)
PAIRS = (
    [(t, g, 4.5, "text") for t in TEXT for g in GROUNDS]
    + [
        ("text", "accent-soft", 4.5, "selected row, playing line"),
        ("accent-text", "accent-soft", 4.5, "active item on selected row"),
        ("text-2", "accent-soft", 4.5, "meta on selected row"),
        ("text-3", "accent-soft", 4.5, "time and pill on selected row"),
        ("on-accent", "accent", 4.5, "main button"),
        ("on-accent", "accent-hover", 4.5, "main button hover"),
        ("on-accent", "rec", 4.5, "stop and delete buttons"),
        ("warn-text", "warn-soft", 4.5, "warning box"),
        ("text", "warn-soft", 4.5, "warning box text"),
        ("rec-text", "rec-soft", 4.5, "recording area"),
        ("text", "rec-soft", 4.5, "recording area text"),
        ("text", "mark", 4.5, "search match"),
    ]
    + [(c, g, 3.0, "control border") for c in ["control"] for g in GROUNDS]
    + [(c, g, 3.0, "focus ring, progress") for c in ["accent"] for g in GROUNDS]
    + [("ok", "bg", 3.0, "sound level bar"), ("warn-text", "rec-soft", 3.0, "border of a silent level bar")]
    + [("text-2", "rec-soft", 4.5, "recording area, second line")]
    + [("rec", g, 3.0, "recording dot") for g in ["bg", "sidebar", "rec-soft"]]
)


def block(css: str, selector_regex: str) -> dict:
    m = re.search(selector_regex + r"\s*\{(.*?)\}", css, re.S)
    if not m:
        sys.exit(f"cannot find the block {selector_regex!r} in {CSS}")
    return dict(re.findall(r"--lm-([a-z0-9-]+):\s*(#[0-9A-Fa-f]{6})\b", m.group(1)))


def luminance(hex_color: str) -> float:
    def channel(c: int) -> float:
        c = c / 255
        return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4

    r, g, b = (int(hex_color[i : i + 2], 16) for i in (1, 3, 5))
    return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b)


def ratio(a: str, b: str) -> float:
    la, lb = sorted((luminance(a), luminance(b)), reverse=True)
    return (la + 0.05) / (lb + 0.05)


def main() -> int:
    css = CSS.read_text()
    light = block(css, r"(?m)^:root")
    dark = {**light, **block(css, r':root\[data-theme="dark"\]')}
    dark_media = block(css, r':root:not\(\[data-theme="light"\]\)')
    failures = 0

    drift = {k: (v, dark.get(k)) for k, v in dark_media.items() if dark.get(k, "").lower() != v.lower()}
    if drift:
        failures += 1
        print("FAIL the two dark theme blocks differ:", drift)

    for name, tokens in (("light", light), ("dark", dark)):
        worst = None
        for fg, bg, need, use in PAIRS:
            if fg not in tokens or bg not in tokens:
                failures += 1
                print(f"FAIL {name}: token --lm-{fg} or --lm-{bg} is missing")
                continue
            r = ratio(tokens[fg], tokens[bg])
            if worst is None or r - need < worst[0] - worst[1]:
                worst = (r, need, fg, bg)
            if r < need:
                failures += 1
                print(f"FAIL {name}: --lm-{fg} on --lm-{bg} = {r:.2f}:1, needs {need}:1 ({use})")
        r, need, fg, bg = worst
        print(f"{name}: {len(PAIRS)} pairs checked; closest: --lm-{fg} on --lm-{bg} = {r:.2f}:1 (needs {need}:1)")

    print("OK" if failures == 0 else f"{failures} problem(s)")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
