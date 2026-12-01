import { Data, Deferred, Effect, Either, Match, Option, pipe } from "effect";
import { Attached, ensure_attached, page_info } from "../cdp/attach.ts";
import { abort_signal, handed_off_by, lock_for } from "../calls/tab-calls.ts";
import { OriginPattern, allows } from "../origins/allowlist.ts";
import { send } from "../cdp/send.ts";
import { CallError, call_error } from "../protocol/call-error.ts";
import { Thread } from "../protocol/frames.ts";
import { TabEntry, begin_call, claim, end_call, handle_of, resolve } from "../tabs/registry.ts";
import { read_registry, update_registry } from "../tabs/store.ts";

export type Access = Data.TaggedEnum<{
  Read: {};
  Write: { readonly action: string };
}>;
export const Access = Data.taggedEnum<Access>();

export class TabContext extends Data.Class<{
  readonly call: string;
  readonly thread: Thread;
  readonly tab: number;
  readonly entry: TabEntry;
  readonly attached: Attached;
}> {}

export const guardrails_of = (entry: TabEntry): Option.Option<ReadonlyArray<OriginPattern>> =>
  Match.value(entry).pipe(
    Match.tagsExhaustive({
      Agent: (agent) => agent.allowed_origins,
      Lent: () => Option.none(),
    }),
  );

const read_only = (entry: TabEntry) =>
  Match.value(entry).pipe(
    Match.tagsExhaustive({
      Agent: (agent) => agent.read_only,
      Lent: () => false,
    }),
  );

const check_access = (entry: TabEntry, access: Access) =>
  Access.$match(access, {
    Read: () => Effect.void,
    Write: ({ action }) =>
      read_only(entry)
        ? Effect.fail(call_error("read_only", `this tab was opened read_only; ${action} is not allowed`))
        : Effect.void,
  });

const stay_inside_guardrails = (tab: number, guardrails: Option.Option<ReadonlyArray<OriginPattern>>) =>
  Option.match(guardrails, {
    onNone: () => Effect.void,
    onSome: (patterns) =>
      Effect.gen(function* () {
        const { url } = yield* page_info(tab);
        yield* url === "about:blank" || allows(patterns, url)
          ? Effect.void
          : Effect.zipRight(
              send(tab, "Page.navigate", { url: "about:blank" }),
              Effect.fail(
                call_error("blocked_origin", `${url} is not in this tab's allowed_origins; the tab was cleared`),
              ),
            );
      }),
  });

const resolve_now = (thread: Thread, handle: string) =>
  Effect.flatMap(read_registry, (registry) => Either.match(resolve(registry, thread.id, handle), { onLeft: Effect.fail, onRight: Effect.succeed }));

const not_handed_off = (tab: number, handle: string) =>
  Option.match(handed_off_by(tab), {
    onNone: () => Effect.void,
    onSome: () =>
      Effect.fail(
        call_error(
          "invalid",
          `${handle} is handed to the user right now; wait for the handoff call to return before using it again`,
        ),
      ),
  });

export class OwnedTab extends Data.Class<{
  readonly call: string;
  readonly thread: Thread;
  readonly tab: number;
  readonly entry: TabEntry;
}> {}

export const on_owned_tab = <A>(
  call: string,
  thread: Thread,
  handle: string,
  body: (owned: OwnedTab) => Effect.Effect<A, CallError>,
): Effect.Effect<A, CallError> =>
  Effect.scoped(
    Effect.gen(function* () {
      const first = yield* resolve_now(thread, handle);
      const tab = first.tab;
      yield* not_handed_off(tab, handle);
      const abort = yield* abort_signal(tab, call);
      const lock = yield* lock_for(tab);
      const run = lock.withPermits(1)(
        Effect.gen(function* () {
          const entry = yield* resolve_now(thread, handle_of(tab));
          yield* update_registry((registry) => begin_call(claim(registry, tab, thread.id), tab, Date.now()));
          return yield* body(new OwnedTab({ call, thread, tab, entry })).pipe(
            Effect.ensuring(
              update_registry((registry) => end_call(registry, tab, Date.now())).pipe(
                Effect.catchAll((error) => Effect.logWarning(`finish a call on t${tab}: ${error.message}`)),
              ),
            ),
          );
        }),
      );
      return yield* Effect.raceFirst(run, Deferred.await(abort));
    }),
  );

export const on_tab = <A>(
  call: string,
  thread: Thread,
  handle: string,
  access: Access,
  body: (context: TabContext) => Effect.Effect<A, CallError>,
): Effect.Effect<A, CallError> =>
  on_owned_tab(call, thread, handle, ({ tab, entry }) =>
    Effect.gen(function* () {
      yield* check_access(entry, access);
      const attached = yield* ensure_attached(tab, Option.isSome(guardrails_of(entry)));
      yield* stay_inside_guardrails(tab, guardrails_of(entry));
      return yield* body(new TabContext({ call, thread, tab, entry, attached }));
    }),
  );

export const with_page = <A extends object>(context: TabContext, extra: A) =>
  Effect.map(page_info(context.tab), (info) => ({ ...info, ...extra }));
