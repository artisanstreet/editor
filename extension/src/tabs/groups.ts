import { Effect, Option, Schema, pipe } from "effect";
import { message_of } from "../cdp/send.ts";
import { Thread } from "../protocol/frames.ts";

const storage_key = "groups";

const Groups = Schema.Record({ key: Schema.String, value: Schema.Number });

type Colour = `${chrome.tabGroups.Color}`;

const colours: ReadonlyArray<Colour> = ["blue", "red", "yellow", "green", "pink", "purple", "cyan", "orange"];

export const colour_for = (thread: string): Colour => {
  const hash = [...thread].reduce((acc, char) => Math.imul(acc ^ char.charCodeAt(0), 16777619) >>> 0, 2166136261);
  return colours[hash % colours.length] ?? "blue";
};

const chrome_call = <A>(run: () => Promise<A>) => Effect.tryPromise({ try: run, catch: message_of });

const load_groups = chrome_call(() => chrome.storage.session.get(storage_key)).pipe(
  Effect.map((stored) =>
    Option.getOrElse(Schema.decodeUnknownOption(Groups)(stored[storage_key]), (): typeof Groups.Type => ({})),
  ),
);

const save_group = (key: string, group: number) =>
  Effect.flatMap(load_groups, (groups) =>
    chrome_call(() => chrome.storage.session.set({ [storage_key]: { ...groups, [key]: group } })),
  );

const existing_group = (key: string, window: number) =>
  pipe(
    load_groups,
    Effect.map((groups) => Option.fromNullable(groups[key])),
    Effect.flatMap(
      Option.match({
        onNone: () => Effect.succeed(Option.none<number>()),
        onSome: (group) =>
          chrome_call(() => chrome.tabGroups.get(group)).pipe(
            Effect.map((found) => (found.windowId === window ? Option.some(found.id) : Option.none())),
            Effect.catchAll(() => Effect.succeed(Option.none<number>())),
          ),
      }),
    ),
  );

const collapse_unless_active = (group: number) =>
  Effect.gen(function* () {
    const info = yield* chrome_call(() => chrome.tabGroups.get(group));
    const [active] = yield* chrome_call(() => chrome.tabs.query({ active: true, windowId: info.windowId }));
    yield* active?.groupId === group
      ? Effect.void
      : Effect.asVoid(chrome_call(() => chrome.tabGroups.update(group, { collapsed: true })));
  });

const grouping = Effect.unsafeMakeSemaphore(1);

export const place_in_group = (tab: number, thread: Thread) =>
  grouping.withPermits(1)(Effect.gen(function* () {
    const info = yield* chrome_call(() => chrome.tabs.get(tab));
    const key = `${thread.id}:${info.windowId}`;
    const found = yield* existing_group(key, info.windowId);
    const group = yield* Option.match(found, {
      onSome: (groupId) => chrome_call(() => chrome.tabs.group({ groupId, tabIds: [tab] })),
      onNone: () => chrome_call(() => chrome.tabs.group({ tabIds: [tab], createProperties: { windowId: info.windowId } })),
    });
    yield* chrome_call(() =>
      chrome.tabGroups.update(group, { title: thread.title.trim() || "Artisan", color: colour_for(thread.id) }),
    );
    yield* save_group(key, group);
    yield* collapse_unless_active(group);
  })).pipe(Effect.catchAll((message) => Effect.logWarning(`group t${tab}: ${message}`)));

const group_of = (tab: number) =>
  chrome_call(() => chrome.tabs.get(tab)).pipe(
    Effect.map((info) => Option.some(info.groupId).pipe(Option.filter((group) => group !== chrome.tabGroups.TAB_GROUP_ID_NONE))),
  );

export const expand_group_of = (tab: number) =>
  pipe(
    group_of(tab),
    Effect.flatMap(
      Option.match({
        onNone: () => Effect.void,
        onSome: (group) => Effect.asVoid(chrome_call(() => chrome.tabGroups.update(group, { collapsed: false }))),
      }),
    ),
    Effect.catchAll((message) => Effect.logDebug(`expand group of t${tab}: ${message}`)),
  );

export const collapse_group_of = (tab: number) =>
  pipe(
    group_of(tab),
    Effect.flatMap(Option.match({ onNone: () => Effect.void, onSome: collapse_unless_active })),
    Effect.catchAll((message) => Effect.logDebug(`collapse group of t${tab}: ${message}`)),
  );

export const ungroup = (tab: number) =>
  chrome_call(() => chrome.tabs.ungroup(tab)).pipe(Effect.catchAll((message) => Effect.logDebug(`ungroup t${tab}: ${message}`)));
