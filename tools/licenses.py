#!/usr/bin/env python3
"""Writes the copyright notices and licenses of everything that is linked into the app, for a build that is given
to others. They come from the crates' own files in cargo's cache, for the versions in Cargo.lock.

usage: licenses.py OUT.txt TOOLCHAIN   (dev.sh package does this)"""
import json
import os
import subprocess
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TARGET = "powerpc-nintendo-cafe.json"
MPL = "Mozilla Public License 2.0: https://mozilla.org/MPL/2.0/\nUnmodified. Its source code is at {} and https://crates.io/crates/{}/{}\n"
# Crates that come without a license file.
WITHOUT = {"qrcodegen": "The MIT License (MIT)\nCopyright (c) Project Nayuki. https://www.nayuki.io/page/qr-code-generator-library\n"}
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit
persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
"""


def linked():
    meta = json.loads(subprocess.run(
        ["rustup", "run", sys.argv[2], "cargo", "metadata", "--locked", "--filter-platform", TARGET, "--format-version", "1"],
        cwd=f"{ROOT}/wiicube", stdout=subprocess.PIPE, check=True).stdout)
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    seen, todo = set(), [meta["resolve"]["root"]]
    while todo:
        at = todo.pop()
        if at not in seen:
            seen.add(at)
            todo += [d["pkg"] for d in nodes[at]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    return sorted((packages[i] for i in seen if packages[i]["source"]), key=lambda p: (p["name"], p["version"]))


def texts(p):
    if p["license"] == "MPL-2.0":
        return [MPL.format(p["repository"], p["name"], p["version"])]
    folder = os.path.dirname(p["manifest_path"])
    files = sorted(f for f in os.listdir(folder) if f.upper().startswith(("LICEN", "COPYING", "NOTICE", "COPYRIGHT")))
    # Where there is a choice, MIT is the one taken.
    mit = [f for f in files if "MIT" in f.upper()]
    if mit and "AND" not in p["license"]:
        files = mit
    if files:
        return [open(os.path.join(folder, f), encoding="utf-8", errors="replace").read().strip() + "\n" for f in files]
    assert p["name"] in WITHOUT, f"{p['name']} has no license file: look up its notice"
    return [WITHOUT[p["name"]] + "\n" + MIT]


groups = {}
for p in linked():
    for text in texts(p):
        groups.setdefault(text, []).append(f"{p['name']} {p['version']} ({p['license']})")
with open(sys.argv[1], "w", encoding="utf-8") as out:
    out.write("WiiCube is made with the software below. Each part is under its own license.\n")
    rule = "\n" + "=" * 100 + "\n"
    out.write(rule + "WiiCube\n\n" + open(f"{ROOT}/LICENSE", encoding="utf-8").read())
    out.write(rule + "Horizon (https://playhorizon.dev), changed for the Wii U\n\n")
    out.write(open(f"{ROOT}/vendor/horizon/LICENSE", encoding="utf-8").read())
    out.write(rule + "The Rust standard library, with the unwinding crate (its author: Gary Guo). Copyright (c) The Rust\n"
              "Project Contributors. MIT OR Apache-2.0: https://github.com/rust-lang/rust/blob/main/COPYRIGHT\n\n" + MIT)
    out.write(rule + "fdlibm, in Rust (in Horizon). Copyright (C) 1993, 2004 by Sun Microsystems, Inc. All rights reserved.\n\n"
              "Permission to use, copy, modify, and distribute this software is freely granted, provided that this\n"
              "notice is preserved.\n")
    for text, names in groups.items():
        out.write(rule + "\n".join(names) + "\n\n" + text)
print(f"{sum(map(len, groups.values()))} notices in {sys.argv[1]}")
