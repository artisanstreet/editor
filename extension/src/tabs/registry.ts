import { Array, Data, Either, HashMap, Match, Option, Order, Schema, pipe } from "effect";
import { OriginPattern } from "../origins/allowlist.ts";
import { CallError, call_error } from "../protocol/call-error.ts";

export const idle_after_ms = 10 * 60 * 1000;

export const AgentTab = Schema.TaggedStruct("Agent", {
  tab: Schema.Number,
  thread: Schema.String,
  title: Schema.String,
  name: Schema.OptionFromNullOr(Schema.String),
  allowed_origins: Schema.OptionFromNullOr(Schema.Array(OriginPattern)),
  read_only: Schema.Boolean,
  keep_open: Schema.Boolean,
  last_used: Schema.Number,
});
export type AgentTab = typeof AgentTab.Type;

export const LentTab = Schema.TaggedStruct("Lent", {
  tab: Schema.Number,
  bound_to: Schema.OptionFromNullOr(Schema.String),
  last_used: Schema.Number,
});
export type LentTab = typeof LentTab.Type;

export const TabEntry = Schema.Union(AgentTab, LentTab);
export type TabEntry = typeof TabEntry.Type;

export const StoredRegistry = Schema.Struct({ entries: Schema.Array(TabEntry) });

export class Activity extends Data.Class<{
  readonly running: number;
  readonly waiting: boolean;
}> {}

const quiet = new Activity({ running: 0, waiting: false });

export class Registry extends Data.Class<{
  readonly entries: HashMap.HashMap<number, TabEntry>;
  readonly activity: HashMap.HashMap<number, Activity>;
}> {}

export const empty_registry = new Registry({ entries: HashMap.empty(), activity: HashMap.empty() });

export const from_stored = (stored: typeof StoredRegistry.Type) =>
  new Registry({
    entries: HashMap.fromIterable(Array.map(stored.entries, (entry) => [entry.tab, entry] as const)),
    activity: HashMap.empty(),
  });

export const to_stored = (registry: Registry): typeof StoredRegistry.Type => ({
  entries: Array.fromIterable(HashMap.values(registry.entries)),
});

export const handle_of = (tab: number) => `t${tab}`;

const tab_number = (handle: string): Option.Option<number> =>
  pipe(Option.fromNullable(/^t(\d+)$/.exec(handle)?.[1]), Option.map(Number));

export const named = (registry: Registry, thread: string, name: string): Option.Option<AgentTab> =>
  pipe(
    Array.fromIterable(HashMap.values(registry.entries)),
    Array.findFirst(
      (entry): entry is AgentTab =>
        Schema.is(AgentTab)(entry) && entry.thread === thread && Option.contains(entry.name, name),
    ),
  );

export const usable_by = (entry: TabEntry, thread: string): boolean =>
  Match.value(entry).pipe(
    Match.tagsExhaustive({
      Agent: (agent) => agent.thread === thread,
      Lent: (lent) => Option.match(lent.bound_to, { onNone: () => true, onSome: (bound) => bound === thread }),
    }),
  );

export const claim = (registry: Registry, tab: number, thread: string) =>
  new Registry({
    ...registry,
    entries: HashMap.modify(registry.entries, tab, (entry) =>
      Match.value(entry).pipe(
        Match.tagsExhaustive({
          Agent: (agent): TabEntry => agent,
          Lent: (lent): TabEntry =>
            Option.isSome(lent.bound_to) ? lent : LentTab.make({ ...lent, bound_to: Option.some(thread) }),
        }),
      ),
    ),
  });

export const resolve = (registry: Registry, thread: string, handle: string): Either.Either<TabEntry, CallError> =>
  pipe(
    tab_number(handle),
    Option.flatMap((tab) => HashMap.get(registry.entries, tab)),
    Option.orElse(() => named(registry, thread, handle)),
    Either.fromOption(() => call_error("no_tab", `${handle} is not an open tab; use tabs or navigate to open one`)),
    Either.filterOrLeft(
      (entry) => usable_by(entry, thread),
      () => call_error("not_yours", `${handle} belongs to another thread, or was lent to another one`),
    ),
  );

export const get = (registry: Registry, tab: number) => HashMap.get(registry.entries, tab);

