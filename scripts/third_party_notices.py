#!/usr/bin/env python3
"""Writes the third-party notices: what Ackee's binaries contain that is not Ackee's, and the
licence text each piece asks to travel with it.

Usage: scripts/third_party_notices.py [--check]

Two files, both generated, both committed:

  licenses/game-notices.txt    what a packaged game contains: the player (or the server) and the
                               SDK its gameplay module links. `ackee package` writes it into
                               every package as THIRD-PARTY-NOTICES.txt.
  licenses/engine-notices.txt  what the engine's own programs contain: the CLI, the editor, the
                               launcher, the player and the server.

Each starts with the engine's own licence (MIT OR Apache-2.0, listed under MIT, whose notice has
to travel with every copy, a packaged game included), then the pieces that are in this
repository (fonts, and code ported from elsewhere: see COMPONENTS), then lists every Rust crate
compiled into those programs with its licence text.
The crates are the programs' normal dependencies on every platform, from `cargo metadata`; build
scripts, dev-dependencies and proc-macros are left out, since none of them ends up in a binary.

A crate offered under a choice of licences ("MIT OR Apache-2.0") is listed under the one this
script takes (PREFERENCE), and all of an "AND" are listed. The text is the crate's own licence
file where it ships one, which is what carries its copyright line; where it ships none, the
standard text from licenses/texts/ with the authors the crate names. Apache-2.0 NOTICE files are
always included, as the Apache licence asks.

With --check, nothing is written: the script exits non-zero if either file is not what it would
write, which is what CI runs. Run it without --check after changing Cargo.lock or COMPONENTS.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LICENSES = ROOT / "licenses"
TEXTS = LICENSES / "texts"

# The programs each file covers, as the workspace packages they are built from. `ackee` is the
# Rust SDK a gameplay module links, so it is in a game too.
OUTPUTS = {
    "game-notices.txt": {
        "title": "Third-party notices for a game made with the Ackee Engine",
        "about": "This game is built with the Ackee Engine, whose own licence comes first. The "
        "engine contains the pieces after it, which are not Ackee's own and are used under the "
        "licences that follow them.",
        "roots": ["ackee_player", "ackee_server", "ackee"],
        "components": "game",
    },
    "engine-notices.txt": {
        "title": "Third-party notices for the Ackee Engine's programs",
        "about": "The Ackee Engine's command line tool, editor, launcher, player and server "
        "are under the engine's own licence, which comes first. They contain the pieces after "
        "it, which are not Ackee's own and are used under the licences that follow them. A "
        "packaged game carries its own list, THIRD-PARTY-NOTICES.txt.",
        "roots": [
            "ackee_cli",
            "ackee_editor",
            "ackee_launcher",
            "ackee_player",
            "ackee_server",
            "ackee",
        ],
        "components": "engine",
    },
}

# What is in this repository and not Ackee's: where it is, which programs carry it and the file
# holding its licence text (relative to the repository root).
COMPONENTS = [
    {
        "name": "Hack (font)",
        "where": "crates/ackee_render/fonts/Hack-Regular.ttf: the in-game UI's text",
        "in": {"game", "engine"},
        "licence": "MIT, with the Bitstream Vera licence for the glyphs it derives from",
        "text": "crates/ackee_render/fonts/Hack-LICENSE.txt",
    },
    {
        "name": "AMD FidelityFX SDK v1.1.4 (FSR 1, FSR 3.1 and FSR 3 frame generation)",
        "where": "crates/ackee_upscale: the upscaler, frame generation and their shaders are "
        "ported from it (see crates/ackee_upscale/LICENSES.md)",
        "in": {"game", "engine"},
        "licence": "MIT",
        "text": "licenses/components/FidelityFX-SDK.txt",
    },
    {
        "name": "Minimal AgX, by Benjamin Wrensch",
        "where": "crates/ackee_render: the AgX tonemapper's constants and curve fit "
        "(grading.rs and shaders/post.wgsl)",
        "in": {"game", "engine"},
        "licence": "MIT",
        "text": "licenses/components/Minimal-AgX.txt",
    },
    {
        "name": "NVAPI's declarations for NVIDIA Reflex, by NVIDIA Corporation",
        "where": "crates/ackee_render (low_latency/nvapi.rs): the function ids, parameter "
        "structures and marker numbers of NVAPI's low latency calls, transcribed from "
        "nvapi.h, nvapi_lite_common.h and nvapi_interface.h (github.com/NVIDIA/nvapi). No "
        "NVIDIA library is linked or shipped: the calls go to the nvapi64.dll the display "
        "driver installs",
        "in": {"game", "engine"},
        "licence": "MIT",
        "text": "licenses/components/NVAPI.txt",
    },
    {
        "name": "libvorbis 1.3.7's encoder, by the Xiph.Org Foundation",
        "where": "crates/ackee_audio (encode.rs): sounds encoded to Ogg Vorbis at cook, through "
        "zvidlib-vorbis-encoder, a Rust port of it",
        "in": {"game", "engine"},
        "licence": "BSD-3-Clause",
        "text": "licenses/components/libvorbis.txt",
    },
    {
        "name": "Hanken Grotesk (font)",
        "where": "crates/ackee_ui_kit/fonts: the interface text of the editor and the launcher",
        "in": {"engine"},
        "licence": "SIL Open Font License 1.1",
        "text": "crates/ackee_ui_kit/fonts/OFL-HankenGrotesk.txt",
    },
    {
        "name": "Azeret Mono (font)",
        "where": "crates/ackee_ui_kit/fonts: the monospaced text of the editor and the launcher",
        "in": {"engine"},
        "licence": "SIL Open Font License 1.1",
        "text": "crates/ackee_ui_kit/fonts/OFL-AzeretMono.txt",
    },
]

# Which licence of a choice is taken, most preferred first: the shortest obligations first.
# It is also the allowlist (Phase 30d): a crate shipped in a game whose licence, after the
# choice, is not on it fails this script, so a GPL-only or unlicensed dependency cannot reach
# a proprietary game unnoticed. Add a licence here only after reading what it asks of a game.
PREFERENCE = [
    "MIT",
    "Apache-2.0",
    "Apache-2.0 WITH LLVM-exception",
    "Zlib",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "0BSD",
    "Unlicense",
    "BSL-1.0",
    "Unicode-3.0",
    "CDLA-Permissive-2.0",
    "OFL-1.1",
    "Ubuntu-font-1.0",
    "MPL-2.0",
]

# Licences whose standard text is in licenses/texts/, for crates that ship no licence file.
STANDARD_TEXTS = {
    "Apache-2.0": "Apache-2.0.txt",
    "Apache-2.0 WITH LLVM-exception": "Apache-2.0.txt",
    "BSL-1.0": "BSL-1.0.txt",
    "MPL-2.0": "MPL-2.0.txt",
}

# Licences whose text carries the copyright line, so a crate without a file gets the template
# with its authors put in.
TEMPLATES = {
    "MIT": """Copyright (c) {holders}

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.""",
    "Zlib": """Copyright (c) {holders}

