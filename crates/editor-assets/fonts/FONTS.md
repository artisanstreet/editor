# Bundled native fonts

Settings → General → Fonts selects a pair of typefaces for the interface and code. Spline is the default. Artisan Neo uses the two variable fonts below. System uses the platform fonts. The Editor registers the bundled families before opening its first window.

## Artisan Neo and Artisan Neo Mono

Both upright typefaces were drawn for Artisan Street and are distributed under the [repository license](../../../LICENSE.md). The Glyphs 3 sources live in the private [artisanstreet/font](https://github.com/artisanstreet/font) repository under `src/`. Each includes six masters, spacing, anchors and OpenType features. Only the TrueType files are embedded. The WOFF2 files carry the same outlines for the web.

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| `src/artisan-neo.glyphs` | 9231598 | `6a2b174419ca3f488ab72fde2b2764c2c44e875e1edc3afdc01c2aff213fe643` |
| `artisan-neo-variable.ttf` | 869112 | `35b940414bae0c768d45b77cc40071145493f2efaaa62792a500bf289e44840d` |
| `artisan-neo-variable.woff2` | 276860 | `f2a7500458de9279358cf3f6a5a1e3ed47097c88301eba8399071d91e9823a51` |
| `src/artisan-neo-mono.glyphs` | 8969379 | `e7fbe7b56fcb7f1e1a70b8f7eaba731c81ac011b9b4cf3576ff15121dcb32d3a` |
| `artisan-neo-mono-variable.ttf` | 741976 | `89e8f0e93faa6735406342603b4325caf15fdc361cfee8645b583d75d5ee5c72` |
| `artisan-neo-mono-variable.woff2` | 258640 | `9aaa3a8de8f47806b9b23dabdb6af4da0d27989604147a7a0ed36a9b5f9ec3a8` |

| Axis | Range | Default |
| --- | --- | --- |
| Weight (`wght`) | 250–800 | 400 |
| Optical size (`opsz`) | 14–48 pt | 14 pt |

The text masters have a taller x-height and more open counters. Display masters have thinner horizontal strokes. Aqua selects the weight and optical size during shaping. Use normal tracking in both families. Mono keeps a 600-unit cell at every weight and optical size. Combining marks and invisible formatting characters have zero advance.

Each family maps 3,072 code points. These include extended Latin, Greek, Cyrillic, mathematical notation, arrows, technical symbols, box drawing, block elements, Braille and twelve private-use Powerline symbols. Other characters can still require fallback.

| Feature | Artisan Neo | Artisan Neo Mono |
| --- | --- | --- |
| Standard text ligatures | `liga` by default | `dlig` |
| 80 code sequences | `dlig` | `calt` by default |
| Single-storey a and accented forms | `ss03` | `ss03` |
| Straight I and l | `ss01` | `ss01` |
| Numerals | Proportional, `tnum` for counters | Fixed width |
| Zero | Plain, `zero` for slashed | Dotted, `ss02` for plain or `zero` for slashed |

Both faces support `frac`, `numr`, `dnom`, `sups` and `subs`. Operator substitutions preserve each input position for selection and caret movement.

### Reproducing the files

Version 1.000 uses fontmake 3.12.2, glyphsLib 6.17.2, ufo2ft 3.11.0, fontTools 4.69.1 and Brotli 1.2.1. From the root of artisanstreet/font, run the following commands with those packages installed.

```sh
export SOURCE_DATE_EPOCH=1797120000
for face in artisan-neo artisan-neo-mono
do
    fontmake -g "src/$face.glyphs" -o variable --flatten-components --output-path "$face-variable.ttf"
done
```

Use fontTools to compact the kerning tables in Neo, declare the fixed cell in Mono and enable smart dropout control in both fonts. Both named optical presets read `Display`. Mono uses `48` in combined `STAT` labels to keep the longest style names within 31 characters.

```python
from fontTools.otlLib.optimize.gpos import compact
from fontTools.ttLib import TTFont, newTable
from fontTools.ttLib.tables.ttProgram import Program

for face in ("artisan-neo", "artisan-neo-mono"):
    path = f"{face}-variable.ttf"
    font = TTFont(path, recalcTimestamp=False)
    font["prep"] = newTable("prep")
    font["prep"].program = Program()
    font["prep"].program.fromBytecode(bytes.fromhex("b8 01 ff 85 b0 04 8d"))
    font["maxp"].maxStackElements = max(1, font["maxp"].maxStackElements)
    if face == "artisan-neo-mono":
        font["post"].isFixedPitch = 1
        font["OS/2"].panose.bProportion = 9
        font["OS/2"].xAvgCharWidth = 600
        display = next(axis for axis in font["STAT"].table.AxisValueArray.AxisValue
                       if axis.AxisIndex == 1 and axis.Value == 48)
        display.ValueNameID = font["name"].addName("48", platforms=((3, 1, 0x409),))
    else:
        compact(font, 5)
    font.save(path)
    font.flavor = "woff2"
    font.save(f"{face}-variable.woff2")
```

## Spline Sans

Spline Sans and Spline Sans Mono are licensed under SIL OFL 1.1.

| File | Family | Bytes | SHA-256 |
| --- | --- | --- | --- |
| `spline-sans-variable.ttf` | Spline Sans | 146896 | `65250939de0ab412d2b2349c9cb85304a5919fc3c5d4e74713a2d8a1f45f2947` |
| `spline-sans-mono-variable.ttf` | Spline Sans Mono | 118744 | `e20c1df32aa2f886e828cfcc81ca5c405d3f3b160990f6b892923e2e449bf525` |

Sources:
[Spline Sans](https://github.com/google/fonts/tree/main/ofl/splinesans),
[Spline Sans Mono](https://github.com/google/fonts/tree/main/ofl/splinesansmono).
Retrieved 2026-09-05.
Corresponding OFL files are in `../licenses/`. Internal family names and fvar axes verified with fontTools 4.63.0.

### Static weight instances

The Editor embeds static Spline instances through `editor_assets::fonts::FACES`. The two variable Spline sources stay in this folder as provenance inputs.

The static instances are 300, 400, 500, 600 and 700 for each Spline family, plus the conversation-prose instances at 410 (body) and 630 (headings) for Spline Sans. Generated with fontTools 4.63.0 `instantiateVariableFont(font, {"wght": weight}, inplace=True)`, with typographic family/style names and OS/2/head style-linking metadata set for each weight. The 410 face mirrors the 400 naming (`Spline Sans` / `Regular`, OS/2 410, REGULAR and USE_TYPO_METRICS bits); the 630 face mirrors the 600 naming (`Spline Sans SemiBold` / `SemiBold`, OS/2 630, REGULAR bit cleared with USE_TYPO_METRICS kept). Outlines come directly from the original variation; no synthetic emboldening is used, and no 400/600 binary was relabeled: the 410/630 outlines hash differently from both neighbors.

| Static face | Weight | SHA-256 |
| --- | --- | --- |
| `spline-sans-300.ttf` | 300 | `3b6377266131248fa2f8b214c923d2053cdb308178e5b7159e613fbc0c6a24aa` |
| `spline-sans-400.ttf` | 400 | `7c30a74af85845ce794310814decc5ea533b9406afa5700ef13f3dd6824736f1` |
| `spline-sans-410.ttf` | 410 | `bb677b9bd6838888f3ca5729314815cbbe839c445e319383a5f32a150aa4c797` |
| `spline-sans-500.ttf` | 500 | `b9f3a3d544488b6cd0ffd91f9164cd3ea11579c5a17a02f2e0f1b4e2e040a491` |
| `spline-sans-600.ttf` | 600 | `6afafe275c3e0cba09386864e9b2a57da34306d72579c515a8e0e1fe4394c7d4` |
| `spline-sans-630.ttf` | 630 | `6be991ad420e182d84d0f2d8f67fe9e4eb09aa0e232edd4eb11eff91069b20899` |
| `spline-sans-700.ttf` | 700 | `dd077a732dcf04b0e02716e909089fb6f926afc0011d45bc4471ff439d2070eb` |
| `spline-sans-mono-300.ttf` | 300 | `4281c585363931c0b54bafe8ab5aff1facb8659c4f0a9b67656ad97060e16acd` |
| `spline-sans-mono-400.ttf` | 400 | `79de613980c1a21cc8ec3a82b1109fbbeaae103e90f3c1cdd48fb249fef0b707` |
| `spline-sans-mono-500.ttf` | 500 | `1c813d8df03beed3811e58dc1389da580e9fa8e81074a346a677ee9f33e28368` |
| `spline-sans-mono-600.ttf` | 600 | `8e193b99f84c2e2d106840fd794f1764c846894d3fb65b194f6f621153473984` |
| `spline-sans-mono-700.ttf` | 700 | `74189c4811dbf9abd88f2ad83950d7afcc9d230e7ecc092d36097efffa67090c` |

## Sigurd wordmark

`sigurd-400.ttf` is the static weight-400 instance of the dashboard's Sigurd
Variable web font that draws the sidebar wordmark. Size: 103876 bytes.
SHA-256: `3bd4098eb6fe40f576fd653683bc43fe8ad8fc70ab14a2ad1970ea64e6c288ed`.
It is embedded in every Editor build. See `../licenses/sigurd-NOTES.md` for
its provenance and licensing status, which is unconfirmed.
