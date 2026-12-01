import { Data, Schema } from "effect";

export const ErrorKind = Schema.Literal(
  "no_tab",
  "not_yours",
  "taken_back",
  "read_only",
  "blocked_origin",
  "stale_ref",
  "no_ref",
  "timeout",
  "detached",
  "navigation",
  "navigated",
  "obstructed",
  "page",
  "invalid",
  "browser",
);
export type ErrorKind = typeof ErrorKind.Type;

export class CallError extends Data.TaggedError("CallError")<{
  readonly kind: ErrorKind;
  readonly message: string;
}> {}

export const call_error = (kind: ErrorKind, message: string) => new CallError({ kind, message });