This software is provided 'as-is', without any express or implied
warranty. In no event will the authors be held liable for any damages
arising from the use of this software.

Permission is granted to anyone to use this software for any purpose,
including commercial applications, and to alter it and redistribute it
freely, subject to the following restrictions:

1. The origin of this software must not be misrepresented; you must not
   claim that you wrote the original software. If you use this software
   in a product, an acknowledgment in the product documentation would be
   appreciated but is not required.
2. Altered source versions must be plainly marked as such, and must not be
   misrepresented as being the original software.
3. This notice may not be removed or altered from any source distribution.""",
}

# Licence files some crates keep outside their root, relative to the crate.
EXTRA_FILES = {
    "epaint_default_fonts": [
        "fonts/Hack-Regular.txt",
        "fonts/OFL.txt",
        "fonts/UFL.txt",
        "fonts/emoji-icon-font-mit-license.txt",
    ],
}

# Code a crate compiles in from another project whose licence is only in the source's own
# comments: the vendored library, the file, a phrase inside the notice (whose comment block is
# what is copied out) and a standard text to follow it, if the notice only names its licence.
VENDORED = {
    "meshopt": [
        ("meshoptimizer, by Arseny Kapoulkine (vendored C++)", "vendor/src/meshoptimizer.h",
         "Permission is hereby granted", None),
    ],
    "basis_transcoder": [
        ("basis_universal's transcoder, by Binomial LLC (vendored C++)",
         "third_party/basis_universal/transcoder/basisu_transcoder.cpp",
         "Licensed under the Apache License", "Apache-2.0.txt"),
    ],
}

LICENCE_FILE = re.compile(r"^(licen[cs]e|copying|unlicense|copyright)", re.IGNORECASE)
NOTICE_FILE = re.compile(r"^notice", re.IGNORECASE)
# Licence files further down a crate: a vendored library's, which travel with the crate's own.
# Only text files; `copying.rs` is code. Tests, examples and benchmarks are not compiled in.
NESTED_SKIP = {"tests", "examples", "benches", "target", ".git"}
NESTED_EXTENSIONS = {"", ".txt", ".md", ".lib"}

# How a licence text is recognised from its words, for matching a crate's files to the licence
# taken. Each is a list of phrases that must all appear (case and spacing ignored).
SIGNATURES = {
    "MIT": ["permission is hereby granted, free of charge"],
    "Apache-2.0": ["apache license", "version 2.0"],
    "Zlib": ["this software is provided 'as-is'", "altered source versions must be plainly marked"],
    "BSD-3-Clause": ["redistribution and use in source and binary forms", "neither the name"],
    "BSD-2-Clause": ["redistribution and use in source and binary forms"],
    "ISC": ["permission to use, copy, modify, and/or distribute this software for any purpose",
            "provided that the above copyright notice"],
    "0BSD": ["permission to use, copy, modify, and/or distribute this software for any purpose"],
    "Unlicense": ["this is free and unencumbered software released into the public domain"],
    "BSL-1.0": ["boost software license"],
    "Unicode-3.0": ["unicode license"],
    "CDLA-Permissive-2.0": ["community data license agreement"],
    "MPL-2.0": ["mozilla public license"],
    "OFL-1.1": ["sil open font license"],
    "Ubuntu-font-1.0": ["ubuntu font licence"],
}

RULE = "=" * 78
THIN = "-" * 78


def squash(text: str) -> str:
    """A text's words, lower case, with any comment markers a licence was pasted in with gone."""
    lines = (re.sub(r"^\s*(//+|#+|\*+|/\*+)", "", line) for line in text.lower().splitlines())
    return " ".join(" ".join(lines).split())


