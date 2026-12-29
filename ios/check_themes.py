#!/usr/bin/env python3
"""Verifies ios/Seimei/Theme.swift against web/themes/*.json and regenerates its token blocks.

Run from anywhere:
  python3 ios/check_themes.py           # verify: token parity, tints, WCAG contrast, t.<prop> uses
  python3 ios/check_themes.py --write   # rebuild the marked region in Theme.swift from the json

The json files are the source of truth (built by contrib/themes.py, checked by
crates/server/tests/themes.rs). chart4...chart6 are an iOS-only extension: web and Android
cap a chart at 3 series (web/chart.js MAX_SERIES), while the iOS parser accepts 6, so the
palette keeps three extra colors that the json does not define.
"""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
THEME_SWIFT = ROOT / "ios/Seimei/Theme.swift"
THEMES_DIR = ROOT / "web/themes"
SWIFT_DIR = ROOT / "ios/Seimei"

BEGIN = "// BEGIN generated tokens"
END = "// END generated tokens"

# json key -> Swift Tokens member, in declaration order.
KEYMAP = [
    ("surface", "surface"), ("surface-low", "surfaceLow"), ("surface-lowest", "surfaceLowest"),
    ("container", "container"), ("container-high", "containerHigh"), ("container-highest", "containerHighest"),
    ("primary", "primary"), ("on-primary", "onPrimary"),
    ("primary-container", "primaryContainer"), ("on-primary-container", "onPrimaryContainer"),
    ("inverse-primary", "inversePrimary"), ("tint", "tint"),
    ("tonal", "tonal"), ("on-tonal", "onTonal"),
    ("ok", "ok"), ("warn", "warn"), ("error", "error"),
    ("text", "text"), ("text-2", "text2"), ("text-3", "text3"), ("outline", "outline"),
    ("warn-container", "warnContainer"), ("on-warn-container", "onWarnContainer"),
    ("ok-container", "okContainer"), ("on-ok-container", "onOkContainer"),
    ("error-container", "errorContainer"), ("on-error-container", "onErrorContainer"),
    ("on-warn", "onWarn"),
    ("chart-1", "chart1"), ("chart-2", "chart2"), ("chart-3", "chart3"),
]

# iOS-only chart colors beyond the json's chart-1...3: (Swift member, hex).
CHART_EXTRA = {
    "dark": [("chart4", "A87FFB"), ("chart5", "E86399"), ("chart6", "E5B53B")],
    "light": [("chart4", "7C4DFF"), ("chart5", "C93772"), ("chart6", "B8820E")],
}

# (json id, Swift static name, Swift-escaped display name)
THEMES = [
    ("catppuccin", "catppuccin", "Catppuccin"),
    ("rose-pine", "rosePine", "Ros\\u{00E9} Pine"),
    ("gruvbox", "gruvbox", "Gruvbox"),
    ("nord", "nord", "Nord"),
]

SURFACES = ["surface", "surface-low", "container", "container-high", "container-highest"]
# What must stay readable: (foreground, backgrounds, WCAG minimum). Mirrors contrib/themes.py LEGIBLE,
# plus error as text on the reading surfaces at the AA 4.5 ratio.
LEGIBLE = (
    [(t, SURFACES, 4.5) for t in ("text", "text-2")]
    + [("text-3", ["surface", "surface-low", "container"], 4.5)]
    + [(f"on-{r}", [r], 4.5) for r in ("primary", "primary-container", "tonal", "warn", "warn-container",
                                      "ok-container", "error-container")]
    + [("error", ["surface", "surface-low", "container"], 4.5)]
    + [("primary", ["surface", "surface-low"], 3), ("outline", ["surface"], 3)]
    + [(r, ["surface-low"], 3) for r in ("warn", "error", "ok")]
    + [(f"chart-{i}", ["surface", "surface-low"], 3) for i in (1, 2, 3)]
)


def rgb(h):
    h = h.lstrip("#")
    return [int(h[i:i + 2], 16) for i in (0, 2, 4)]


