"""Compatibility for earlier dotfiles invocations. New callers use rex-tools."""
if __name__ == "__main__":
    import os
    from pathlib import Path
    import sys

    launcher = str(Path(__file__).resolve().with_name("rex-tools"))
    os.execv(launcher, [launcher, "supervisor", *sys.argv[1:]])
