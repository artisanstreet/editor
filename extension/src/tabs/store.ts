import { Array, Effect, Equal, HashMap, HashSet, Match, Option, Ref, Schedule, Schema, pipe } from "effect";
import { message_of } from "../cdp/send.ts";
import { call_error } from "../protocol/call-error.ts";
import {
  Badge,
  Registry,
  StoredRegistry,
  activity,
  badge_of,
  empty_registry,
  from_stored,
  get,
  to_stored,
} from "./registry.ts";

const storage_key = "registry";

const registry = Ref.unsafeMake(empty_registry);
const saving = Effect.unsafeMakeSemaphore(1);

const badge_look = Badge.$match({
  Clear: () => ({ text: "", color: "#5b6170", title: "Click to let agents use this tab" }),
  On: () => ({ text: "ON", color: "#3f6fd8", title: "Agents may use this tab · Click to take it back" }),
  Run: () => ({ text: "RUN", color: "#2f8f5b", title: "An agent is using this tab · Click to take it back" }),
  Wait: () => ({ text: "WAIT", color: "#c7781f", title: "An agent is waiting for you in this tab · Click to take it back" }),
});

const quietly = (step: string) => (effect: Effect.Effect<unknown, string>) =>
  effect.pipe(
    Effect.catchAll((message) => Effect.logDebug(`${step}: ${message}`)),
    Effect.asVoid,
  );

export const apply_badge = (tab: number, badge: Badge) =>
  pipe(
    badge_look(badge),
    (look) =>
      Effect.tryPromise({
        try: () =>
          Promise.all([
            chrome.action.setBadgeText({ tabId: tab, text: look.text }),
            chrome.action.setBadgeBackgroundColor({ tabId: tab, color: look.color }),
            chrome.action.setTitle({ tabId: tab, title: `${chrome.runtime.getManifest().name} · ${look.title}` }),
          ]),
        catch: message_of,
      }),
    quietly(`badge t${tab}`),
  );

export const show_refusal = (tab: number, reason: string) =>
  Effect.tryPromise({
    try: () =>
      Promise.all([
        chrome.action.setBadgeText({ tabId: tab, text: "NO" }),
        chrome.action.setBadgeBackgroundColor({ tabId: tab, color: "#9b3b3b" }),
        chrome.action.setTitle({ tabId: tab, title: `${chrome.runtime.getManifest().name} can't use this page: ${reason}` }),
      ]),
    catch: message_of,
  }).pipe(quietly(`refusal badge t${tab}`));

const sync_badges = (before: Registry, after: Registry) =>
  pipe(
    HashSet.union(HashSet.fromIterable(HashMap.keys(before.entries)), HashSet.fromIterable(HashMap.keys(after.entries))),
    Array.fromIterable,
    Array.filter(
      (tab) =>
        (activity(before, tab) !== activity(after, tab) ||
          !Equal.equals(get(before, tab), get(after, tab))) &&
        !Equal.equals(badge_of(before, tab), badge_of(after, tab)),
    ),
    Effect.forEach((tab) => apply_badge(tab, badge_of(after, tab)), { discard: true }),
  );

const persist_current = pipe(
  Ref.get(registry),
  Effect.flatMap((current) => Schema.encode(StoredRegistry)(to_stored(current))),
  Effect.mapError((error) => error.message),
  Effect.flatMap((stored) =>
    Effect.tryPromise({ try: () => chrome.storage.session.set({ [storage_key]: stored }), catch: message_of }),
  ),
  Effect.retry(Schedule.intersect(Schedule.recurs(2), Schedule.spaced("100 millis"))),
  Effect.mapError((message) => call_error("browser", `the extension couldn't save which tabs agents may use: ${message}`)),
);

export const read_registry = Ref.get(registry);

const save_change = (before: Registry, after: Registry) => {
  const same_entries = Equal.equals(before.entries, after.entries);
  const unchanged = same_entries && Equal.equals(before.activity, after.activity);
  return Effect.as(
    saving.withPermits(1)(
      Effect.zipRight(
        unchanged ? Effect.void : sync_badges(before, after),
        same_entries ? Effect.void : persist_current,
      ),
    ),
    after,
  );
};

export const change_registry = (change: (current: Registry) => Registry) =>
  Effect.map(
    Ref.modify(registry, (current) => {
      const changed = change(current);
      return [[current, changed] as const, changed];
    }),
    ([before, after]) => save_change(before, after),
  );

export const change_registry_when = (change: (current: Registry) => Option.Option<Registry>) =>
  Effect.map(
    Ref.modify(registry, (current) =>
      Option.match(change(current), {
        onNone: () => [Option.none<readonly [Registry, Registry]>(), current] as const,
        onSome: (changed) => [Option.some([current, changed] as const), changed] as const,
      }),
    ),
    Option.map(([before, after]) => save_change(before, after)),
  );

export const update_registry = (change: (current: Registry) => Registry) =>
  Effect.uninterruptible(Effect.flatten(change_registry(change)));

export const tab_exists = (tab: number) =>
  Effect.tryPromise({ try: () => chrome.tabs.get(tab), catch: message_of }).pipe(
    Effect.as(true),
    Effect.catchIf(
      (message) => /No tab with id/i.test(message),
      () => Effect.succeed(false),
    ),
  );

export const restore_registry = Effect.gen(function* () {
  const stored = yield* Effect.tryPromise({ try: () => chrome.storage.session.get(storage_key), catch: message_of });
  const decoded = Schema.decodeUnknownOption(StoredRegistry)(stored[storage_key]);
  const restored = Option.getOrElse(Option.map(decoded, from_stored), () => empty_registry);
  const alive = yield* Effect.filter(Array.fromIterable(HashMap.values(restored.entries)), (entry) =>
    tab_exists(entry.tab).pipe(
      Effect.catchAll((message) =>
        Effect.as(Effect.logWarning(`restore registry: kept t${entry.tab}, Chrome couldn't say if it's open: ${message}`), true),
      ),
    ),
  );
  yield* update_registry(() => from_stored({ entries: alive })).pipe(Effect.mapError((error) => error.message));
}).pipe(Effect.catchAll((message) => Effect.logWarning(`restore registry: ${message}`)));

export const badge_for = (tab: number) =>
  Effect.map(read_registry, (current) => badge_of(current, tab));

export const reapply_badge = (tab: number) =>
  Effect.flatMap(badge_for(tab), (badge) =>
    Match.value(badge).pipe(
      Match.tag("Clear", () => Effect.void),
      Match.orElse(() => apply_badge(tab, badge)),
    ),
  );
