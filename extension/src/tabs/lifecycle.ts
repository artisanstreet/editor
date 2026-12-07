import { Array, Effect, HashMap, Match, Option, pipe } from "effect";
import { StorageError, forget_pairing } from "../connection/settings.ts";
import { forget_devices } from "../connection/vault.ts";
import { detach, forget_attachment } from "../cdp/attach.ts";
import { message_of } from "../cdp/send.ts";
import { abort_tab, await_cleanup, finish_handoff, forget_tab, retire_tab, spared_call } from "../calls/tab-calls.ts";
import { CallError, call_error } from "../protocol/call-error.ts";
import { Thread } from "../protocol/frames.ts";
import { ungroup } from "./groups.ts";
import { AgentTab, get, idle_tabs, remove } from "./registry.ts";
import { apply_badge, change_registry, change_registry_when, read_registry } from "./store.ts";
import { Badge } from "./registry.ts";

const chrome_call = <A>(step: string, run: () => Promise<A>) =>
  Effect.tryPromise({ try: run, catch: (error) => call_error("browser", `${step}: ${message_of(error)}`) });

const last_focused_window = chrome_call("find a window", () => chrome.windows.getLastFocused({ windowTypes: ["normal"] })).pipe(
  Effect.map((window) => Option.fromNullable(window.id)),
  Effect.catchAll(() => Effect.succeed(Option.none<number>())),
);

export const open_background_tab: Effect.Effect<number, CallError> = Effect.gen(function* () {
  const window = yield* last_focused_window;
  const tab = yield* Option.match(window, {
    onSome: (windowId) =>
      chrome_call("open a tab", () => chrome.tabs.create({ windowId, url: "about:blank", active: false })).pipe(
        Effect.map((created) => Option.fromNullable(created.id)),
      ),
    onNone: () =>
      chrome_call("open a window", () => chrome.windows.create({ url: "about:blank", focused: false })).pipe(
        Effect.map((created) => Option.fromNullable(created?.tabs?.[0]?.id)),
      ),
  });
  return yield* Option.match(tab, {
    onNone: () => Effect.fail(call_error("browser", "the new tab has no id")),
    onSome: Effect.succeed,
  });
});

const only_tab_left = (tab: number) =>
  chrome_call("list windows", () => chrome.windows.getAll({ windowTypes: ["normal"], populate: true })).pipe(
    Effect.map((windows) => {
      const tabs = windows.flatMap((window) => window.tabs ?? []);
      return tabs.length === 1 && tabs[0]?.id === tab ? Option.fromNullable(tabs[0]?.windowId) : Option.none<number>();
    }),
  );

const closing = Effect.unsafeMakeSemaphore(1);

const close_tab_when = (tab: number, wanted: Effect.Effect<boolean>) =>
  closing.withPermits(1)(
    Effect.gen(function* () {
      const last = yield* only_tab_left(tab);
      yield* Option.match(last, {
        onNone: () => Effect.void,
        onSome: (windowId) =>
          Effect.whenEffect(
            Effect.asVoid(chrome_call("leave a new tab", () => chrome.tabs.create({ windowId, active: true }))),
            wanted,
          ),
      });
      yield* Effect.whenEffect(
        chrome_call("close the tab", () => chrome.tabs.remove(tab)).pipe(
          Effect.catchIf(
            (error) => /No tab with id/i.test(error.message),
            () => Effect.void,
          ),
        ),
        wanted,
      );
    }),
  );

export const close_tab = (tab: number) => close_tab_when(tab, Effect.succeed(true));

const not_registered = (tab: number) => Effect.map(read_registry, (current) => Option.isNone(get(current, tab)));

export const close_if_idle = (tab: number, now: number, in_view: ReadonlyArray<number>) =>
  Effect.uninterruptible(
    Effect.gen(function* () {
      const claimed = yield* change_registry_when((current) =>
        idle_tabs(current, now, in_view).includes(tab) ? Option.some(remove(current, tab)) : Option.none(),
      );
      yield* Option.match(claimed, {
        onNone: () => Effect.void,
        onSome: (save) => Effect.zipRight(save, close_tab_when(tab, not_registered(tab))),
      });
    }),
  );

export const take_back = (tab: number, by_call: Option.Option<string>) =>
  Effect.uninterruptible(Effect.gen(function* () {
    const entry = get(yield* read_registry, tab);
    const save = yield* change_registry((current) => remove(current, tab));
    const pending = yield* finish_handoff(tab, "taken_back");
    yield* abort_tab(tab, call_error("taken_back", "the user took this tab back"), [
      ...spared_call(pending),
      ...Option.toArray(by_call),
    ]);
    yield* await_cleanup(pending);
    yield* forget_tab(tab);
    yield* detach(tab);
    yield* apply_badge(tab, Badge.Clear());
    yield* Option.match(entry, {
      onNone: () => Effect.void,
      onSome: (found) =>
        Match.value(found).pipe(
          Match.tagsExhaustive({
            Agent: () => ungroup(tab),
            Lent: () => Effect.void,
          }),
        ),
    });
    yield* save;
  }));

export const release_every_tab = Effect.gen(function* () {
  const registry = yield* read_registry;
  yield* Effect.forEach(Array.fromIterable(HashMap.keys(registry.entries)), (tab) => take_back(tab, Option.none()), {
    discard: true,
  });
});

export const every_step = <E, R>(steps: ReadonlyArray<Effect.Effect<unknown, E, R>>) =>
  Effect.forEach(steps, Effect.exit).pipe(Effect.flatMap((exits) => Effect.forEach(exits, (exit) => exit, { discard: true })));

export const end_pairing = every_step<CallError | StorageError, never>([release_every_tab, forget_pairing, forget_devices]);

export const tab_closed = (tab: number) =>
  Effect.uninterruptible(Effect.gen(function* () {
    const known = Option.isSome(get(yield* read_registry, tab));
    const save = yield* change_registry((current) => remove(current, tab));
    const pending = yield* finish_handoff(tab, "closed");
    yield* known ? abort_tab(tab, call_error("no_tab", "the tab was closed"), spared_call(pending)) : Effect.void;
    yield* forget_attachment(tab);
    yield* retire_tab(tab);
    yield* save;
  }));

export const debugger_cancelled = (tab: number) =>
  Effect.gen(function* () {
    yield* forget_attachment(tab);
    const registry = yield* read_registry;
    yield* pipe(
      get(registry, tab),
      Option.match({
        onNone: () => Effect.void,
        onSome: (entry) =>
          Match.value(entry).pipe(
            Match.tagsExhaustive({
              Lent: () => take_back(tab, Option.none()),
              Agent: (agent) =>
                Option.match(agent.allowed_origins, {
                  onSome: () =>
                    Effect.zipRight(
                      abort_tab(
                        tab,
                        call_error("detached", "the user stopped debugging this guarded tab, so it was given back to them"),
                        [],
                      ),
                      take_back(tab, Option.none()),
                    ),
                  onNone: () =>
                    abort_tab(
                      tab,
                      call_error("detached", "the user stopped debugging this tab; the next call re-attaches"),
                      [],
                    ),
                }),
            }),
          ),
      }),
    );
  });

export const agent_entry = (tab: number, thread: Thread, fields: Omit<AgentTab, "_tag" | "tab" | "thread" | "title" | "last_used">) =>
  AgentTab.make({ tab, thread: thread.id, title: thread.title, last_used: Date.now(), ...fields });
