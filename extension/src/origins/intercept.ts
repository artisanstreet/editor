import { Effect, Option, Schema, pipe } from "effect";
import { CdpEvent, blocked_method, publish } from "../cdp/events.ts";
import { send } from "../cdp/send.ts";
import { guardrails_of } from "../commands/context.ts";
import { get } from "../tabs/registry.ts";
import { read_registry } from "../tabs/store.ts";
import { allows } from "./allowlist.ts";

const RequestPaused = Schema.Struct({
  requestId: Schema.String,
  request: Schema.Struct({ url: Schema.String }),
});

const allowed = (tab: number, url: string) =>
  Effect.map(read_registry, (registry) =>
    pipe(
      get(registry, tab),
      Option.flatMap(guardrails_of),
      Option.match({ onNone: () => true, onSome: (patterns) => allows(patterns, url) }),
    ),
  );

export const request_paused = (tab: number, params: unknown) =>
  Option.match(Schema.decodeUnknownOption(RequestPaused)(params), {
    onNone: () => Effect.logWarning(`t${tab}: unreadable Fetch.requestPaused`),
    onSome: ({ requestId, request }) =>
      Effect.flatMap(allowed(tab, request.url), (ok) =>
        ok
          ? send(tab, "Fetch.continueRequest", { requestId })
          : Effect.zipRight(
              send(tab, "Fetch.fulfillRequest", { requestId, responseCode: 204, responseHeaders: [], body: "" }),
              Effect.sync(() => publish(new CdpEvent({ tab, method: blocked_method, params: { url: request.url } }))),
            ),
      ).pipe(Effect.catchAll((error) => Effect.logDebug(`t${tab}: answer a paused request: ${error.message}`))),
  });
