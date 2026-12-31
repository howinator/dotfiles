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

## Test automatic font fallback

Process-only registration let the preview select Rex Stack explicitly,
but the default system font used LastResort for these characters. After
installing the font for the current macOS user, both Core Text and the Rex
sidebar picked it up automatically on the test Mac.

To try that path, run the following in the same directory. The copy
skips existing files. Allow a few seconds for macOS to index the font.

```sh
cp -n RexStack.ttf ~/Library/Fonts/
swift preview.swift --installed
```

This mode uses the system font and checks that Core Text selects
RexStack-Regular for every badge character. To undo the install, remove
the copy you added from your user Fonts folder. The experiment leaves
automatic tab naming unchanged. Production use would need readable text
for search, copying, screen readers and clients without the font.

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

Leader+W expands these badges into searchable text such as `#108 / 427`
or `#108 🟢`. Either number matches in fzf. The font right-aligns each
row independently, so PR 97 over ticket 1042 occupies four columns.
