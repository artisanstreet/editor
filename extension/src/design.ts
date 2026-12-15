import { Record } from "effect";
import tokens from "../../crates/editor-ui/src/ui/carved/tokens.json" with { type: "json" };

const color = ([l, c, h, a]: ReadonlyArray<number>) => `oklch(${l} ${c} ${h} / ${a})`;

const declarations = [
  ...Record.toEntries(tokens.colors).map(([name, pair]) => `--${name}: light-dark(${pair.map(color).join(", ")});`),
  ...Record.toEntries(tokens.pixels).map(([name, value]) => `--${name}: ${value}px;`),
  ...Record.toEntries(tokens.text).map(([name, [size, line, weight]]) =>
    `--${name}: ${weight} ${size}px/${line}px var(--sans);`
  ),
  ...Record.toEntries(tokens.shadows).map(([name, layers]) => {
    const shadows = layers.map(([dy, blur, spread, light, dark]) => {
      const tint = (alpha: number | undefined) => `oklch(from var(--tint) l c h / ${alpha})`;
      return `${name === "inset" ? "inset " : ""}0 ${dy}px ${blur}px ${spread}px light-dark(${tint(light)}, ${tint(dark)})`;
    });
    return `--${name}: ${shadows.join(", ")};`;
  }),
  `--horizon: ${tokens.horizon.map(([at, r, g, b]) => `rgb(${r} ${g} ${b}) calc(${at} * 100%)`).join(", ")};`,
];

export const carved = `.artisan { ${declarations.join("\n")} }`;
