import { Either, Option } from "effect";
import { describe, expect, test } from "vitest";
import { decode_tree, normalise } from "../../src/snapshot/ax-node.ts";
import { ChildFrame, FrameTree, build_outline } from "../../src/snapshot/outline.ts";
import { empty_refs, lookup } from "../../src/snapshot/refs.ts";

type Raw = {
  id: string;
  role: string;
  name?: string;
  value?: string;
  ignored?: boolean;
  backend?: number;
  properties?: Record<string, unknown>;
  children?: ReadonlyArray<Raw>;
};

const flatten = (raw: Raw, parent?: string): ReadonlyArray<unknown> => [
  {
    nodeId: raw.id,
    ignored: raw.ignored ?? false,
    role: { type: "role", value: raw.role },
    ...(raw.name === undefined ? {} : { name: { type: "computedString", value: raw.name } }),
    ...(raw.value === undefined ? {} : { value: { type: "string", value: raw.value } }),
    properties: Object.entries(raw.properties ?? {}).map(([name, value]) => ({ name, value: { type: "value", value } })),
    childIds: (raw.children ?? []).map((child) => child.id),
    ...(parent === undefined ? {} : { parentId: parent }),
    ...(raw.backend === undefined ? {} : { backendDOMNodeId: raw.backend }),
  },
  ...(raw.children ?? []).flatMap((child) => flatten(child, raw.id)),
];

const tree = (root: Raw, frames: ReadonlyArray<ChildFrame> = []) =>
  new FrameTree({
    nodes: Either.getOrThrow(decode_tree({ nodes: flatten(root) })).nodes.map(normalise),
    frames,
  });

const text = (id: string, name: string): Raw => ({ id, role: "StaticText", name, children: [{ id: `${id}i`, role: "InlineTextBox", name }] });

const hacker_news: Raw = {
  id: "1",
  role: "RootWebArea",
  name: "Hacker News",
  children: [
    {
      id: "2",
      role: "generic",
      children: [
        { id: "3", role: "heading", name: "Hacker News", properties: { level: 1 }, children: [text("4", "Hacker News")] },
        {
          id: "5",
          role: "navigation",
          name: "",
          children: [
            { id: "6", role: "link", name: "new", backend: 60, children: [text("7", "new")] },
            { id: "8", role: "generic", ignored: true, children: [{ id: "9", role: "link", name: "past", backend: 90 }] },
          ],
        },
        { id: "10", role: "paragraph", children: [text("11", "Hello"), { id: "12", role: "generic", children: [text("13", "  world ")] }] },
        {
          id: "14",
          role: "checkbox",
          name: "Remember me",
          backend: 140,
          properties: { checked: "true", disabled: true, focusable: true },
        },
        { id: "15", role: "textbox", name: "Search", value: "cats", backend: 150, properties: { expanded: false } },
        { id: "16", role: "button", name: "Menu", backend: 160, properties: { expanded: false, pressed: "mixed" } },
        { id: "17", role: "LineBreak", name: "\n" },
      ],
    },
  ],
};

describe("snapshot outline", () => {
  test("flattens unnamed containers, joins text and marks interactive nodes with refs", () => {
    const outline = build_outline(tree(hacker_news), 400, empty_refs);
    expect(outline.outline).toBe(
      [
        '- heading "Hacker News" [level=1]',
        "- navigation",
        '  - link "new" [ref=e1]',
        '  - link "past" [ref=e2]',
        '- paragraph "Hello world"',
        '- checkbox "Remember me" [checked] [disabled] [ref=e3]',
        '- textbox "Search" [expanded=false] [value="cats"] [ref=e4]',
        '- button "Menu" [expanded=false] [pressed=mixed] [ref=e5]',
      ].join("\n"),
    );
    expect(outline.truncated).toBe(false);
    expect(lookup(outline.refs, "e1")).toEqual(Either.right(60));
    expect(lookup(outline.refs, "e4")).toEqual(Either.right(150));
  });

  test("truncates at max_items and only issues refs for listed lines", () => {
    const outline = build_outline(tree(hacker_news), 3, empty_refs);
    expect(outline.outline.split("\n")).toHaveLength(3);
    expect(outline.truncated).toBe(true);
    expect(Either.isRight(lookup(outline.refs, "e1"))).toBe(true);
    expect(Option.map(Either.getLeft(lookup(outline.refs, "e3")), (error) => error.kind)).toEqual(Option.some("no_ref"));
  });

  test("a new snapshot keeps refs of surviving elements and makes vanished ones stale", () => {
    const first = build_outline(tree(hacker_news), 400, empty_refs);
    const without_new: Raw = {
      ...hacker_news,
      children: [{ id: "2", role: "generic", children: [{ id: "9", role: "link", name: "past", backend: 90 }, { id: "20", role: "button", name: "More", backend: 200 }] }],
    };
    const second = build_outline(tree(without_new), 400, first.refs);
    expect(second.outline).toBe(['- link "past" [ref=e2]', '- button "More" [ref=e6]'].join("\n"));
    expect(Option.map(Either.getLeft(lookup(second.refs, "e1")), (error) => error.kind)).toEqual(Option.some("stale_ref"));
    expect(Option.map(Either.getLeft(lookup(second.refs, "e99")), (error) => error.kind)).toEqual(Option.some("no_ref"));
    expect(Option.map(Either.getLeft(lookup(second.refs, "past")), (error) => error.kind)).toEqual(Option.some("no_ref"));
  });

  test("same-process child frames appear under their iframe", () => {
    const child: Raw = {
      id: "c1",
      role: "RootWebArea",
      name: "Pay",
      children: [{ id: "c2", role: "button", name: "Pay now", backend: 900 }],
    };
    const root: Raw = {
      id: "1",
      role: "RootWebArea",
      children: [
        { id: "2", role: "Iframe", name: "checkout", backend: 50 },
        { id: "3", role: "link", name: "Help", backend: 51 },
      ],
    };
    const outline = build_outline(tree(root, [new ChildFrame({ owner: 50, tree: tree(child) })]), 400, empty_refs);
    expect(outline.outline).toBe(['- Iframe "checkout"', '  - button "Pay now" [ref=e1]', '- link "Help" [ref=e2]'].join("\n"));
    expect(lookup(outline.refs, "e1")).toEqual(Either.right(900));
  });
});
