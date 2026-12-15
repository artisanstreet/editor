import { Deferred, Effect, Either, Option } from "effect";
import { beforeAll, expect, test } from "vitest";

type Gate = { held: boolean; reached: () => void; open: Promise<void> };

const gate: Gate = { held: false, reached: () => undefined, open: Promise.resolve() };

const saved = () => (gate.held ? Promise.resolve(gate.reached()).then(() => gate.open) : Promise.resolve());

const listing: Gate = { held: false, reached: () => undefined, open: Promise.resolve() };
const removed: Array<number> = [];

const windows_listed = () =>
  (listing.held ? Promise.resolve(listing.reached()).then(() => listing.open) : Promise.resolve()).then(() => [
    { id: 1, tabs: [{ id: 1, windowId: 1 }, { id: 2, windowId: 1 }] },
  ]);

beforeAll(() => {
  Object.assign(globalThis, {
    chrome: {
      runtime: { getManifest: () => ({ name: "Test extension" }) },
      storage: {
        session: { set: saved, get: async () => ({}), remove: async () => undefined },
        local: { set: async () => undefined, get: async () => ({}), remove: async () => undefined },
      },
      action: { setBadgeText: async () => undefined, setBadgeBackgroundColor: async () => undefined, setTitle: async () => undefined },
      debugger: { detach: async () => undefined },
      windows: { getAll: windows_listed },
      tabs: {
        remove: async (tab: number) => void removed.push(tab),
        create: async () => ({ id: 99 }),
        ungroup: async () => undefined,
      },
    },
  });
});

const hold = (gate: Gate) => {
  const reached = Effect.runSync(Deferred.make<void>());
  const open = Effect.runSync(Deferred.make<void>());
  Object.assign(gate, {
    held: true,
    reached: () => Effect.runSync(Deferred.succeed(reached, undefined)),
    open: Effect.runPromise(Deferred.await(open)),
  });
  return {
    reached: Effect.runPromise(Deferred.await(reached)),
    release: () => {
      gate.held = false;
      Effect.runSync(Deferred.succeed(open, undefined));
    },
  };
};

const hold_saves = () => hold(gate);

const thread = { id: "thread-1", title: "Book the dentist" };

test("a call that arrives while the user takes a tab back is refused, and one already running is stopped", async () => {
  const { take_back } = await import("../../src/tabs/lifecycle.ts");
  const { on_owned_tab } = await import("../../src/commands/context.ts");
  const { lend } = await import("../../src/tabs/registry.ts");
  const { update_registry } = await import("../../src/tabs/store.ts");

  await Effect.runPromise(update_registry((registry) => lend(registry, 5, Date.now())));
  const started = await Effect.runPromise(Deferred.make<void>());
  const running = Effect.runPromise(
    Effect.either(on_owned_tab("c1", thread, "t5", () => Effect.zipRight(Deferred.succeed(started, undefined), Effect.never))),
  );
  await Effect.runPromise(Deferred.await(started));

  const saves = hold_saves();
  const taking = Effect.runPromise(take_back(5, Option.none()));
  await saves.reached;

  const arriving = await Effect.runPromise(
    Effect.either(on_owned_tab("c2", thread, "t5", () => Effect.succeed("ran"))),
  );
  expect(Either.getLeft(arriving).pipe(Option.map((error) => error.kind))).toEqual(Option.some("no_tab"));

  saves.release();
  await taking;
  expect(Either.getLeft(await running).pipe(Option.map((error) => error.kind))).toEqual(Option.some("taken_back"));
});

test("an idle tab the user lends while it is being closed stays open, and an untouched one closes", async () => {
  const { close_if_idle } = await import("../../src/tabs/lifecycle.ts");
  const { AgentTab, add, idle_after_ms, lend } = await import("../../src/tabs/registry.ts");
  const { update_registry } = await import("../../src/tabs/store.ts");
  const agent = (tab: number) =>
    AgentTab.make({
      tab,
      thread: thread.id,
      title: thread.title,
      name: Option.none(),
      allowed_origins: Option.none(),
      read_only: false,
      keep_open: false,
      last_used: 0,
    });
  await Effect.runPromise(update_registry((registry) => add(add(registry, agent(11)), agent(12))));

  const windows = hold(listing);
  const closing = Effect.runPromise(close_if_idle(11, idle_after_ms, []));
  await windows.reached;
  await Effect.runPromise(update_registry((registry) => lend(registry, 11, Date.now())));
  windows.release();
  await closing;
  expect(removed).not.toContain(11);

  await Effect.runPromise(close_if_idle(12, idle_after_ms, []));
  expect(removed).toContain(12);
});
