import { Effect, Either, Match, Option, Schema, pipe } from "effect";
import { send, send_as } from "../cdp/send.ts";
import { Chord, parse_chord } from "../keys/chord.ts";
import { call_error } from "../protocol/call-error.ts";
import { CommandOf, ScrollBy } from "../protocol/command.ts";
import { TabContext, with_page } from "./context.ts";
import { backend_of, click_at, move_to, object_of, reachable_point, viewport_of, with_aftermath } from "./element.ts";

export const click = (context: TabContext, command: CommandOf<"click">) =>
  Effect.gen(function* () {
    const backend = yield* backend_of(context, command.ref);
    const point = yield* reachable_point(context.tab, backend, command.ref);
    const navigated = yield* with_aftermath(context, click_at(context.tab, point, command.button, command.count));
    return yield* with_page(context, { navigated });
  });

export const hover = (context: TabContext, command: CommandOf<"hover">) =>
  Effect.gen(function* () {
    const backend = yield* backend_of(context, command.ref);
    const point = yield* reachable_point(context.tab, backend, command.ref);
    yield* move_to(context.tab, point);
    return yield* with_page(context, { navigated: false });
  });

const FunctionReply = Schema.Struct({ result: Schema.Struct({ value: Schema.optional(Schema.Unknown) }) });

const call_on = (context: TabContext, backend: number, declaration: string, args: ReadonlyArray<unknown> = []) =>
  Effect.gen(function* () {
    const object = yield* object_of(context.tab, backend);
    const reply = yield* send_as(
      context.tab,
      "Runtime.callFunctionOn",
      {
        objectId: object,
        functionDeclaration: declaration,
        arguments: args.map((value) => ({ value })),
        returnByValue: true,
        awaitPromise: true,
        userGesture: true,
      },
      FunctionReply,
    );
    return reply.result.value;
  });

const prepare_field = `function () {
  this.scrollIntoView({ block: "center", inline: "center" });
  const blocked = ["checkbox", "radio", "file", "submit", "button", "image", "reset", "range", "color", "hidden"];
  if (this instanceof HTMLInputElement || this instanceof HTMLTextAreaElement) {
    if (this instanceof HTMLInputElement && blocked.includes(this.type)) return "not_text";
    if (this.disabled || this.readOnly) return "locked";
    this.focus();
    this.select();
    return "ready";
  }
  if (this instanceof HTMLElement && this.isContentEditable) {
    this.focus();
    const range = document.createRange();
    range.selectNodeContents(this);
    const selection = window.getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
    return "ready";
  }
  return "not_text";
}`;

const key_event = (type: "keyDown" | "rawKeyDown" | "keyUp", chord: Chord) => ({
  type,
  modifiers: chord.modifiers,
  key: chord.key.key,
  code: chord.key.code,
  windowsVirtualKeyCode: chord.key.key_code,
  nativeVirtualKeyCode: chord.key.key_code,
  ...(type === "keyUp"
    ? {}
    : Option.match(chord.key.text, {
        onNone: () => ({}),
        onSome: (text) => ({ text, unmodifiedText: text }),
      })),
});

const press_chord = (tab: number, chord: Chord) =>
  pipe(
    send(tab, "Input.dispatchKeyEvent", key_event(Option.isSome(chord.key.text) ? "keyDown" : "rawKeyDown", chord)),
    Effect.zipRight(send(tab, "Input.dispatchKeyEvent", key_event("keyUp", chord))),
  );

const chord_of = (key: string) => Either.match(parse_chord(key), { onLeft: Effect.fail, onRight: Effect.succeed });

export const fill = (context: TabContext, command: CommandOf<"fill">) =>
  Effect.gen(function* () {
    const backend = yield* backend_of(context, command.ref);
    const state = yield* call_on(context, backend, prepare_field);
    yield* Match.value(state).pipe(
      Match.when("ready", () => Effect.void),
      Match.when("locked", () => Effect.fail(call_error("invalid", `${command.ref} is disabled or read-only`))),
      Match.orElse(() => Effect.fail(call_error("invalid", `${command.ref} is not a text field`))),
    );
    const enter = yield* chord_of("Enter");
    const delete_key = yield* chord_of("Delete");
    const navigated = yield* with_aftermath(
      context,
      pipe(
        command.text.length > 0 ? send(context.tab, "Input.insertText", { text: command.text }) : press_chord(context.tab, delete_key),
        Effect.zipRight(command.submit ? press_chord(context.tab, enter) : Effect.void),
      ),
    );
    return yield* with_page(context, { navigated });
  });

