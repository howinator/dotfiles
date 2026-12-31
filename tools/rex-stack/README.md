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
RexStack-Regular for every digit pair. To undo the install, remove
the copy you added from your user Fonts folder. The session index checks for the
separator glyphs in `~/Library/Fonts/RexStack.ttf` on its first numbered
badge. Restart the index after installing or removing the font. The
project lead handles this step during a shared Rex preview.

Labels are shared across clients. Install the font on each viewing Mac
before enabling it on the index host. Clients without it may show boxes.
Leader+W converts the characters to text, but copying a raw label or
using a screen reader may still expose private-use characters.

## Layout and search

The upper row holds the PR number and the lower row holds the ticket
number. Both rows align right. When only one number is present, the
preview moves the index separator dot into the empty row. When both
numbers are present or both are absent, the dot stays beside the index.
When both are missing, the stack takes no space. The work status
always uses a separate standard emoji, independent of the font.

Each column uses U+10F000 plus 11 times the top digit plus the bottom
digit. A value of 10 represents a blank. The preview checks all 120
combinations, excluding the unused pair of two blanks. The four zero-width
separators U+10F100 through U+10F103 select the bottom or top row and
odd or even digit count. They follow the middle digit for odd lengths
and sit between the two central digits for even lengths.

Leader+W expands the numbers into searchable text such as `#108 / 427`,
`#108` or `Ticket 427`. The emoji passes through unchanged.
