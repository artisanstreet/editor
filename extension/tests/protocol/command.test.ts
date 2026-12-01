import { Either, Option } from "effect";
import { describe, expect, test } from "vitest";
import { decode_command } from "../../src/protocol/command.ts";

describe("commands", () => {
  test("defaults fill in for omitted options", () => {
    const command = Either.getOrThrow(decode_command({ op: "navigate", url: "https://example.com" }));
    expect(command).toEqual({
      _tag: "navigate",
      url: "https://example.com",
      tab: Option.none(),
      name: Option.none(),
      allowed_origins: Option.none(),
      read_only: false,
      keep_open: false,
    });
    expect(Either.getOrThrow(decode_command({ op: "snapshot", tab: "t1" }))).toEqual({ _tag: "snapshot", tab: "t1", max_items: 400 });
  });

  test("scroll takes exactly one of ref or dy", () => {
    expect(Either.getOrThrow(decode_command({ op: "scroll", tab: "t1", dy: 300 }))).toEqual({
      _tag: "scroll",
      tab: "t1",
      by: { _tag: "Pixels", dy: 300 },
    });
    expect(Either.getOrThrow(decode_command({ op: "scroll", tab: "t1", ref: "e4" }))).toEqual({
      _tag: "scroll",
      tab: "t1",
      by: { _tag: "IntoView", ref: "e4" },
    });
    expect(Either.isLeft(decode_command({ op: "scroll", tab: "t1" }))).toBe(true);
    expect(Either.isLeft(decode_command({ op: "scroll", tab: "t1", ref: "e4", dy: 2 }))).toBe(true);
  });

  test("wait_for takes exactly one target and caps the timeout", () => {
    expect(Either.getOrThrow(decode_command({ op: "wait_for", tab: "t1", text: "Saved", gone: true }))).toEqual({
      _tag: "wait_for",
      tab: "t1",
      target: { _tag: "Text", text: "Saved" },
      gone: true,
      timeout_ms: 10_000,
    });
    expect(Either.isLeft(decode_command({ op: "wait_for", tab: "t1", text: "a", url: "b" }))).toBe(true);
    expect(Either.isLeft(decode_command({ op: "wait_for", tab: "t1", text: "a", timeout_ms: 60_001 }))).toBe(true);
  });

  test("out of range or unknown commands are rejected with a readable reason", () => {
    expect(Either.isLeft(decode_command({ op: "click", tab: "t1", ref: "e1", count: 4 }))).toBe(true);
    const unknown = decode_command({ op: "teleport", tab: "t1" });
    expect(Either.isLeft(unknown)).toBe(true);
    expect(Either.getLeft(unknown).pipe(Option.getOrThrow)).toContain("teleport");
  });
});