def tidy(text: str) -> str:
    """A licence text with its line endings and trailing spaces made uniform."""
    lines = [line.rstrip() for line in text.replace("\r\n", "\n").replace("\r", "\n").split("\n")]
    while lines and not lines[0]:
        lines.pop(0)
    while lines and not lines[-1]:
        lines.pop()
    return "\n".join(lines)


def read_text(path: Path) -> str:
    return tidy(path.read_bytes().decode("utf-8", errors="replace"))


def is_pointer(text: str) -> bool:
    """A licence file that only names another (`../LICENSE.APACHE`): a symbolic link in the
    crate's repository, packaged as its target's path. Its crate's other files carry the text."""
    return len(text) < 80 and "\n" not in text and ("/" in text or "\\" in text)


def base_licence(licence: str) -> str:
    return "Apache-2.0" if licence.startswith("Apache-2.0") else licence


# Phrases that rule a licence out where its signature also appears in another's words: the
# Unicode licence grants its permission in MIT's words.
EXCLUDES = {"MIT": ["unicode license"]}


def recognises(text: str, licence: str) -> bool:
    base = base_licence(licence)
    phrases = SIGNATURES.get(base)
    squashed = squash(text)
    return (bool(phrases) and all(phrase in squashed for phrase in phrases)
            and not any(phrase in squashed for phrase in EXCLUDES.get(base, [])))


