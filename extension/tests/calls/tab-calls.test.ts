import { Deferred, Effect, Either } from "effect";
import { afterEach, expect, test, vi } from "vitest";
import { forget_tab, refs_of, retire_tab, set_refs } from "../../src/calls/tab-calls.ts";
import { assign, begin_snapshot, empty_refs, lookup } from "../../src/snapshot/refs.ts";

afterEach(() => {
  vi.unstubAllGlobals();
});

test("a failed snapshot save retries before an unchanged counter can skip storage", async () => {
  const saved: Record<string, number> = {};
  const set = vi
    .fn(async (values: Record<string, number>) => {
      Object.assign(saved, values);
    })
    .mockRejectedValueOnce(new Error("storage unavailable"));
  vi.stubGlobal("chrome", { storage: { session: { set, get: async () => saved } } });

  const [ref, visible] = assign(empty_refs, 42);
  await Effect.runPromise(set_refs(7, visible));
  expect(Either.getOrThrow(lookup(await Effect.runPromise(refs_of(7)), ref))).toBe(42);
  await Effect.runPromise(set_refs(7, visible));
  await Effect.runPromise(set_refs(7, begin_snapshot(visible)));
  expect(Either.isLeft(lookup(await Effect.runPromise(refs_of(7)), ref))).toBe(true);
  expect(set).toHaveBeenCalledTimes(2);

  await Effect.runPromise(forget_tab(7));
  const restored = await Effect.runPromise(refs_of(7));
  const [next] = assign(restored, 43);
  expect(next).not.toBe(ref);
});

test("a late storage acknowledgement cannot restore a closed tab's elements", async () => {
  const started = Effect.runSync(Deferred.make<void>());
  const pending = Effect.runSync(Deferred.make<void>());
  const set = () =>
    Effect.runPromise(
      Effect.zipRight(Deferred.succeed(started, undefined), Deferred.await(pending)),
    );
  const session = { set, get: async () => ({}), remove: async () => undefined };
  vi.stubGlobal("chrome", { storage: { session } });

  const [ref, visible] = assign(empty_refs, 42);
  const saving = Effect.runPromise(set_refs(8, visible));
  await Effect.runPromise(Deferred.await(started));
  await Effect.runPromise(retire_tab(8));
  await Effect.runPromise(Deferred.succeed(pending, undefined));
  await saving;

  expect(Either.isLeft(lookup(await Effect.runPromise(refs_of(8)), ref))).toBe(true);
});
