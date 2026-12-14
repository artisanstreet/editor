# Bundled native fonts

Settings → General → Fonts selects a pair of typefaces for the interface and code. Spline is the default. Artisan Neo uses the two variable fonts below. System uses the platform fonts. The Editor registers the bundled families before opening its first window.

## Artisan Neo and Artisan Neo Mono

Both upright typefaces were drawn for Artisan Street and are distributed under the [repository license](../../../LICENSE.md). The Glyphs 3 sources and build tools live in the private [artisanstreet/font repository](https://github.com/artisanstreet/font/tree/0d598eee45d62ff1c86d8f79331b357aaf74d8fb). Each includes six masters, spacing, anchors and OpenType features. Only the TrueType files are embedded. The WOFF2 files carry the same outlines for the web.

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| `src/artisan-neo.glyphs` | 9308718 | `c5259e1de0879229ed4966b895655254468cf0174d2731675b7ea2415ddcb219` |
| `artisan-neo-variable.ttf` | 887964 | `1ccfcb7107da6faa780570add56c8c2725d5a674de7c0a64fae45a7111ad2050` |
| `artisan-neo-variable.woff2` | 282884 | `be3a40d246ea0af986bcbc64c2bc3af019412dd1de7af6a6f733ed4a60cf25ff` |
| `src/artisan-neo-mono.glyphs` | 8892005 | `ac6536052b4611195bab28881a740f05c1782e3420912512a52a3c69b9dec33f` |
| `artisan-neo-mono-variable.ttf` | 754800 | `6426ec3ba97ba91a9a82f7bcc7abfe71b435b27fcf0a6327e89bee1cdf516024` |
| `artisan-neo-mono-variable.woff2` | 262748 | `4ca1c5a5e81fdff574bd12b247668d3c7dd58d7e68a7c888518a9b5dba065707` |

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

Version 1.001 keeps overhanging accents in separate kerning groups. Neo and Mono use square dots and level stroke endings. At 10–26 pixels per em, the TrueType instructions align horizontal edges with pixel rows and keep at least one pixel between the dot and stem of i and j. Horizontal advances are unchanged.

Use Python 3.11 in an isolated environment at [the source revision](https://github.com/artisanstreet/font/tree/0d598eee45d62ff1c86d8f79331b357aaf74d8fb). From the root of that repository, run

```sh
python -m pip install -r requirements.txt
python -m src.build build
python -m unittest discover -s tests
```

The build writes both pairs of files to `build/`. It compacts the Neo kerning tables, sets Mono’s fixed-width metadata and applies the same grid fitting to both formats. Both named optical presets read `Display`. Mono uses `48` in combined `STAT` labels to keep the longest style names within 31 characters.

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
