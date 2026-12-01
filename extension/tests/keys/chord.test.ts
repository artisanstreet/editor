import { Either, Option } from "effect";
import { describe, expect, test } from "vitest";
import { modifier_bits, parse_chord } from "../../src/keys/chord.ts";

const chord = (input: string) => Either.getOrThrow(parse_chord(input));

describe("key chords", () => {
  test("named keys carry their DOM key, code and virtual key code", () => {
    expect(chord("Enter")).toMatchObject({ modifiers: 0, key: { key: "Enter", code: "Enter", key_code: 13, text: Option.some("\r") } });
    expect(chord("escape")).toMatchObject({ key: { key: "Escape", key_code: 27, text: Option.none() } });
    expect(chord("F5")).toMatchObject({ key: { key: "F5", code: "F5", key_code: 116 } });
  });

  test("modifiers combine and suppress typed text", () => {
    const select_all = chord("ctrl+a");
    expect(select_all.modifiers).toBe(modifier_bits.ctrl);
    expect(select_all.key).toMatchObject({ key: "a", code: "KeyA", key_code: 65, text: Option.none() });
    expect(chord("Control+Shift+ArrowLeft").modifiers).toBe(modifier_bits.ctrl | modifier_bits.shift);
    expect(chord("cmd+alt+k").modifiers).toBe(modifier_bits.meta | modifier_bits.alt);
  });

  test("shift changes the typed character", () => {
    expect(chord("shift+a").key).toMatchObject({ key: "A", text: Option.some("A") });
    expect(chord("shift+Tab")).toMatchObject({ modifiers: modifier_bits.shift, key: { key: "Tab", key_code: 9 } });
  });

  test("the plus key itself can be pressed", () => {
    expect(chord("+").key).toMatchObject({ key: "+", text: Option.some("+") });
    expect(chord("ctrl++")).toMatchObject({ modifiers: modifier_bits.ctrl, key: { key: "+" } });
  });

  test("unknown keys and modifiers are invalid", () => {
    for (const input of ["", "ctrl+", "hyper+a", "Enterr", "ctrl+shift"]) {
      const parsed = parse_chord(input);
      expect(Either.isLeft(parsed), input).toBe(true);
    }
  });
});