def luminance(h):
    lin = [c / 255 / 12.92 if c / 255 <= .04045 else ((c / 255 + .055) / 1.055) ** 2.4 for c in rgb(h)]
    return .2126 * lin[0] + .7152 * lin[1] + .0722 * lin[2]


def contrast(a, b):
    la, lb = sorted([luminance(a), luminance(b)], reverse=True)
    return (la + .05) / (lb + .05)


def load_themes():
    return {json_id: json.loads((THEMES_DIR / f"{json_id}.json").read_text())
            for json_id, _, _ in THEMES}


def hex_upper(h):
    return h.lstrip("#").upper()


def tints_const_name(swift_id, variant):
    return f"{swift_id}{variant.capitalize()}Tints"


def generate_region(themes):
    lines = []
    for json_id, swift_id, _ in THEMES:
        for variant in ("dark", "light"):
            tints = themes[json_id][variant]["tints"]
            lines.append(f"    private static let {tints_const_name(swift_id, variant)}: [Color] = [")
            for i in range(0, len(tints), 4):
                chunk = ", ".join(f"Color(hex: 0x{hex_upper(t)})" for t in tints[i:i + 4])
                lines.append(f"        {chunk},")
            lines.append("    ]")
            lines.append("")
    groups = [
        [("surface", "surface"), ("surface-low", "surfaceLow"), ("surface-lowest", "surfaceLowest")],
        [("container", "container"), ("container-high", "containerHigh"), ("container-highest", "containerHighest")],
        [("primary", "primary"), ("on-primary", "onPrimary")],
        [("primary-container", "primaryContainer"), ("on-primary-container", "onPrimaryContainer")],
        [("inverse-primary", "inversePrimary"), ("tint", "tint")],
        [("tonal", "tonal"), ("on-tonal", "onTonal")],
        [("ok", "ok"), ("warn", "warn"), ("error", "error")],
        [("text", "text"), ("text-2", "text2"), ("text-3", "text3")],
        [("outline", "outline")],
        [("warn-container", "warnContainer"), ("on-warn-container", "onWarnContainer")],
        [("ok-container", "okContainer"), ("on-ok-container", "onOkContainer")],
        [("error-container", "errorContainer"), ("on-error-container", "onErrorContainer")],
        [("on-warn", "onWarn")],
        [("chart-1", "chart1"), ("chart-2", "chart2"), ("chart-3", "chart3")],
    ]
    for json_id, swift_id, name in THEMES:
        t = themes[json_id]
        lines.append(f"    static let {swift_id} = SeimeiTheme(")
        lines.append(f"        id: \"{json_id}\", name: \"{name}\", "
                     f"darkLabel: \"{t['dark']['label']}\", lightLabel: \"{t['light']['label']}\",")
        for variant in ("dark", "light"):
            v = t[variant]
            lines.append(f"        {variant}: Tokens(")
            for group in groups:
                parts = [f"{sk}: Color(hex: 0x{hex_upper(v[jk])})" for jk, sk in group]
                lines.append("            " + ", ".join(parts) + ",")
            extra = ", ".join(f"{sk}: Color(hex: 0x{h})" for sk, h in CHART_EXTRA[variant])
            lines.append("            " + extra + ",")
            lines.append(f"            tints: {tints_const_name(swift_id, variant)}")
            lines.append("        )" + ("," if variant == "dark" else ""))
        lines.append("    )")
        lines.append("")
    return "\n".join(lines).rstrip() + "\n"


def parse_region(src):
    """Extracts the generated region's tints constants and per-theme token hexes."""
    region = src[src.index(BEGIN):src.index(END)]
    tints = {}
    for m in re.finditer(r"private static let (\w+): \[Color\] = \[(.*?)\]", region, re.S):
        tints[m.group(1)] = [h.upper() for h in re.findall(r"0x([0-9A-Fa-f]{6})", m.group(2))]
    blocks = {}
    for m in re.finditer(r"static let (\w+) = SeimeiTheme\((.*?)\n    \)", region, re.S):
        blocks[m.group(1)] = m.group(2)
    tokens = {}
    for swift_id, body in blocks.items():
        for variant in ("dark", "light"):
            vm = re.search(variant + r": Tokens\((.*?)\n        \)", body, re.S)
            seg = vm.group(1) if vm else ""
            entry = {sk: h.upper() for sk, h in re.findall(r"(\w+): Color\(hex: 0x([0-9A-Fa-f]{6})\)", seg)}
            tm = re.search(r"tints: (\w+)", seg)
            entry["__tints_ref__"] = tm.group(1) if tm else ""
            tokens[(swift_id, variant)] = entry
    return tints, tokens, blocks


