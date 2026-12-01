import { Data, Effect, Either, Exit, Option, Schema, pipe } from "effect";
import { ensure_attached, page_info } from "../cdp/attach.ts";
import { is_blocked, next_event, seen, watch } from "../cdp/events.ts";
import { send, send_as } from "../cdp/send.ts";
import { OriginPattern, allows, origin_of, parse_patterns } from "../origins/allowlist.ts";
import { CallError, call_error } from "../protocol/call-error.ts";
import { CommandOf } from "../protocol/command.ts";
import { Thread } from "../protocol/frames.ts";
import { place_in_group } from "../tabs/groups.ts";
import { agent_entry, close_tab, open_background_tab } from "../tabs/lifecycle.ts";
import { AgentTab, add, get, handle_of, named, remove, resolve } from "../tabs/registry.ts";
import { read_registry, update_registry } from "../tabs/store.ts";
import { Access, TabContext, guardrails_of, on_tab } from "./context.ts";
import { blocked_error } from "./element.ts";

const NavigateReply = Schema.Struct({
  frameId: Schema.String,
  loaderId: Schema.optional(Schema.String),
  errorText: Schema.optional(Schema.String),
});

const ResponseReceived = Schema.Struct({
  loaderId: Schema.String,
  type: Schema.String,
  response: Schema.Struct({ status: Schema.Number }),
});

const load_timeout_ms = 30_000;

const from_either = <A>(either: Either.Either<A, CallError>) => Either.match(either, { onLeft: Effect.fail, onRight: Effect.succeed });

const ensure_allowed = (patterns: Option.Option<ReadonlyArray<OriginPattern>>, url: string) =>
  Option.match(patterns, {
    onNone: () => Effect.void,
    onSome: (list) =>
      allows(list, url)
        ? Effect.void
        : Effect.fail(call_error("blocked_origin", `${origin_of(url)} is not in this tab's allowed_origins`)),
  });

const same_url = (left: string, right: string) =>
  pipe(
    Either.all([Either.try(() => new URL(left).href), Either.try(() => new URL(right).href)]),
    Either.match({ onLeft: () => left === right, onRight: ([a, b]) => a === b }),
  );

const is_document_response = (event: { readonly params: unknown }) =>
  Option.exists(Schema.decodeUnknownOption(ResponseReceived)(event.params), (params) => params.type === "Document");

const status_for = (loader: string) => (event: { readonly method: string; readonly params: unknown }) =>
  event.method === "Network.responseReceived" &&
  Option.exists(
    Schema.decodeUnknownOption(ResponseReceived)(event.params),
    (params) => params.loaderId === loader && params.type === "Document",
  );

export const go_to = (context: TabContext, url: string) =>
  Effect.scoped(
    Effect.gen(function* () {
      yield* ensure_allowed(guardrails_of(context.entry), url);
      yield* Effect.acquireRelease(
        send(context.tab, "Network.enable", { maxTotalBufferSize: 1_000_000, maxResourceBufferSize: 100_000 }),
        () => send(context.tab, "Network.disable").pipe(Effect.catchAll((error) => Effect.logDebug(`Network.disable t${context.tab}: ${error.message}`))),
      );
      const events = yield* watch(
        context.tab,
        (event) =>
          event.method === "Page.loadEventFired" ||
          is_blocked(event) ||
          (event.method === "Network.responseReceived" && is_document_response(event)),
      );
      const reply = yield* send_as(context.tab, "Page.navigate", { url }, NavigateReply);
      yield* Option.match(Option.fromNullable(reply.errorText), {
        onNone: () => Effect.void,
        onSome: (error) =>
          Option.match(seen(events, is_blocked), {
            onSome: (event) => Effect.fail(blocked_error(event.params)),
            onNone: () => Effect.fail(call_error("navigation", `${url}: ${error}`)),
          }),
      });
      const loading = yield* Option.match(Option.fromNullable(reply.loaderId), {
        onNone: () => Effect.succeed(false),
        onSome: () =>
          next_event(events, (event) => event.method === "Page.loadEventFired" || is_blocked(event), load_timeout_ms).pipe(
            Effect.map(Option.isNone),
          ),
      });
      yield* Option.match(seen(events, is_blocked), {
        onNone: () => Effect.void,
        onSome: (event) => Effect.fail(blocked_error(event.params)),
      });
      const status = pipe(
        Option.fromNullable(reply.loaderId),
        Option.flatMap((loader) => seen(events, status_for(loader))),
        Option.flatMap((event) => Schema.decodeUnknownOption(ResponseReceived)(event.params)),
        Option.map((params) => params.response.status),
      );
      const info = yield* page_info(context.tab);
      return {
        ...info,
        ...Option.match(status, { onNone: () => ({}), onSome: (code) => ({ status: code }) }),
        ...(loading ? { loading: true } : {}),
      };
    }),
  );