export const activity = (registry: Registry, tab: number) =>
  Option.getOrElse(HashMap.get(registry.activity, tab), () => quiet);

export const add = (registry: Registry, entry: TabEntry) =>
  new Registry({ ...registry, entries: HashMap.set(registry.entries, entry.tab, entry) });

export const remove = (registry: Registry, tab: number) =>
  new Registry({
    entries: HashMap.remove(registry.entries, tab),
    activity: HashMap.remove(registry.activity, tab),
  });

export const touch = (registry: Registry, tab: number, now: number) =>
  new Registry({
    ...registry,
    entries: HashMap.modify(registry.entries, tab, (entry) => ({ ...entry, last_used: now })),
  });

const set_activity = (registry: Registry, tab: number, change: (current: Activity) => Activity) =>
  HashMap.has(registry.entries, tab)
    ? new Registry({ ...registry, activity: HashMap.set(registry.activity, tab, change(activity(registry, tab))) })
    : registry;

export const begin_call = (registry: Registry, tab: number, now: number) =>
  set_activity(touch(registry, tab, now), tab, (current) => new Activity({ ...current, running: current.running + 1 }));

export const end_call = (registry: Registry, tab: number, now: number) =>
  set_activity(touch(registry, tab, now), tab, (current) =>
    new Activity({ ...current, running: Math.max(0, current.running - 1) }),
  );

export const set_waiting = (registry: Registry, tab: number, waiting: boolean) =>
  set_activity(registry, tab, (current) => new Activity({ ...current, waiting }));

export const lend = (registry: Registry, tab: number, now: number) =>
  add(registry, LentTab.make({ tab, bound_to: Option.none(), last_used: now }));

export const adopt_popup = (registry: Registry, opener: number, tab: number, now: number): Option.Option<AgentTab> =>
  pipe(
    get(registry, opener),
    Option.filter(Schema.is(AgentTab)),
    Option.filter(() => !HashMap.has(registry.entries, tab)),
    Option.map((parent) => AgentTab.make({ ...parent, tab, name: Option.none(), last_used: now })),
  );

const idle =
  (registry: Registry, now: number, in_view: ReadonlyArray<number>) => (entry: AgentTab) => {
    const current = activity(registry, entry.tab);
    return (
      !entry.keep_open &&
      !in_view.includes(entry.tab) &&
      current.running === 0 &&
      !current.waiting &&
      now - entry.last_used >= idle_after_ms
    );
  };

export const is_idle = (
  registry: Registry,
  tab: number,
  now: number,
  in_view: ReadonlyArray<number>,
) =>
  pipe(
    get(registry, tab),
    Option.filter(Schema.is(AgentTab)),
    Option.exists(idle(registry, now, in_view)),
  );

export const idle_tabs = (registry: Registry, now: number, in_view: ReadonlyArray<number>): ReadonlyArray<number> =>
  pipe(
    Array.fromIterable(HashMap.values(registry.entries)),
    Array.filter(Schema.is(AgentTab)),
    Array.filter(idle(registry, now, in_view)),
    Array.map((entry) => entry.tab),
  );

export const visible_to = (registry: Registry, thread: string): ReadonlyArray<TabEntry> =>
  pipe(
    Array.fromIterable(HashMap.values(registry.entries)),
    Array.filter((entry) => usable_by(entry, thread)),
    Array.sort(Order.mapInput(Order.number, (entry: TabEntry) => entry.tab)),
  );

export type Badge = Data.TaggedEnum<{
  Clear: {};
  On: {};
  Run: {};
  Wait: {};
}>;
export const Badge = Data.taggedEnum<Badge>();

export const badge_of = (registry: Registry, tab: number): Badge =>
  pipe(
    get(registry, tab),
    Option.match({
      onNone: () => Badge.Clear(),
      onSome: (entry) =>
        Match.value({ activity: activity(registry, tab), entry }).pipe(
          Match.when({ activity: { waiting: true } }, () => Badge.Wait()),
          Match.when(({ activity }) => activity.running > 0, () => Badge.Run()),
          Match.when(({ entry }) => Schema.is(LentTab)(entry), () => Badge.On()),
          Match.orElse(() => Badge.Clear()),
        ),
    }),
  );
