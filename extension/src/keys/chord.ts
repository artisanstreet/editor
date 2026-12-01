import { Array, Data, Either, Match, Option, Record, pipe } from "effect";
import { CallError, call_error } from "../protocol/call-error.ts";

export class Key extends Data.Class<{
  readonly key: string;
  readonly code: string;
  readonly key_code: number;
  readonly text: Option.Option<string>;
}> {}

export class Chord extends Data.Class<{
  readonly modifiers: number;
  readonly key: Key;
}> {}

export const modifier_bits = { alt: 1, ctrl: 2, meta: 4, shift: 8 } as const;

const modifier_names: Record.ReadonlyRecord<string, number> = {
  alt: modifier_bits.alt,
  option: modifier_bits.alt,
  opt: modifier_bits.alt,
  ctrl: modifier_bits.ctrl,
  control: modifier_bits.ctrl,
  meta: modifier_bits.meta,
  cmd: modifier_bits.meta,
  command: modifier_bits.meta,
  super: modifier_bits.meta,
  win: modifier_bits.meta,
  shift: modifier_bits.shift,
};

const named = (key: string, code: string, key_code: number, text?: string) =>
  new Key({ key, code, key_code, text: Option.fromNullable(text) });

const named_keys: Record.ReadonlyRecord<string, Key> = {
  enter: named("Enter", "Enter", 13, "\r"),
  return: named("Enter", "Enter", 13, "\r"),
  tab: named("Tab", "Tab", 9),
  escape: named("Escape", "Escape", 27),
  esc: named("Escape", "Escape", 27),
  backspace: named("Backspace", "Backspace", 8),
  delete: named("Delete", "Delete", 46),
  del: named("Delete", "Delete", 46),
  insert: named("Insert", "Insert", 45),
  space: named(" ", "Space", 32, " "),
  arrowup: named("ArrowUp", "ArrowUp", 38),
  up: named("ArrowUp", "ArrowUp", 38),
  arrowdown: named("ArrowDown", "ArrowDown", 40),
  down: named("ArrowDown", "ArrowDown", 40),
  arrowleft: named("ArrowLeft", "ArrowLeft", 37),
  left: named("ArrowLeft", "ArrowLeft", 37),
  arrowright: named("ArrowRight", "ArrowRight", 39),
  right: named("ArrowRight", "ArrowRight", 39),
  home: named("Home", "Home", 36),
  end: named("End", "End", 35),
  pageup: named("PageUp", "PageUp", 33),
  pagedown: named("PageDown", "PageDown", 34),
  ...Record.fromEntries(
    Array.makeBy(12, (index) => [`f${index + 1}`, named(`F${index + 1}`, `F${index + 1}`, 112 + index)] as const),
  ),
};

const punctuation: Record.ReadonlyRecord<string, readonly [string, number]> = {
  "-": ["Minus", 189],
  "=": ["Equal", 187],
  "[": ["BracketLeft", 219],
  "]": ["BracketRight", 221],
  "\\": ["Backslash", 220],
  ";": ["Semicolon", 186],
  "'": ["Quote", 222],
  ",": ["Comma", 188],
  ".": ["Period", 190],
  "/": ["Slash", 191],
  "`": ["Backquote", 192],
};

const character_key = (character: string, shifted: boolean): Option.Option<Key> =>
  pipe(
    Option.some(character),
    Option.filter((char) => [...char].length === 1),
    Option.map((char) =>
      Match.value(char).pipe(
        Match.when(
          (letter) => /^[a-z]$/i.test(letter),
          (letter) => {
            const typed = shifted ? letter.toUpperCase() : letter.toLowerCase();
            return new Key({
              key: typed,
              code: `Key${letter.toUpperCase()}`,
              key_code: letter.toUpperCase().charCodeAt(0),
              text: Option.some(typed),
            });
          },
        ),
        Match.when(
          (digit) => /^[0-9]$/.test(digit),
          (digit) => new Key({ key: digit, code: `Digit${digit}`, key_code: digit.charCodeAt(0), text: Option.some(digit) }),
        ),
        Match.orElse((other) =>
          pipe(
            Record.get(punctuation, other),
            Option.match({
              onSome: ([code, key_code]) => new Key({ key: other, code, key_code, text: Option.some(other) }),
              onNone: () => new Key({ key: other, code: "", key_code: 0, text: Option.some(other) }),
            }),
          ),
        ),
      ),
    ),
  );

const split_chord = (input: string): ReadonlyArray<string> =>
  input === "+"
    ? ["+"]
    : input.endsWith("++")
      ? [...input.slice(0, -2).split("+"), "+"]
      : input.split("+");

const unknown_key = (input: string, why: string) => call_error("invalid", `cannot press ${JSON.stringify(input)}: ${why}`);

export const parse_chord = (input: string): Either.Either<Chord, CallError> => {
  const parts = split_chord(input.trim()).map((part) => part.trim());
  const key_name = parts.at(-1) ?? "";
  const modifier_parts = parts.slice(0, -1);
  return pipe(
    Either.all(
      modifier_parts.map((part) =>
        Either.fromOption(Record.get(modifier_names, part.toLowerCase()), () => unknown_key(input, `${JSON.stringify(part)} is not a modifier`)),
      ),
    ),
    Either.map((bits) => bits.reduce((all, bit) => all | bit, 0)),
    Either.flatMap((modifiers) =>
      key_name.length === 0
        ? Either.left(unknown_key(input, "no key after the modifiers"))
        : pipe(
            Record.get(named_keys, key_name.toLowerCase()),
            Option.orElse(() => character_key(key_name, (modifiers & modifier_bits.shift) !== 0)),
            Either.fromOption(() => unknown_key(input, `${JSON.stringify(key_name)} is not a key name`)),
            Either.map((key) => new Chord({ modifiers, key: with_modifier_text(key, modifiers) })),
          ),
    ),
  );
};

const with_modifier_text = (key: Key, modifiers: number) =>
  (modifiers & (modifier_bits.ctrl | modifier_bits.alt | modifier_bits.meta)) !== 0 && key.key !== "Enter"
    ? new Key({ ...key, text: Option.none() })
    : key;
