import { Either, Option, ParseResult, Schema, pipe } from "effect";
import { CallError, ErrorKind } from "./call-error.ts";

const kind = <T extends string>(name: T) => Schema.tag(name).pipe(Schema.fromKey("type"));

export const RefusalReason = Schema.Literal("bad_code", "expired_code", "unpaired", "bad_key", "malformed", "outdated", "replaced");

export const protocol_version = 2;
export type RefusalReason = typeof RefusalReason.Type;

export const Thread = Schema.Struct({ id: Schema.String.pipe(Schema.minLength(1)), title: Schema.String });
export type Thread = typeof Thread.Type;

export const Paired = Schema.Struct({
  _tag: kind("paired"),
  browser: Schema.String.pipe(Schema.minLength(1)),
  forge: Schema.String.pipe(Schema.minLength(1)),
  share: Schema.String.pipe(Schema.minLength(1)),
  proof: Schema.String.pipe(Schema.minLength(1)),
});

export const Challenge = Schema.Struct({
  _tag: kind("challenge"),
  share: Schema.String.pipe(Schema.minLength(1)),
  signature: Schema.String.pipe(Schema.minLength(1)),
});

export const Welcome = Schema.Struct({ _tag: kind("welcome"), forge_version: Schema.String });

export const Refused = Schema.Struct({
  _tag: kind("refused"),
  reason: RefusalReason,
  message: Schema.optionalWith(Schema.String, { default: () => "", nullable: true }),
});

export const Pong = Schema.Struct({ _tag: kind("pong") });

export const Call = Schema.Struct({
  _tag: kind("call"),
  id: Schema.String,
  thread: Thread,
  command: Schema.Unknown,
});
export type Call = typeof Call.Type;

export const Cancel = Schema.Struct({ _tag: kind("cancel"), id: Schema.String });

export const Inbound = Schema.Union(Paired, Challenge, Welcome, Refused, Pong, Call, Cancel);
export type Inbound = typeof Inbound.Type;

export const Pair = Schema.Struct({
  _tag: kind("pair"),
  protocol: Schema.Literal(protocol_version),
  share: Schema.String,
  identity: Schema.String,
  code_proof: Schema.String,
  name: Schema.tag(""),
  product: Schema.String,
  replaces: Schema.optionalWith(Schema.String, { exact: true }),
});

export const Hello = Schema.Struct({
  _tag: kind("hello"),
  protocol: Schema.Literal(protocol_version),
  browser: Schema.String,
  share: Schema.String,
  product: Schema.String,
});

export const Prove = Schema.Struct({ _tag: kind("prove"), signature: Schema.String });

export const Ping = Schema.Struct({ _tag: kind("ping") });

export const ResultError = Schema.Struct({
  _tag: kind("result"),
  id: Schema.String,
  error: Schema.Struct({ kind: ErrorKind, message: Schema.String }),
});

export const ResultOk = Schema.Struct({
  _tag: kind("result"),
  id: Schema.String,
  ok: Schema.Unknown,
});

export const Outbound = Schema.Union(Pair, Hello, Prove, Ping, ResultError, ResultOk);
export type Outbound = typeof Outbound.Type;

export const decode_inbound = (text: string): Either.Either<Inbound, string> =>
  pipe(
    Schema.decodeUnknownEither(Schema.parseJson(Inbound), { onExcessProperty: "ignore" })(text),
    Either.mapLeft((error) => ParseResult.TreeFormatter.formatErrorSync(error)),
  );

export const encode_outbound = (frame: Outbound): string =>
  pipe(Schema.encodeSync(Schema.parseJson(Outbound))(frame));

export const result_frame = (id: string, outcome: Either.Either<unknown, CallError>): Outbound =>
  Either.match(outcome, {
    onRight: (ok) => ResultOk.make({ id, ok }),
    onLeft: (error) => ResultError.make({ id, error: { kind: error.kind, message: error.message } }),
  });

export const call_id_of = (text: string): Option.Option<string> =>
  pipe(
    Schema.decodeUnknownOption(Schema.parseJson(Schema.Struct({ type: Schema.Literal("call"), id: Schema.String })))(text),
    Option.map((frame) => frame.id),
  );
