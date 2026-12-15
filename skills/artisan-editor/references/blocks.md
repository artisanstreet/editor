# Rich blocks

Use one JSON object per fence. If a `title` helps, state the finding.
For stats, heatmaps and treemaps, put units in the data. Omit subtitles,
captions and prose that repeats what the numbers already show.

## Markdown media

Use ordinary Markdown links for images, animated GIFs, audio and video.
You can also use Markdown image syntax. For a gallery, place related pictures together.
A single line, separate paragraphs and simple bullet lists all work.
Artisan groups up to 16 pictures at a time in source order. Put text
between pictures to start a separate group.

```markdown
[Front](shots/front.png) [Side](shots/side.png)

![Top](shots/top.png)

[Listen](out/clip.wav)

[Watch](out/demo.mp4)
```

Use a project-relative path, an absolute path, a `file://` URI or an HTTP(S)
URL. Keep audio and video files inside the project. Desktop video playback
requires FFmpeg. Forge reads paths on its own machine and can resolve Windows
paths under WSL. Save local files before finishing the reply. Forge saves a
snapshot of each accessible file when the reply finishes. Large files travel
in parts.

Use the original image format. The Editor reads PNG, JPEG, WebP, GIF, BMP,
TIFF, ICO, AVIF, HEIC and SVG. The raster decoder checks pixel dimensions
before expanding an image. Animated previews decode frames as they play.

## Image comparison

### image-compare

Capture the same content, viewport and theme for both images. Supply both
`before` and `after` as objects. Each requires a `src` path or URL and accepts
an optional `label`. Optional `width` and `height` reserve space while the
images load. Click the comparison to open it fullscreen. Use the wheel to
zoom both images around the pointer. Drag either image to pan while zoomed,
or drag the divider to change the split.

```artisan-image-compare
{
  "before": { "src": "docs/assets/before.png", "label": "Before" },
  "after": { "src": "docs/assets/after.png", "label": "After" }
}
```

## Findings

### stats

Give each entry in `tiles` a `label` and a `value`. Optional fields include
`delta`, `trend` (up, down or flat), `good` (up or down), `sparkline` (a list
of numbers) and `hint`.

```artisan-stats
{
  "tiles": [
    { "label": "Median load time", "value": "82 ms", "delta": "-18%", "trend": "down", "good": "down" },
    { "label": "Requests", "value": 1200 }
  ]
}
```

### heatmap

Use a rectangular matrix with column labels in `x` and row labels in `y`.
Use `null` for missing data and `"scale":"diverging"` for changes around zero.

```artisan-heatmap
{"title":"Wait time","unit":"ms","x":["Mon","Tue","Wed"],"y":["Open","Save"],"values":[[8,12,9],[3,null,6]]}
```

### hierarchy

Use a treemap for parts of a whole. Give each leaf a nonnegative `value`.
Branch totals come from their `children`. Use a Markdown table to compare options.

```artisan-hierarchy
{"title":"Source files","name":"Repository","unit":"files","children":[{"name":"Editor","children":[{"name":"UI","value":42},{"name":"Core","value":28}]},{"name":"Server","value":30}]}
```

### callout

Supply a `body` and choose a `kind` from `note` (default), `tip`, `warning`,
`risk`, `decision` or `assumption`. Set `collapsed` to true to start closed.

```artisan-callout
{ "kind": "warning", "title": "Breaking change", "body": "The CLI now rejects empty labels." }
```

## Inline colours

Write colour values directly in prose, tables or code. A standalone value
like `#7c5cff` appears as a swatch. Name the colour beside it or include the
value in a longer snippet like `color: #7c5cff` to keep the text visible.
Right-click a swatch to copy the colour in another format.
