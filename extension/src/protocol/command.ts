import { Array, Either, Option, ParseResult, Schema, pipe } from "effect";
import type { AST } from "effect/SchemaAST";

const op = <T extends string>(name: T) => Schema.tag(name).pipe(Schema.fromKey("op"));
const optional = <S extends Schema.Schema.Any>(schema: S) =>
  Schema.optionalWith(schema, { as: "Option", nullable: true });
const defaulted = <S extends Schema.Schema.Any>(schema: S, value: Schema.Schema.Type<S>) =>
  Schema.optionalWith(schema, { default: () => value, nullable: true });

const Handle = Schema.String.pipe(Schema.minLength(1));
const Ref = Schema.String.pipe(Schema.minLength(1));

export const Tabs = Schema.Struct({ _tag: op("tabs") });

export const Navigate = Schema.Struct({
  _tag: op("navigate"),
  url: Schema.String.pipe(Schema.minLength(1)),
  tab: optional(Handle),
  name: optional(Schema.String.pipe(Schema.minLength(1))),
  allowed_origins: optional(Schema.Array(Schema.String)),
  read_only: defaulted(Schema.Boolean, false),
  keep_open: defaulted(Schema.Boolean, false),
});

export const History = Schema.Struct({
  _tag: op("history"),
  tab: Handle,
  action: Schema.Literal("back", "forward", "reload"),
});

export const Close = Schema.Struct({ _tag: op("close"), tab: Handle });

export const Snapshot = Schema.Struct({
  _tag: op("snapshot"),
  tab: Handle,
  max_items: defaulted(Schema.Int.pipe(Schema.positive()), 400),
});

export const Click = Schema.Struct({
  _tag: op("click"),
  tab: Handle,
  ref: Ref,
  button: defaulted(Schema.Literal("left", "right", "middle"), "left"),
  count: defaulted(Schema.Int.pipe(Schema.between(1, 3)), 1),
});

export const Hover = Schema.Struct({ _tag: op("hover"), tab: Handle, ref: Ref });

export const Fill = Schema.Struct({
  _tag: op("fill"),
  tab: Handle,
  ref: Ref,
  text: Schema.String,
  submit: defaulted(Schema.Boolean, false),
});

export const Type = Schema.Struct({ _tag: op("type"), tab: Handle, text: Schema.String });

export const Press = Schema.Struct({ _tag: op("press"), tab: Handle, key: Schema.String });

export const Select = Schema.Struct({
  _tag: op("select"),
  tab: Handle,
  ref: Ref,
  values: Schema.Array(Schema.String).pipe(Schema.minItems(1)),
});

export const ScrollBy = Schema.Union(
  Schema.TaggedStruct("IntoView", { ref: Ref }),
  Schema.TaggedStruct("Pixels", { dy: Schema.Number }),
);
export type ScrollBy = typeof ScrollBy.Type;

const ScrollWire = Schema.Struct({
  _tag: op("scroll"),
  tab: Handle,
  ref: optional(Ref),
  dy: optional(Schema.Number),
});

const exactly_one = <A>(options: ReadonlyArray<Option.Option<A>>): Option.Option<A> =>
  pipe(Array.getSomes(options), (items) => (items.length === 1 ? Array.head(items) : Option.none()));

const never_encoded = <A, I>(_: A, __: unknown, ast: AST, command: I) =>
  ParseResult.fail(new ParseResult.Forbidden(ast, command, "commands are never encoded"));

const ScrollDecoded = Schema.TaggedStruct("scroll", { tab: Handle, by: ScrollBy });

