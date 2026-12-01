import { Array, Data, Option, Record, Schema, pipe } from "effect";

const AxValue = Schema.Struct({
  type: Schema.String,
  value: Schema.optional(Schema.Unknown),
});

const AxProperty = Schema.Struct({ name: Schema.String, value: AxValue });

const RawAxNode = Schema.Struct({
  nodeId: Schema.String,
  ignored: Schema.Boolean,
  role: Schema.optional(AxValue),
  name: Schema.optional(AxValue),
  value: Schema.optional(AxValue),
  properties: Schema.optional(Schema.Array(AxProperty)),
  childIds: Schema.optional(Schema.Array(Schema.String)),
  parentId: Schema.optional(Schema.String),
  backendDOMNodeId: Schema.optional(Schema.Number),
});
type RawAxNode = typeof RawAxNode.Type;

export const FullAxTree = Schema.Struct({ nodes: Schema.Array(RawAxNode) });

export type AxState = Data.TaggedEnum<{
  Checked: { readonly mixed: boolean };
  Disabled: {};
  Expanded: { readonly open: boolean };
  Level: { readonly level: number };
  Selected: {};
  Pressed: { readonly mixed: boolean };
}>;
export const AxState = Data.taggedEnum<AxState>();

export class AxNode extends Data.Class<{
  readonly id: string;
  readonly ignored: boolean;
  readonly role: string;
  readonly name: string;
  readonly value: Option.Option<string>;
  readonly states: ReadonlyArray<AxState>;
  readonly children: ReadonlyArray<string>;
  readonly parent: Option.Option<string>;
  readonly backend: Option.Option<number>;
}> {}

const text_of = (value: typeof AxValue.Type | undefined): string =>
  pipe(
    Option.fromNullable(value?.value),
    Option.filter((inner) => typeof inner === "string" || typeof inner === "number" || typeof inner === "boolean"),
    Option.map(String),
    Option.getOrElse(() => ""),
  );

const tristate = (raw: unknown): Option.Option<boolean> =>
  raw === "mixed" ? Option.some(true) : raw === true || raw === "true" ? Option.some(false) : Option.none();

const flag = (raw: unknown): boolean => raw === true || raw === "true";

const state_readers: Record.ReadonlyRecord<string, (raw: unknown) => Option.Option<AxState>> = {
  checked: (raw) => Option.map(tristate(raw), (mixed) => AxState.Checked({ mixed })),
  pressed: (raw) => Option.map(tristate(raw), (mixed) => AxState.Pressed({ mixed })),
  disabled: (raw) => (flag(raw) ? Option.some(AxState.Disabled()) : Option.none()),
  selected: (raw) => (flag(raw) ? Option.some(AxState.Selected()) : Option.none()),
  expanded: (raw) => (typeof raw === "boolean" ? Option.some(AxState.Expanded({ open: raw })) : Option.none()),
  level: (raw) => (typeof raw === "number" ? Option.some(AxState.Level({ level: raw })) : Option.none()),
};

const state_of = (property: typeof AxProperty.Type): Option.Option<AxState> =>
  pipe(
    Record.get(state_readers, property.name),
    Option.flatMap((read) => read(property.value.value)),
  );

export const normalise = (raw: RawAxNode): AxNode =>
  new AxNode({
    id: raw.nodeId,
    ignored: raw.ignored,
    role: text_of(raw.role),
    name: text_of(raw.name).replace(/\s+/g, " ").trim(),
    value: pipe(Option.some(text_of(raw.value)), Option.filter((value) => value.length > 0)),
    states: Array.filterMap(raw.properties ?? [], state_of),
    children: raw.childIds ?? [],
    parent: Option.fromNullable(raw.parentId),
    backend: Option.fromNullable(raw.backendDOMNodeId),
  });

export const decode_tree = (response: unknown) =>
  pipe(Schema.decodeUnknownEither(FullAxTree, { onExcessProperty: "ignore" })(response));
