import { Array, Data, HashMap, HashSet, Match, Option, pipe } from "effect";
import { AxNode, AxState } from "./ax-node.ts";
import { RefState, assign, begin_snapshot } from "./refs.ts";

export class FrameTree extends Data.Class<{
  readonly nodes: ReadonlyArray<AxNode>;
  readonly frames: ReadonlyArray<ChildFrame>;
}> {}

export class ChildFrame extends Data.Class<{
  readonly owner: number;
  readonly tree: FrameTree;
}> {}

interface ElementItem {
  readonly role: string;
  readonly name: string;
  readonly value: Option.Option<string>;
  readonly states: ReadonlyArray<AxState>;
  readonly backend: Option.Option<number>;
  readonly children: ReadonlyArray<Item>;
}

type Item = Data.TaggedEnum<{
  Text: { readonly text: string };
  Element: ElementItem;
}>;
const Item = Data.taggedEnum<Item>();

export class Outline extends Data.Class<{
  readonly outline: string;
  readonly truncated: boolean;
  readonly refs: RefState;
}> {}

export const interactive_roles = HashSet.make(
  "link",
  "button",
  "textbox",
  "searchbox",
  "checkbox",
  "radio",
  "combobox",
  "listbox",
  "option",
  "menuitem",
  "menuitemcheckbox",
  "menuitemradio",
  "tab",
  "switch",
  "slider",
  "spinbutton",
  "treeitem",
);

const valued_roles = HashSet.make("textbox", "searchbox", "combobox", "spinbutton", "slider");
const dropped_roles = HashSet.make("InlineTextBox", "LineBreak", "ListMarker");
const container_roles = HashSet.make("generic", "none", "presentation", "GenericContainer", "Unknown", "");

const roots_of = (nodes: ReadonlyArray<AxNode>) => Array.filter(nodes, (node) => Option.isNone(node.parent));

const collect_tree = (tree: FrameTree): ReadonlyArray<Item> => {
  const index = HashMap.fromIterable(Array.map(tree.nodes, (node) => [node.id, node] as const));
  const frames = HashMap.fromIterable(Array.map(tree.frames, (frame) => [frame.owner, frame.tree] as const));
  const framed = (node: AxNode): ReadonlyArray<Item> =>
    pipe(
      node.backend,
      Option.flatMap((backend) => HashMap.get(frames, backend)),
      Option.match({ onNone: () => [], onSome: collect_tree }),
    );
  const collect = (id: string): ReadonlyArray<Item> =>
    pipe(
      HashMap.get(index, id),
      Option.match({
        onNone: () => [],
        onSome: (node) => {
          const children = () => [...Array.flatMap(node.children, collect), ...framed(node)];
          return Match.value(node).pipe(
            Match.when({ ignored: true }, children),
            Match.when(({ role }) => HashSet.has(dropped_roles, role), () => []),
            Match.when({ role: "StaticText" }, ({ name }) => (name.length > 0 ? [Item.Text({ text: name })] : [])),
            Match.when({ role: "RootWebArea" }, children),
            Match.when(({ role, name }) => HashSet.has(container_roles, role) && name.length === 0, children),
            Match.orElse(() => [
              Item.Element({
                role: node.role,
                name: node.name,
                value: node.value,
                states: node.states,
                backend: node.backend,
                children: children(),
              }),
            ]),
          );
        },
      }),
    );
  return Array.flatMap(roots_of(tree.nodes), (root) => collect(root.id));
};

const squash = (text: string) => text.replace(/\s+/g, " ").trim();

const merge_text = (items: ReadonlyArray<Item>): ReadonlyArray<Item> =>
  Array.reduce(items, [] as ReadonlyArray<Item>, (merged, item) =>
    pipe(
      Array.last(merged),
      Option.filter(Item.$is("Text")),
      Option.filter(() => Item.$is("Text")(item)),
      Option.match({
        onNone: () => [...merged, item],
        onSome: (previous) => [
          ...merged.slice(0, -1),
          Item.Text({ text: squash(`${previous.text} ${Item.$is("Text")(item) ? item.text : ""}`) }),
        ],
      }),
    ),
  ).filter((item) => !Item.$is("Text")(item) || item.text.length > 0);

