"""Collect the license texts shipped by the locked Rust workspace dependencies."""
import json
from pathlib import Path
import subprocess
import sys

host = next(line.split(": ", 1)[1] for line in
            subprocess.check_output(["rustc", "-vV"], text=True).splitlines()
            if line.startswith("host: "))
metadata = json.loads(subprocess.check_output([
    "cargo", "metadata", "--format-version", "1", "--locked", "--offline",
    "--filter-platform", host,
]))
sections = [Path("LICENSE").read_text()]
for package in sorted(metadata["packages"], key=lambda row: (row["name"], row["version"])):
    if not package["source"]:
        continue
    directory = Path(package["manifest_path"]).parent
    texts = [p for p in sorted(directory.iterdir()) if p.is_file() and
             p.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE"))]
    if not texts:
        raise SystemExit(f"Missing license text for {package['name']}")
    sections.append(f"{package['name']} {package['version']} ({package['license']})")
    sections.extend(p.read_text() for p in texts)
Path(sys.argv[1]).write_text("\n\n".join(sections))
