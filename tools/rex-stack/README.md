# Stacked Rex tab labels

Rex Stack 1.5 uses rounded digits with the same fixed column width as 1.4.
The macOS preview renders example tab labels in Core Text at 13 and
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

If you already have version 1.4, the copy above skips it. To upgrade,
back up the old `RexStack.ttf` outside the Fonts directory, then copy
the newly built file into its place on each viewing Mac. Run
`swift preview.swift --installed` again to verify the rounded version.

This mode uses the system font and checks that Core Text selects
RexStack-Regular for every digit pair and separator. Installing the
font alone leaves shared tab labels in the default `(123)` format.

## Enable stacked tab labels

All clients see the same label. Devices without Rex Stack may show boxes
in place of the numbers. Keep the default if any viewing client cannot
use the font. Leader+W converts the characters to text, but copying a raw
label or using a screen reader may still expose private-use characters.

After verifying the font on every viewing client, opt in on the index
host. This affects every project on that host.

```sh
rex-tools settings --init
${EDITOR:-vi} ~/.config/rex-local/settings.json
rex-tools settings
```

Set the top-level `"stacked_numbers": true` and check
`effective_stacked_numbers` in the output. Set it to `false` before removing
the font. [Settings migration](../../README.md#repository-settings) preserves
both old opt-in choices.

The next full status refresh for each project applies the change. Restart
the session index to refresh all projects immediately. During a shared
Rex preview, only the lead changes live settings or restarts the index.
A missing setting or a font without separator glyphs keeps labels plain.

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
