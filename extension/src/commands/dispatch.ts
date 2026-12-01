import { Effect, Match } from "effect";
import { CallError } from "../protocol/call-error.ts";
import { Command } from "../protocol/command.ts";
import { Thread } from "../protocol/frames.ts";
import { Access, on_owned_tab, on_tab } from "./context.ts";
import { handoff } from "./handoff.ts";
import { click, fill, hover, press, scroll, select, type_text } from "./input.ts";
import { navigate } from "./navigate.ts";
import { close, evaluate, history, list_tabs, locate, screenshot, snapshot, wait_for } from "./page.ts";

const read = Access.Read();
const write = (action: string) => Access.Write({ action });

export const run_command = (call: string, thread: Thread, command: Command): Effect.Effect<unknown, CallError> =>
  Match.value(command).pipe(
    Match.tagsExhaustive({
      tabs: () => list_tabs(thread),
      navigate: (navigation) => navigate(call, thread, navigation),
      history: ({ tab, action }) => on_tab(call, thread, tab, read, (context) => history(context, action)),
      close: ({ tab }) => on_owned_tab(call, thread, tab, close),
      snapshot: ({ tab, max_items }) => on_tab(call, thread, tab, read, (context) => snapshot(context, max_items)),
      click: (input) => on_tab(call, thread, input.tab, write("click"), (context) => click(context, input)),
      hover: (input) => on_tab(call, thread, input.tab, read, (context) => hover(context, input)),
      fill: (input) => on_tab(call, thread, input.tab, write("fill"), (context) => fill(context, input)),
      type: (input) => on_tab(call, thread, input.tab, write("type"), (context) => type_text(context, input)),
      press: (input) => on_tab(call, thread, input.tab, write("press"), (context) => press(context, input)),
      select: (input) => on_tab(call, thread, input.tab, write("select"), (context) => select(context, input)),
      scroll: ({ tab, by }) => on_tab(call, thread, tab, read, (context) => scroll(context, by)),
      wait_for: (wait) => on_tab(call, thread, wait.tab, read, (context) => wait_for(context, wait)),
      screenshot: (shot) => on_tab(call, thread, shot.tab, read, (context) => screenshot(context, shot)),
      locate: ({ tab }) => on_tab(call, thread, tab, read, locate),
      eval: ({ tab, expression, document }) =>
        on_tab(call, thread, tab, write("eval"), (context) => evaluate(context, expression, document)),
      handoff: ({ tab, message, timeout_ms }) =>
        on_tab(call, thread, tab, read, (context) => handoff(context, message, timeout_ms)),
    }),
  );