def parse_expression(expression: str) -> list[list[str]]:
    """An SPDX expression as the alternatives it offers, each a list of licences that all
    apply. Only what crates.io's crates use: OR, AND, WITH, parentheses and the old `/`."""
    tokens = re.findall(r"\(|\)|[^\s()]+", expression.replace("/", " OR "))

    def alternatives(position: int) -> tuple[list[list[str]], int]:
        # or-expression := and-expression ("OR" and-expression)*
        result, position = conjunction(position)
        while position < len(tokens) and tokens[position] == "OR":
            more, position = conjunction(position + 1)
            result = result + more
        return result, position

    def conjunction(position: int) -> tuple[list[list[str]], int]:
        result, position = atom(position)
        while position < len(tokens) and tokens[position] == "AND":
            more, position = atom(position + 1)
            result = [a + b for a in result for b in more]
        return result, position

    def atom(position: int) -> tuple[list[list[str]], int]:
        if tokens[position] == "(":
            result, position = alternatives(position + 1)
            return result, position + 1
        licence = tokens[position]
        position += 1
        if position < len(tokens) and tokens[position] == "WITH":
            licence = f"{licence} WITH {tokens[position + 1]}"
            position += 2
        return [[licence]], position

    result, _ = alternatives(0)
    return result


def choose(expression: str) -> list[str]:
    """The alternative taken: the one whose worst licence is furthest up PREFERENCE."""

    def rank(licence: str) -> int:
        return PREFERENCE.index(licence) if licence in PREFERENCE else len(PREFERENCE)

    options = parse_expression(expression)
    return min(options, key=lambda option: (max(rank(l) for l in option), len(option)))


def holders(package: dict) -> str:
    authors = [re.sub(r"\s*<[^>]*>", "", author).strip() for author in package.get("authors") or []]
    authors = [author for author in authors if author]
    return ", ".join(authors) if authors else f"the {package['name']} developers"


def comment_block(path: Path, phrase: str) -> str:
    """The comment around the last line of `path` containing `phrase`, without its markers."""
    lines = read_text(path).split("\n")
    comment = re.compile(r"^\s*(//+|/\*+|\*+/?|\*/)")
    hits = [i for i, line in enumerate(lines) if phrase in line]
    if not hits:
        raise SystemExit(f"{path}: no `{phrase}` in it any more; update VENDORED")
    start = end = hits[-1]
    while start > 0 and comment.match(lines[start - 1]):
        start -= 1
    while end + 1 < len(lines) and comment.match(lines[end + 1]):
        end += 1
    body = [comment.sub("", line, count=1) for line in lines[start:end + 1]]
    body = [line[1:] if line.startswith(" ") else line for line in body]
    return tidy("\n".join(body))


def nested_licence_files(directory: Path) -> list[Path]:
    found = []
    for root, dirs, files in os.walk(directory):
        dirs[:] = sorted(d for d in dirs if d not in NESTED_SKIP)
        if Path(root) == directory:
            continue
        for name in sorted(files):
            path = Path(root) / name
            if LICENCE_FILE.match(name) and path.suffix.lower() in NESTED_EXTENSIONS:
                found.append(path)
    return found