const only_text = (children: ReadonlyArray<Item>): Option.Option<string> =>
  pipe(
    Option.some(children),
    Option.filter((list) => list.length === 1),
    Option.flatMap(Array.head),
    Option.filter(Item.$is("Text")),
    Option.map((text) => text.text),
  );

const tidy = (items: ReadonlyArray<Item>): ReadonlyArray<Item> =>
  merge_text(
    Array.map(
      items,
      Item.$match({
        Text: (text) => text,
        Element: (element) => {
          const children = tidy(element.children);
          return Option.match(only_text(children), {
            onNone: () => Item.Element({ ...element, children }),
            onSome: (text) =>
              Match.value(element.name).pipe(
                Match.when("", () => Item.Element({ ...element, name: text, children: [] })),
                Match.when(text, () => Item.Element({ ...element, children: [] })),
                Match.orElse(() => Item.Element({ ...element, children })),
              ),
          });
        },
      }),
    ),
  );

const flatten = (items: ReadonlyArray<Item>, depth: number): ReadonlyArray<readonly [number, Item]> =>
  Array.flatMap(items, (item) => [
    [depth, item] as const,
    ...(Item.$is("Element")(item) ? flatten(item.children, depth + 1) : []),
  ]);

const state_text = AxState.$match({
  Checked: ({ mixed }) => (mixed ? "[checked=mixed]" : "[checked]"),
  Disabled: () => "[disabled]",
  Expanded: ({ open }) => `[expanded=${open}]`,
  Level: ({ level }) => `[level=${level}]`,
  Selected: () => "[selected]",
  Pressed: ({ mixed }) => (mixed ? "[pressed=mixed]" : "[pressed]"),
});

const element_line = (element: ElementItem, ref: Option.Option<string>) =>
  [
    `- ${element.role}`,
    element.name.length > 0 ? JSON.stringify(element.name) : "",
    ...Array.map(element.states, state_text),
    pipe(
      element.value,
      Option.filter((value) => HashSet.has(valued_roles, element.role) && value !== element.name),
      Option.match({ onNone: () => "", onSome: (value) => `[value=${JSON.stringify(value)}]` }),
    ),
    Option.match(ref, { onNone: () => "", onSome: (id) => `[ref=${id}]` }),
  ]
    .filter((part) => part.length > 0)
    .join(" ");

export const build_outline = (tree: FrameTree, max_items: number, refs: RefState): Outline => {
  const items = flatten(tidy(collect_tree(tree)), 0);
  const kept = items.slice(0, max_items);
  const rendered = Array.reduce(
    kept,
    { lines: [] as ReadonlyArray<string>, refs: begin_snapshot(refs) },
    (state, [depth, item]) => {
      const indent = "  ".repeat(depth);
      return Item.$match(item, {
        Text: ({ text }) => ({ ...state, lines: [...state.lines, `${indent}- text ${JSON.stringify(text)}`] }),
        Element: (element) =>
          pipe(
            element.backend,
            Option.filter(() => HashSet.has(interactive_roles, element.role)),
            Option.match({
              onNone: () => ({ ...state, lines: [...state.lines, `${indent}${element_line(element, Option.none())}`] }),
              onSome: (backend) => {
                const [ref, next] = assign(state.refs, backend);
                return { lines: [...state.lines, `${indent}${element_line(element, Option.some(ref))}`], refs: next };
              },
            }),
          ),
      });
    },
  );
  return new Outline({
    outline: rendered.lines.join("\n"),
    truncated: items.length > max_items,
    refs: rendered.refs,
  });
};
