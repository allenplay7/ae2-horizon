"""Create the runnable example outside the AE2 package source paths."""
import argparse
from pathlib import Path
import sys
import shutil

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("destination", nargs="?", type=Path)
parser.add_argument("--example", choices=["ae2_lab", "ae2_chemicals"], default="ae2_lab")
args = parser.parse_args()
template = root / "examples" / args.example
destination = args.destination.resolve() if args.destination else root / "target" / args.example
if destination.is_relative_to(root) and not destination.is_relative_to(root / "target"):
    sys.exit("Choose a sibling directory or a directory inside target")
destination.mkdir(parents=True, exist_ok=False)
for source in template.rglob("*"):
    if not source.is_file():
        continue
    out = destination / source.relative_to(template)
    out.parent.mkdir(parents=True, exist_ok=True)
    if out.suffix == ".in":
        text = source.read_text(encoding="utf-8")
        if out.name == "Cargo.toml.in":
            text = text.replace("../..", root.as_posix())
        out.with_suffix("").write_text(text, encoding="utf-8")
    else:
        shutil.copyfile(source, out)
shutil.copyfile(root / "Cargo.lock", destination / "Cargo.lock")
print(destination)
