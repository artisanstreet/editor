import { Array, Data, Match, Option } from "effect";
import { normalised_code } from "../connection/keys.ts";

const length = 8;

type Entry = Data.TaggedEnum<{
  Incomplete: {};
  Complete: {};
  Invalid: { readonly problem: string };
}>;

export const Entry = Data.taggedEnum<Entry>();

export const edit_code = (value: string, cursor: number) => {
  const characters = normalised_code(value);
  const state = Match.value(characters).pipe(
    Match.when((text) => text.length > length, () => Entry.Invalid({ problem: "Paste only the eight characters shown in Artisan." })),
    Match.when((text) => /[01IO]/.test(text), () => Entry.Invalid({ problem: "Pairing codes don’t use I, O, 0 or 1." })),
    Match.when((text) => text.length === length, () => Entry.Complete()),
    Match.orElse(() => Entry.Incomplete()),
  );
  const code = characters.length > length ? "" : characters;
  const position = Math.min(normalised_code(value.slice(0, cursor)).length, code.length);
  return { code, position, state };
};

export const mount_code = (field: HTMLElement, input: HTMLInputElement, button: HTMLButtonElement, hint: HTMLElement) => {
  const cell = (class_name: string, text = "") => {
    const span = document.createElement("span");
    span.className = class_name;
    span.setAttribute("aria-hidden", "true");
    span.textContent = text;
    field.append(span);
    return span;
  };
  const cells = Array.makeBy(length, (index) => {
    if (index === length / 2) cell("description", "–");
    return cell("well outlined");
  });

  const selection = () => {
    const start = input.selectionStart ?? 0;
    const end = input.selectionEnd ?? start;
    cells.forEach((span, index) => {
      span.classList.toggle("current", start === end && index === Math.min(start, length - 1));
      span.classList.toggle("selected", index >= start && index < end);
    });
  };

  const show = (value: string, cursor: number) => {
    const { code, position, state } = edit_code(value, cursor);
    if (value !== code || input.value !== code) {
      input.value = code;
      input.setSelectionRange(position, position);
    }
    cells.forEach((span, index) => { span.textContent = code[index] ?? ""; });
    selection();
    const problem = Entry.$is("Invalid")(state) ? state.problem : "";
    button.disabled = !Entry.$is("Complete")(state);
    input.setCustomValidity(problem);
    input.setAttribute("aria-invalid", String(problem.length > 0));
    hint.hidden = problem.length === 0;
    hint.textContent = problem;
  };

  input.addEventListener("selectionchange", selection);
  input.addEventListener("focus", selection);
  input.addEventListener("input", () => show(input.value, input.selectionStart ?? input.value.length));
  input.addEventListener("beforeinput", (event) => {
    const at = input.selectionStart;
    if (event.inputType !== "insertText" || input.value.length !== length || at === null || at !== input.selectionEnd) return;
    event.preventDefault();
    if (at === length || !event.data || normalised_code(event.data).length !== 1) return;
    show(input.value.slice(0, at) + event.data + input.value.slice(at + 1), at + 1);
    input.setSelectionRange(at + 1, at + 1);
  });
  input.addEventListener("paste", (event) => {
    const pasted = normalised_code(event.clipboardData?.getData("text") ?? "");
    if (pasted.length < length) return;
    event.preventDefault();
    show(pasted, length);
  });
  input.addEventListener("pointerdown", (event) => {
    if (event.button !== 0) return;
    event.preventDefault();
    input.focus();
    const start = Array.findFirstIndex(cells, (span) => event.clientX <= span.getBoundingClientRect().right).pipe(
      Option.getOrElse(() => length),
    );
    input.setSelectionRange(start, start + 1);
    selection();
  });
  input.addEventListener("dblclick", () => input.select());

  return (code: string) => show(code, code.length);
};
