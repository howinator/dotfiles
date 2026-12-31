# Stacked Rex tab labels

This macOS experiment renders example tab labels in Core Text at 13 and
17 points. It registers a font for the preview process only. It leaves
Rex, installed fonts and project data alone. All identifiers are examples.

Run from the repository root with Swift and uv available.

```sh
cd tools/rex-stack
uv run --no-project --with fonttools==4.69.1 python build.py
swift preview.swift
open RexStack.png
```

The preview prints the font chosen by automatic fallback, then explicitly
selects Rex Stack for the badges. On the test Mac the default system font
fell back to LastResort, which displays missing characters. Rex would need
a way to select the font or a verified fallback before using these labels.
A production version would also need readable text for search, copying,
screen readers and clients without the font.

The first three examples put PRs 108, 97 and 1192 over tickets 427, 1042
and 52, with one work status alongside. The remaining examples put the
work status directly under the PR. The status is supplied by the caller.
The preview does not fetch tickets or decide which status takes priority.

The font pairs digits in a single column using U+10F000 plus 11 times
the top digit plus the bottom digit. A value of 10 pads either row on
the left. The next 70 characters draw a centered status without adding
width. Each group of seven covers one PR length from one to ten digits
in the order 🟢 🟡 ⚪ 🔴 🟣 ❓ 👀. These are original miniature symbols.
The preview checks the metrics for all 190 characters.