export const Scroll = Schema.transformOrFail(
  ScrollWire,
  ScrollDecoded,
  {
    strict: true,
    decode: (wire, _, ast) =>
      pipe(
        Array.make<[Option.Option<ScrollBy>, ...Option.Option<ScrollBy>[]]>(
          Option.map(wire.ref, (ref) => ScrollBy.members[0].make({ ref })),
          Option.map(wire.dy, (dy) => ScrollBy.members[1].make({ dy })),
        ),
        exactly_one,
        Option.match({
          onSome: (by) => ParseResult.succeed(ScrollDecoded.make({ tab: wire.tab, by })),
          onNone: () => ParseResult.fail(new ParseResult.Type(ast, wire, "scroll takes exactly one of ref or dy")),
        }),
      ),
    encode: never_encoded,
  },
);

export const WaitTarget = Schema.Union(
  Schema.TaggedStruct("Text", { text: Schema.String.pipe(Schema.minLength(1)) }),
  Schema.TaggedStruct("Url", { url: Schema.String.pipe(Schema.minLength(1)) }),
  Schema.TaggedStruct("Element", { ref: Ref }),
);
export type WaitTarget = typeof WaitTarget.Type;

const WaitForWire = Schema.Struct({
  _tag: op("wait_for"),
  tab: Handle,
  text: optional(Schema.String.pipe(Schema.minLength(1))),
  url: optional(Schema.String.pipe(Schema.minLength(1))),
  ref: optional(Ref),
  gone: defaulted(Schema.Boolean, false),
  timeout_ms: defaulted(Schema.Int.pipe(Schema.between(1, 60_000)), 10_000),
});

const WaitForDecoded = Schema.TaggedStruct("wait_for", {
  tab: Handle,
  target: WaitTarget,
  gone: Schema.Boolean,
  timeout_ms: Schema.Int,
});

const WaitFor = Schema.transformOrFail(
  WaitForWire,
  WaitForDecoded,
  {
    strict: true,
    decode: (wire, _, ast) =>
      pipe(
        Array.make<[Option.Option<WaitTarget>, ...Option.Option<WaitTarget>[]]>(
          Option.map(wire.text, (text) => WaitTarget.members[0].make({ text })),
          Option.map(wire.url, (url) => WaitTarget.members[1].make({ url })),
          Option.map(wire.ref, (ref) => WaitTarget.members[2].make({ ref })),
        ),
        exactly_one,
        Option.match({
          onSome: (target) =>
            ParseResult.succeed(
              WaitForDecoded.make({ tab: wire.tab, target, gone: wire.gone, timeout_ms: wire.timeout_ms }),
            ),
          onNone: () => ParseResult.fail(new ParseResult.Type(ast, wire, "wait_for takes exactly one of text, url or ref")),
        }),
      ),
    encode: never_encoded,
  },
);

export const Screenshot = Schema.Struct({
  _tag: op("screenshot"),
  tab: Handle,
  full_page: defaulted(Schema.Boolean, false),
  ref: optional(Ref),
});

export const Locate = Schema.Struct({ _tag: op("locate"), tab: Handle });

export const Eval = Schema.Struct({
  _tag: op("eval"),
  tab: Handle,
  expression: Schema.String,
  document: Schema.String.pipe(Schema.minLength(1)),
});

export const Handoff = Schema.Struct({
  _tag: op("handoff"),
  tab: Handle,
  message: Schema.String.pipe(Schema.minLength(1)),
  timeout_ms: defaulted(Schema.Int.pipe(Schema.between(1, 540_000)), 300_000),
});

export const Command = Schema.Union(
  Tabs,
  Navigate,
  History,
  Close,
  Snapshot,
  Click,
  Hover,
  Fill,
  Type,
  Press,
  Select,
  Scroll,
  WaitFor,
  Screenshot,
  Locate,
  Eval,
  Handoff,
);
export type Command = typeof Command.Type;
export type CommandOf<T extends Command["_tag"]> = Extract<Command, { readonly _tag: T }>;

export const decode_command = (input: unknown) =>
  Schema.decodeUnknownEither(Command, { errors: "first", onExcessProperty: "ignore" })(input).pipe(
    Either.mapLeft((error) => ParseResult.TreeFormatter.formatErrorSync(error)),
  );