def verify(themes):
    src = THEME_SWIFT.read_text()
    problems = []
    tints, tokens, blocks = parse_region(src)

    for json_id, swift_id, name in THEMES:
        t = themes[json_id]
        body = blocks.get(swift_id, "")
        for label, want in (("id", json_id), ("name", name),
                            ("darkLabel", t["dark"]["label"]), ("lightLabel", t["light"]["label"])):
            m = re.search(label + r': "((?:[^"\\]|\\.)*)"', body)
            got = m.group(1) if m else None
            if got != want:
                problems.append(f"{swift_id} {label}: swift {got!r} vs json {want!r}")
        for variant in ("dark", "light"):
            v = t[variant]
            got = tokens.get((swift_id, variant), {})
            for jk, sk in KEYMAP:
                want = hex_upper(v[jk])
                if got.get(sk) != want:
                    problems.append(f"{swift_id} {variant} {sk}: swift {got.get(sk)} vs json {want}")
            ref = got.get("__tints_ref__", "")
            want_tints = [hex_upper(x) for x in v["tints"]]
            if tints.get(ref) != want_tints:
                problems.append(f"{swift_id} {variant} tints: {ref} gives {tints.get(ref)} vs json {want_tints}")
            # Contrast on the shipped Swift values, not only the json.
            shipped = {jk: got.get(sk) for jk, sk in KEYMAP}
            for fg, bgs, least in LEGIBLE:
                for bg in bgs:
                    f, b = shipped.get(fg), shipped.get(bg)
                    if not f or not b:
                        continue
                    ratio = contrast(f, b)
                    if ratio < least:
                        problems.append(f"{swift_id} {variant} contrast {fg} on {bg}: {ratio:.2f} < {least}")

    problems += verify_token_uses(src)
    return problems


def verify_token_uses(theme_src):
    """Every t.<prop> in ios/Seimei must resolve to a Tokens member declared in Theme.swift."""
    declared = set(re.findall(r"let (\w+): Color", theme_src))
    declared |= set(re.findall(r"let (\w+): \[Color\]", theme_src))
    declared |= set(re.findall(r"func (\w+)\(", theme_src))
    declared |= {"chartPalette", "tints"}
    # Locals named t that are not the tokens environment (Glass.swift's pan translation CGPoint).
    ignore = {"x", "y"}
    problems = []
    for path in sorted(SWIFT_DIR.glob("*.swift")):
        text = path.read_text()
        for m in re.finditer(r"\bt\.(\w+)", text):
            prop = m.group(1)
            if prop not in declared and prop not in ignore:
                line = text[:m.start()].count("\n") + 1
                problems.append(f"{path.name}:{line}: t.{prop} is not a Tokens member")
    return problems


def main():
    themes = load_themes()
    if "--write" in sys.argv:
        src = THEME_SWIFT.read_text()
        begin = src.index(BEGIN) + len(BEGIN)
        end = src.rindex("\n", 0, src.index(END)) + 1  # keep the END marker line's indentation
        THEME_SWIFT.write_text(src[:begin] + "\n" + generate_region(themes) + src[end:])
        print("regenerated the token region in", THEME_SWIFT)
    problems = verify(themes)
    if problems:
        print(f"{len(problems)} problem(s):")
        for p in problems:
            print(" -", p)
        sys.exit(1)
    print("theme tokens match web/themes/*.json, contrast rules pass, all t.<prop> uses resolve")


if __name__ == "__main__":
    main()
