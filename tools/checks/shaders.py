#!/usr/bin/env python3
"""Build the repo's shader checker incrementally and forward its CLI arguments."""
import os
import shutil
import subprocess
import sys
from pathlib import Path


def main():
    root = Path(__file__).resolve().parents[2]
    tool = root / "notes/crew/tester-tools/shadercheck2"
    target = Path(os.environ.get("CARGO_TARGET_DIR", root / "target")).resolve()
    # The utility has its own workspace. Start with the engine's pinned dependencies.
    if not (tool / "Cargo.lock").exists():
        shutil.copyfile(root / "Cargo.lock", tool / "Cargo.lock")
    subprocess.run(["cargo", "build", "--manifest-path", str(tool / "Cargo.toml"),
                    "--target-dir", str(target)], cwd=root, check=True)
    checker = target / "debug" / ("shadercheck2.exe" if os.name == "nt" else "shadercheck2")
    return subprocess.call([str(checker), str(root), *sys.argv[1:]])


if __name__ == "__main__":
    sys.exit(main())