def crate_texts(package: dict, licences: list[str]) -> list[tuple[str, str]]:
    """(heading, text) for each licence text a crate's entry carries."""
    directory = Path(package["manifest_path"]).parent
    files = sorted(p for p in directory.iterdir() if p.is_file() and LICENCE_FILE.match(p.name))
    if package.get("license_file"):
        named = directory / package["license_file"]
        if named.is_file() and named not in files:
            files.append(named)
    texts = {path: read_text(path) for path in files}
    texts = {path: text for path, text in texts.items() if text and not is_pointer(text)}
    for extra in EXTRA_FILES.get(package["name"], []):
        texts[directory / extra] = read_text(directory / extra)

    out: list[tuple[str, str]] = []
    used: set[Path] = set()
    for licence in licences:
        matching = [path for path, text in texts.items() if recognises(text, licence)]
        if matching:
            for path in matching:
                if path not in used:
                    used.add(path)
                    out.append((path.relative_to(directory).as_posix(), texts[path]))
            continue
        # A file the crate names as its licence, or a COPYRIGHT file, says who holds it even
        # where its words are not recognised: keep it rather than guess.
        base = base_licence(licence)
        if base in TEMPLATES:
            out.append((f"{licence} (standard text; no licence file ships with the crate)",
                        TEMPLATES[base].format(holders=holders(package))))
        elif licence in STANDARD_TEXTS:
            out.append((f"{licence} (standard text; no licence file ships with the crate; "
                        f"copyright {holders(package)})",
                        read_text(TEXTS / STANDARD_TEXTS[licence])))
        else:
            raise SystemExit(f"{package['name']} {package['version']}: no {licence} text found, "
                             f"and licenses/texts/ has no standard one; add it to STANDARD_TEXTS")
    # Anything else the crate ships under a licence file name that none of the above took (a
    # COPYRIGHT file, an AUTHORS list inside a LICENSE): kept, since it may be a notice.
    for path, text in texts.items():
        if path not in used and not any(recognises(text, l) for l in PREFERENCE):
            if path.parent == directory:
                out.append((path.name, text))
    notices = sorted(p for p in directory.iterdir() if p.is_file() and NOTICE_FILE.match(p.name))
    for path in notices:
        out.append((path.name, read_text(path)))
    # What the crate vendors from elsewhere carries its own terms, whatever the crate's are.
    for path in nested_licence_files(directory):
        if path not in texts:
            text = read_text(path)
            if text and not is_pointer(text):
                out.append((path.relative_to(directory).as_posix(), text))
    for label, file, phrase, standard in VENDORED.get(package["name"], []):
        out.append((f"{label}: the notice in {file}", comment_block(directory / file, phrase)))
        if standard:
            out.append((f"{label}: {standard[:-4]} (standard text)", read_text(TEXTS / standard)))
    return out


def metadata() -> dict:
    output = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked"],
        cwd=ROOT, check=True, capture_output=True,
    ).stdout
    return json.loads(output.decode("utf-8"))


def shipped(meta: dict, roots: list[str]) -> list[dict]:
    """The third-party packages compiled into the programs built from `roots`."""
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    workspace = set(meta["workspace_members"])
    by_name = {packages[i]["name"]: i for i in workspace}
    seen: set[str] = set()
    stack = [by_name[name] for name in roots]
    while stack:
        current = stack.pop()
        if current in seen:
            continue
        package = packages[current]
        # A proc-macro runs in the compiler; neither it nor what only it uses is shipped.
        if any("proc-macro" in target["kind"] for target in package["targets"]):
            continue
        seen.add(current)
        for dep in nodes[current]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                stack.append(dep["pkg"])
    third_party = [packages[i] for i in seen if i not in workspace]
    return sorted(third_party, key=lambda p: (p["name"], [int(x) if x.isdigit() else x
                                                          for x in re.split(r"[.+-]", p["version"])]))


