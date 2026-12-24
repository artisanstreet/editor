import { Effect, Either, Option } from "effect";
import { describe, expect, it } from "vite-plus/test";
import { decode, destination, thread, watching } from "../../src/web/push.ts";

const tag = "mch_1|thread-1";
const text = (route: string) =>
  JSON.stringify({
    title: "Artisan Editor",
    body: "An agent needs your answer.",
    tag: route,
  });

const open = {
  path: "mch_1/thread-1",
  visibilityState: "visible",
} as const;
const hidden = { ...open, visibilityState: "hidden" } as const;
const elsewhere = { ...open, path: "mch_2/thread-1" } as const;

describe("opening a push notification", () => {
  it("routes only a valid computer and thread, without additional parameters", () => {
    const message = Effect.runSync(decode(text(tag)));
    expect(thread(message.tag)).toEqual(Option.some("mch_1/thread-1"));
    for (const invalid of ["mch_1|a&oauth=wrong", "mch_1|b#page", "wrong", "mch_1|a/b", "|a"]) {
      expect(Either.isLeft(Effect.runSync(Effect.either(decode(text(invalid)))))).toBe(true);
      expect(thread(invalid)).toEqual(Option.none());
    }
  });

  it("alerts for hidden or unrelated threads but stays quiet when already being read", () => {
    expect(watching([hidden, elsewhere], tag)).toBe(false);
    expect(watching([elsewhere, open], tag)).toBe(true);
    expect(watching([], tag)).toBe(false);
  });

  it("brings back the matching tab before reusing another visible tab", () => {
    const path = "mch_1/thread-1";
    expect(destination([elsewhere, hidden], path)).toBe(hidden);
    expect(destination([hidden, elsewhere], "mch_3/thread-1")).toBe(elsewhere);
    expect(destination([], path)).toBeUndefined();
  });
});
