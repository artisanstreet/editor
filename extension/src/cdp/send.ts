import { Effect, Match, ParseResult, Schema, pipe } from "effect";
import { CallError, call_error } from "../protocol/call-error.ts";

export const message_of = (error: unknown): string => (error instanceof Error ? error.message : String(error));

const classify = (method: string, error: unknown): CallError =>
  pipe(message_of(error), (message) =>
    Match.value(message).pipe(
      Match.when(
        (text) => /not attached|Detached while handling|Debugger is not attached/i.test(text),
        () => call_error("detached", "the debugger is not attached to this tab; the next call re-attaches"),
      ),
      Match.when(
        (text) => /No tab with given id/i.test(text),
        () => call_error("no_tab", "the tab was closed"),
      ),
      Match.when(
        (text) => /No node with given id|does not belong to the document|Could not find node|Node is detached/i.test(text),
        () => call_error("stale_ref", "that element is gone from the page; take a new snapshot"),
      ),
      Match.orElse(() => call_error("browser", `${method}: ${message}`)),
    ),
  );

export const send = (tab: number, method: string, params: object = {}): Effect.Effect<unknown, CallError> =>
  Effect.tryPromise({
    try: () => chrome.debugger.sendCommand({ tabId: tab }, method, params),
    catch: (error) => classify(method, error),
  });

export const send_as = <A, I>(
  tab: number,
  method: string,
  params: object,
  schema: Schema.Schema<A, I>,
): Effect.Effect<A, CallError> =>
  pipe(
    send(tab, method, params),
    Effect.flatMap((reply) =>
      Schema.decodeUnknown(schema, { onExcessProperty: "ignore" })(reply).pipe(
        Effect.mapError((error) =>
          call_error("browser", `${method} answered unexpectedly: ${ParseResult.TreeFormatter.formatErrorSync(error)}`),
        ),
      ),
    ),
  );