def render(meta: dict, spec: dict) -> str:
    crates = shipped(meta, spec["roots"])
    components = [c for c in COMPONENTS if spec["components"] in c["in"]]
    out: list[str] = []
    out += [RULE, spec["title"], RULE, ""]
    out += wrap(spec["about"], indent="") + [""]
    out += ["Generated by scripts/third_party_notices.py from Cargo.lock; do not edit by hand.", ""]

    # The engine's own notice: MIT OR Apache-2.0, listed under MIT, whose one condition is that
    # the copyright and permission notice travel with every copy, a packaged game included.
    out += [RULE, "The Ackee Engine", RULE, ""]
    out += wrap("Licensed under the MIT License or the Apache License, Version 2.0, at the "
                "recipient's option; listed here under the MIT License. Both texts are in the "
                "engine's repository, as LICENSE-MIT and LICENSE-APACHE.", indent="") + [""]
    out += [read_text(ROOT / "LICENSE-MIT"), ""]

    out += [RULE, "In the engine's own source", RULE, ""]
    for component in components:
        out += [THIN, component["name"]]
        out += wrap(f"  Where: {component['where']}", indent="    ")
        out += [f"  Licence: {component['licence']}", THIN, "",
                read_text(ROOT / component["text"]), ""]

    chosen = {(c["name"], c["version"]): choose(c.get("license") or "") for c in crates}
    out += [RULE, f"Rust crates ({len(crates)})", RULE, "",
            "Each crate, the licence it is offered under and the one this list follows. The",
            "texts are below, grouped where crates share one word for word.", ""]
    for crate in crates:
        taken = " AND ".join(chosen[(crate["name"], crate["version"])])
        out.append(f"  {crate['name']} {crate['version']}: {crate.get('license')}"
                   + ("" if taken == crate.get("license") else f" (as {taken})"))
    out.append("")

    mpl = [c for c in crates if "MPL-2.0" in chosen[(c["name"], c["version"])]]
    if mpl:
        out += ["The crates under the Mozilla Public License 2.0 are used unmodified. Their",
                "source code is available where they are published:", ""]
        out += [f"  https://crates.io/crates/{c['name']}/{c['version']}" for c in mpl]
        out.append("")

    # Crates sharing a text word for word are listed once, under it.
    groups: dict[str, dict] = {}
    for crate in crates:
        for heading, text in crate_texts(crate, chosen[(crate["name"], crate["version"])]):
            key = squash(text)
            group = groups.setdefault(key, {"text": text, "crates": [], "headings": set()})
            group["crates"].append(f"{crate['name']} {crate['version']}")
            group["headings"].add(heading)
    for group in sorted(groups.values(), key=lambda g: (g["crates"][0], g["text"])):
        out += [THIN]
        names = ", ".join(dict.fromkeys(group["crates"]))
        out += wrap(f"Used by: {names}")
        out += wrap(f"  ({'; '.join(sorted(group['headings']))})", indent="   ")
        out += [THIN, "", group["text"], ""]
    return "\n".join(out).rstrip("\n") + "\n"


def wrap(text: str, width: int = 78, indent: str = "  ") -> list[str]:
    """`text` in lines of at most `width`, keeping its own leading spaces on the first line and
    starting the others with `indent`."""
    lines, line = [], text[: len(text) - len(text.lstrip(" "))]
    for word in text.split():
        if line.strip() and len(line) + 1 + len(word) > width:
            lines.append(line)
            line = indent + word
        else:
            line = f"{line} {word}" if line.strip() else line + word
    return lines + [line]


def refused(meta: dict) -> list[str]:
    """The shipped crates whose licence, as chosen, is not one PREFERENCE allows."""
    out = []
    for spec in OUTPUTS.values():
        for crate in shipped(meta, spec["roots"]):
            taken = choose(crate.get("license") or "")
            if not taken or any(licence not in PREFERENCE for licence in taken):
                entry = f"{crate['name']} {crate['version']}: {crate.get('license') or 'no licence'}"
                if entry not in out:
                    out.append(entry)
    return out


def main() -> int:
    check = "--check" in sys.argv[1:]
    meta = metadata()
    bad = refused(meta)
    if bad:
        print("licences not on the allowlist (PREFERENCE in scripts/third_party_notices.py):",
              file=sys.stderr)
        for entry in bad:
            print(f"  {entry}", file=sys.stderr)
        return 1
    stale = []
    for name, spec in OUTPUTS.items():
        text = render(meta, spec)
        path = LICENSES / name
        current = tidy(path.read_bytes().decode("utf-8")) + "\n" if path.is_file() else None
        if check:
            if current != text:
                stale.append(path.relative_to(ROOT).as_posix())
        elif current != text:
            path.write_bytes(text.encode("utf-8"))
            print(f"wrote {path.relative_to(ROOT).as_posix()}")
    if stale:
        print("out of date: " + ", ".join(stale) + "; run scripts/third_party_notices.py",
              file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    os.chdir(ROOT)
    sys.exit(main())