const valid_name = (name: Option.Option<string>) =>
  Option.match(name, {
    onNone: () => Effect.void,
    onSome: (value) =>
      /^t\d+$/.test(value)
        ? Effect.fail(call_error("invalid", `${value} looks like a tab handle; pick a name that does not`))
        : Effect.void,
  });

type Navigate = CommandOf<"navigate">;

const claiming = Effect.unsafeMakeSemaphore(1);

type Claimed = Data.TaggedEnum<{
  Existing: { readonly tab: number };
  Opened: { readonly tab: number };
}>;
const Claimed = Data.taggedEnum<Claimed>();

const claim_tab = (thread: Thread, command: Navigate, patterns: Option.Option<ReadonlyArray<OriginPattern>>) =>
  Effect.uninterruptible(claiming.withPermits(1)(
    Effect.gen(function* () {
      const registry = yield* read_registry;
      const existing = yield* Option.match(command.tab, {
        onSome: (handle) => Effect.map(from_either(resolve(registry, thread.id, handle)), Option.some),
        onNone: () =>
          Effect.succeed(
            pipe(
              command.name,
              Option.flatMap((name) => named(registry, thread.id, name)),
            ),
          ),
      });
      return yield* Option.match(existing, {
        onSome: (entry): Effect.Effect<Claimed, CallError> => Effect.succeed(Claimed.Existing({ tab: entry.tab })),
        onNone: () =>
          Effect.gen(function* () {
            yield* ensure_allowed(patterns, command.url);
            const tab = yield* open_background_tab;
            yield* update_registry((current) =>
              add(
                current,
                agent_entry(tab, thread, {
                  name: command.name,
                  allowed_origins: patterns,
                  read_only: command.read_only,
                  keep_open: command.keep_open,
                }),
              ),
            );
            return Claimed.Opened({ tab });
          }),
      });
    }),
  ));

const fill_opened_tab = (call: string, thread: Thread, command: Navigate, tab: number, guarded: boolean) =>
  Effect.gen(function* () {
    yield* place_in_group(tab, thread);
    yield* ensure_attached(tab, guarded);
    return yield* on_tab(call, thread, handle_of(tab), Access.Read(), (context) => go_to(context, command.url));
  });

const still_ours = (tab: number, thread: Thread) =>
  Effect.map(read_registry, (registry) =>
    Option.exists(get(registry, tab), (entry) => Schema.is(AgentTab)(entry) && entry.thread === thread.id),
  );

const give_up_opened_tab = (tab: number, thread: Thread) =>
  Effect.gen(function* () {
    const ours = yield* still_ours(tab, thread);
    yield* ours ? Effect.zipRight(update_registry((registry) => remove(registry, tab)), close_tab(tab)) : Effect.void;
  }).pipe(Effect.catchAll((error) => Effect.logWarning(`close t${tab} after its first navigation failed: ${error.message}`)));

export const navigate = (call: string, thread: Thread, command: Navigate) =>
  Effect.gen(function* () {
    yield* valid_name(command.name);
    const patterns = yield* Option.match(command.allowed_origins, {
      onNone: () => Effect.succeed(Option.none<ReadonlyArray<OriginPattern>>()),
      onSome: (list) => Effect.map(from_either(parse_patterns(list)), Option.some),
    });
    return yield* Effect.uninterruptibleMask((restore) =>
      Effect.flatMap(claim_tab(thread, command, patterns), (claimed) =>
        Claimed.$match(claimed, {
          Opened: ({ tab }) =>
            restore(fill_opened_tab(call, thread, command, tab, Option.isSome(patterns))).pipe(
              Effect.onExit(
                Exit.match({
                  onSuccess: () => Effect.void,
                  onFailure: () => give_up_opened_tab(tab, thread),
                }),
              ),
            ),
          Existing: ({ tab }) => restore(existing_tab(call, thread, command, tab)),
        }),
      ),
    );
  });

const existing_tab = (call: string, thread: Thread, command: Navigate, tab: number) =>
  on_tab(call, thread, handle_of(tab), Access.Read(), (context) =>
    Effect.gen(function* () {
      const current = yield* page_info(context.tab);
      return Option.isSome(command.name) && Option.isNone(command.tab) && same_url(current.url, command.url)
        ? current
        : yield* go_to(context, command.url);
    }),
  );
