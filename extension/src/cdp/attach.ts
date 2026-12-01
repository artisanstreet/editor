import { Data, Effect, Match, Option, Schema, pipe } from "effect";
import { CallError, call_error } from "../protocol/call-error.ts";
import { message_of, send, send_as } from "./send.ts";

export class Attached extends Data.Class<{
  readonly tab: number;
  readonly main_frame: string;
}> {}

const attached = new Map<number, Attached>();

const TargetInfo = Schema.Struct({
  targetInfo: Schema.Struct({ targetId: Schema.String, url: Schema.String, title: Schema.String }),
});

export const unreachable_url = (url: string) =>
  /^(chrome|chrome-untrusted|chrome-extension|chrome-search|devtools|edge|brave|opera|vivaldi|about:(?!blank))/i.test(url) ||
  /^https:\/\/(chromewebstore\.google\.com|chrome\.google\.com\/webstore)([/?#]|$)/i.test(url);

const raw_attach = (tab: number): Effect.Effect<void, CallError> =>
  Effect.tryPromise({
    try: () => chrome.debugger.attach({ tabId: tab }, "1.3"),
    catch: (error) => message_of(error),
  }).pipe(
    Effect.catchAll((message) =>
      Match.value(message).pipe(
        Match.when(
          (text) => /already attached/i.test(text),
          () =>
            send(tab, "Target.getTargetInfo").pipe(
              Effect.mapError(() =>
                call_error("detached", "another debugger (DevTools or another extension) is attached to this tab; close it and retry"),
              ),
              Effect.asVoid,
            ),
        ),
        Match.when(
          (text) => /No tab with given id/i.test(text),
          () => Effect.fail(call_error("no_tab", "the tab was closed")),
        ),
        Match.orElse(() => Effect.fail(call_error("detached", `this page can't be debugged: ${message}`))),
      ),
    ),
  );

const enable_domains = (tab: number, intercept: boolean) =>
  Effect.all(
    [
      send(tab, "Page.enable"),
      send(tab, "Runtime.enable"),
      send(tab, "DOM.enable"),
      send(tab, "Emulation.setFocusEmulationEnabled", { enabled: true }),
      intercept
        ? send(tab, "Fetch.enable", { patterns: [{ urlPattern: "*", resourceType: "Document", requestStage: "Request" }] })
        : Effect.void,
    ],
    { discard: true },
  );

export const ensure_attached = (tab: number, intercept: boolean): Effect.Effect<Attached, CallError> =>
  pipe(
    Option.fromNullable(attached.get(tab)),
    Option.match({
      onSome: Effect.succeed,
      onNone: () =>
        Effect.gen(function* () {
          yield* raw_attach(tab);
          yield* enable_domains(tab, intercept);
          const info = yield* send_as(tab, "Target.getTargetInfo", {}, TargetInfo);
          const current = new Attached({ tab, main_frame: info.targetInfo.targetId });
          attached.set(tab, current);
          return current;
        }),
    }),
  );

export const page_info = (tab: number) =>
  send_as(tab, "Target.getTargetInfo", {}, TargetInfo).pipe(
    Effect.map(({ targetInfo }) => ({ tab: `t${tab}`, url: targetInfo.url, title: targetInfo.title })),
  );

export const forget_attachment = (tab: number) => Effect.sync(() => attached.delete(tab));

export const is_attached = (tab: number) => attached.has(tab);

export const main_frame_of = (tab: number) => Option.map(Option.fromNullable(attached.get(tab)), (entry) => entry.main_frame);

export const detach = (tab: number) =>
  pipe(
    forget_attachment(tab),
    Effect.zipRight(
      Effect.tryPromise({ try: () => chrome.debugger.detach({ tabId: tab }), catch: message_of }).pipe(
        Effect.catchAll((message) => Effect.logDebug(`detach t${tab}: ${message}`)),
      ),
    ),
  );
