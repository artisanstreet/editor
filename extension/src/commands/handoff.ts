import { Deferred, Duration, Effect, Option, Schema, pipe } from "effect";
import { page_info } from "../cdp/attach.ts";
import { await_event, watch } from "../cdp/events.ts";
import { send, send_as } from "../cdp/send.ts";
import { pending_handoff } from "../calls/tab-calls.ts";
import { binding_name, card_source, remove_source, world_name } from "../handoff/card.ts";
import { collapse_group_of, expand_group_of } from "../tabs/groups.ts";
import { set_waiting } from "../tabs/registry.ts";
import { update_registry } from "../tabs/store.ts";
import { TabContext } from "./context.ts";

const ScriptId = Schema.Struct({ identifier: Schema.String });
const World = Schema.Struct({ executionContextId: Schema.Number });
const BindingCalled = Schema.Struct({ name: Schema.String, payload: Schema.String });

const evaluate_in_card_world = (context: TabContext, expression: string) =>
  Effect.gen(function* () {
    const world = yield* send_as(
      context.tab,
      "Page.createIsolatedWorld",
      { frameId: context.attached.main_frame, worldName: world_name },
      World,
    );
    yield* send(context.tab, "Runtime.evaluate", { expression, contextId: world.executionContextId });
  });

const quietly = (context: TabContext, step: Effect.Effect<unknown, { readonly message: string }>) =>
  step.pipe(Effect.catchAll((error) => Effect.logDebug(`remove handoff card t${context.tab}: ${error.message}`)));

const install = (context: TabContext, message: string, cleaned: Deferred.Deferred<void>) =>
  Effect.gen(function* () {
    const source = card_source({ message, binding: binding_name, token: context.call });
    yield* Effect.addFinalizer(() => Deferred.succeed(cleaned, undefined));
    yield* Effect.acquireRelease(
      send(context.tab, "Runtime.addBinding", { name: binding_name, executionContextName: world_name }),
      () => quietly(context, send(context.tab, "Runtime.removeBinding", { name: binding_name })),
    );
    yield* Effect.acquireRelease(
      send_as(context.tab, "Page.addScriptToEvaluateOnNewDocument", { source, worldName: world_name }, ScriptId),
      (script) =>
        quietly(context, send(context.tab, "Page.removeScriptToEvaluateOnNewDocument", { identifier: script.identifier })),
    );
    yield* Effect.addFinalizer(() => quietly(context, evaluate_in_card_world(context, remove_source)));
    yield* evaluate_in_card_world(context, source);
  });

const clicked_continue = (context: TabContext) => (event: { readonly method: string; readonly params: unknown }) =>
  event.method === "Runtime.bindingCalled" &&
  Option.exists(
    Schema.decodeUnknownOption(BindingCalled)(event.params),
    (params) => params.name === binding_name && params.payload === context.call,
  );

const final_page = (context: TabContext, before: { readonly tab: string; readonly url: string; readonly title: string }) =>
  pipe(
    page_info(context.tab),
    Effect.orElse(() =>
      Effect.tryPromise(() => chrome.tabs.get(context.tab)).pipe(
        Effect.map((tab) => ({ tab: before.tab, url: tab.url ?? before.url, title: tab.title ?? before.title })),
      ),
    ),
    Effect.orElseSucceed(() => before),
  );

export const handoff = (context: TabContext, message: string, timeout_ms: number) =>
  Effect.scoped(
    Effect.gen(function* () {
      const before = yield* page_info(context.tab);
      const pending = yield* pending_handoff(context.tab, context.call);
      const events = yield* watch(context.tab, clicked_continue(context));
      yield* Effect.acquireRelease(
        update_registry((registry) => set_waiting(registry, context.tab, true)),
        () =>
          update_registry((registry) => set_waiting(registry, context.tab, false)).pipe(
            Effect.catchAll((error) => Effect.logWarning(`end the wait on t${context.tab}: ${error.message}`)),
          ),
      );
      yield* Effect.acquireRelease(expand_group_of(context.tab), () => collapse_group_of(context.tab));
      yield* install(context, message, pending.cleaned);
      yield* Effect.forkScoped(
        pipe(
          await_event(events, clicked_continue(context)),
          Effect.zipRight(Deferred.succeed(pending.outcome, "continued")),
        ),
      );
      const outcome = yield* Deferred.await(pending.outcome).pipe(
        Effect.timeoutTo({
          duration: Duration.millis(timeout_ms),
          onTimeout: () => "timeout" as const,
          onSuccess: (value) => value,
        }),
      );
      const info = yield* final_page(context, before);
      return { ...info, outcome };
    }),
  );
