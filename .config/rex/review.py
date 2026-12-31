"""Compatibility for earlier dotfiles invocations. New callers use rex-tools."""
if __name__ == "__main__":
    import os
    from pathlib import Path
    import sys

    launcher = str(Path(__file__).resolve().with_name("rex-tools"))
    os.execv(launcher, [launcher, "review", *sys.argv[1:]])
else:
    # The independent RexDrop package copies this module for its import API.
    from agents import composer, inspect_target, target_args