export const type_text = (context: TabContext, command: CommandOf<"type">) =>
  Effect.gen(function* () {
    const navigated = yield* with_aftermath(context, send(context.tab, "Input.insertText", { text: command.text }));
    return yield* with_page(context, { navigated });
  });

export const press = (context: TabContext, command: CommandOf<"press">) =>
  Effect.gen(function* () {
    const chord = yield* chord_of(command.key);
    const navigated = yield* with_aftermath(context, press_chord(context.tab, chord));
    return yield* with_page(context, { navigated });
  });

const SelectOutcome = Schema.Union(
  Schema.Struct({ outcome: Schema.Literal("selected"), values: Schema.Array(Schema.String) }),
  Schema.Struct({ outcome: Schema.Literal("not_select") }),
  Schema.Struct({ outcome: Schema.Literal("single") }),
  Schema.Struct({ outcome: Schema.Literal("disabled") }),
  Schema.Struct({ outcome: Schema.Literal("disabled_options"), values: Schema.Array(Schema.String) }),
  Schema.Struct({ outcome: Schema.Literal("missing"), values: Schema.Array(Schema.String) }),
);

const choose_options = `function (values) {
  if (!(this instanceof HTMLSelectElement)) return { outcome: "not_select" };
  if (this.matches(":disabled")) return { outcome: "disabled" };
  const options = Array.from(this.options);
  const picked = values.map((value) =>
    options.find((option) => option.value === value) ??
    options.find((option) => option.label === value || option.text.trim() === value));
  const missing = values.filter((_, index) => !picked[index]);
  if (missing.length > 0) return { outcome: "missing", values: missing };
  if (!this.multiple && picked.length > 1) return { outcome: "single" };
  const unavailable = picked.filter((option) => option.matches(":disabled"));
  if (unavailable.length > 0) return { outcome: "disabled_options", values: unavailable.map((option) => option.value) };
  this.scrollIntoView({ block: "center", inline: "center" });
  this.focus();
  for (const option of options) option.selected = picked.includes(option);
  this.dispatchEvent(new Event("input", { bubbles: true }));
  this.dispatchEvent(new Event("change", { bubbles: true }));
  return { outcome: "selected", values: picked.map((option) => option.value) };
}`;

export const select = (context: TabContext, command: CommandOf<"select">) =>
  Effect.gen(function* () {
    const backend = yield* backend_of(context, command.ref);
    const navigated = yield* with_aftermath(
      context,
      Effect.gen(function* () {
        const raw = yield* call_on(context, backend, choose_options, [command.values]);
        const outcome = yield* Schema.decodeUnknown(SelectOutcome)(raw).pipe(
          Effect.mapError(() => call_error("browser", "selecting options answered unexpectedly")),
        );
        yield* Match.value(outcome).pipe(
          Match.discriminatorsExhaustive("outcome")({
            selected: () => Effect.void,
            not_select: () => Effect.fail(call_error("invalid", `${command.ref} is not a select element`)),
            single: () => Effect.fail(call_error("invalid", `${command.ref} takes only one value`)),
            disabled: () => Effect.fail(call_error("invalid", `${command.ref} is disabled; a person can't change it either`)),
            disabled_options: ({ values }) =>
              Effect.fail(
                call_error(
                  "invalid",
                  `${command.ref} has ${values.map((value) => JSON.stringify(value)).join(", ")} disabled; a person can't pick them either`,
                ),
              ),
            missing: ({ values }) =>
              Effect.fail(
                call_error("invalid", `${command.ref} has no option ${values.map((value) => JSON.stringify(value)).join(", ")}`),
              ),
          }),
        );
      }),
    );
    return yield* with_page(context, { navigated });
  });

export const scroll = (context: TabContext, by: ScrollBy) =>
  Effect.gen(function* () {
    yield* Match.value(by).pipe(
      Match.tagsExhaustive({
        IntoView: ({ ref }) =>
          Effect.gen(function* () {
            const backend = yield* backend_of(context, ref);
            yield* send(context.tab, "DOM.scrollIntoViewIfNeeded", { backendNodeId: backend });
          }),
        Pixels: ({ dy }) =>
          Effect.gen(function* () {
            const viewport = yield* viewport_of(context.tab);
            yield* send(context.tab, "Input.dispatchMouseEvent", {
              type: "mouseWheel",
              x: viewport.cssVisualViewport.clientWidth / 2,
              y: viewport.cssVisualViewport.clientHeight / 2,
              deltaX: 0,
              deltaY: dy,
            });
          }),
      }),
    );
    return yield* with_page(context, { navigated: false });
  });
