# Rich blocks

Use one JSON object per fence. All six blocks accept an optional `title`,
`subtitle` and `caption`. If you include a title, state the finding.

## Images

Use a project-relative path, an absolute path, a `file://` URI or an HTTP(S)
URL for `src`. Forge reads paths on its own machine and can resolve Windows
paths under WSL. Save local images before finishing the reply. Forge copies
files up to 32 MiB each when the reply finishes.

Use the original image format. The Editor reads PNG, JPEG, WebP, GIF, BMP,
TIFF, ICO, AVIF, HEIC and SVG. Limits are 128 MiB, 65,535 px per side and
128 megapixels. Optional `width` and `height` reserve space while a single
image or comparison loads.

### image-compare

Capture the same content, viewport and theme for both images. Supply both
`before` and `after` as objects. Each requires a `src` path or URL and accepts
an optional `label`. The default `mode` is `slider`. Other modes are
`side-by-side`, `toggle` and `blend`.

```artisan-image-compare
{
  "before": { "src": "docs/assets/before.png", "label": "Before" },
  "after": { "src": "docs/assets/after.png", "label": "After" }
}
```

### image

Use `src` and descriptive `alt` text for a single image.

```artisan-image
{ "src": "docs/assets/after.png", "alt": "The settings page after the fix" }
```

For a gallery, use `images` with up to 16 paths or objects. Each object
requires `src` and can include `alt` and `caption`.

```artisan-image
{ "images": ["docs/assets/front.png", "docs/assets/side.png", "docs/assets/back.png"] }
```

## Code and findings

### code-ref

Use a project-relative `ref` with an optional line or range. The path opens
the file. An optional `excerpt` starts at the first referenced line. Use
`note` to explain why the passage matters.

```artisan-code-ref
{ "ref": "src/cache.rs:42-43", "excerpt": "let entry = cache.get(key)?;\nentry.value()", "note": "A cache miss returns early." }
```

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

### compare

List `options` and give each row a `criterion` and one value per option in
the same order. If you include `recommended`, use an exact option name.

```artisan-compare
{
  "options": ["PNG", "JPEG"],
  "recommended": "PNG",
  "rows": [
    { "criterion": "Compression", "values": ["Lossless", "Lossy"] },
    { "criterion": "Transparency", "values": ["Supported", "Unsupported"] }
  ]
}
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
