"""Writes the licence texts of every crate in the program to one file:
python3 packaging/licenses.py TARGET [TARGET...] OUTPUT"""
import json, pathlib, re, subprocess, sys

*targets, output = sys.argv[1:]
texts = pathlib.Path(__file__).parent / "license-texts"
command = ["cargo", "metadata", "--locked", "--format-version", "1"]
for target in targets:
    command += ["--filter-platform", target]
meta = json.loads(subprocess.run(command, check=True, stdout=subprocess.PIPE).stdout)
used = {node["id"] for node in meta["resolve"]["nodes"]}
out, shared = ["Retro FTP Server contains these Rust crates.\n"], {}
for package in sorted(meta["packages"], key=lambda p: (p["name"], p["version"])):
    if package["id"] not in used or package["name"] == "retro-ftp-server":
        continue
    root = pathlib.Path(package["manifest_path"]).parent
    name, spdx = f"{package['name']} {package['version']}", package["license"] or "see below"
    out.append(f"{name}: {spdx}. {package['repository'] or ''}\n")
    files = [f for f in sorted(root.rglob("*")) if f.is_file() and re.match(r"(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|OFL|UNLICENSE)([._-]|$)", f.name, re.I)]
    if not files:
        standard = next((s for s in ("Apache-2.0", "MIT", "BSL-1.0", "CC0-1.0") if s in spdx and (texts / f"{s}.txt").exists()), None)
        if standard is None:
            sys.exit(f"no licence text for {name} ({spdx})")
        files = [texts / f"{standard}.txt"]
    for f in files:
        shared.setdefault(f.read_text("utf-8", "replace").strip(), []).append(name)
for text, names in shared.items():
    out.append("\n" + "=" * 72 + "\n" + ", ".join(dict.fromkeys(names)) + "\n" + "=" * 72 + "\n\n" + text + "\n")
pathlib.Path(output).write_text("".join(out), "utf-8")
