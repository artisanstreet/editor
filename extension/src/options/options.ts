import { Effect, Match, Option, Schema, pipe } from "effect";
import { message_of } from "../cdp/send.ts";
import { Pair, Reply, Retry, Unpair } from "../connection/messages.ts";
import { load_settings } from "../connection/settings.ts";
import { mount_code } from "./otp.ts";
import { Connecting, Status, Unpaired, read_status, status_from_change, status_key } from "../connection/status.ts";

const element = <T extends HTMLElement>(id: string) =>
  pipe(
    Option.fromNullable(document.getElementById(id) as T | null),
    Option.getOrThrowWith(() => new Error(`invariant: the options page has #${id}`)),
  );

const title = element<HTMLHeadingElement>("title");
const status_text = element<HTMLSpanElement>("status-text");
const status_detail = element<HTMLParagraphElement>("status-detail");
const unpair_button = element<HTMLButtonElement>("unpair");
const pair_form = element<HTMLFormElement>("pair-form");
const code_input = element<HTMLInputElement>("code");
const connect = element<HTMLButtonElement>("connect");
const set_code = mount_code(element("otp"), code_input, connect, element("code-hint"));
const problem_text = element<HTMLParagraphElement>("problem");
const retry = element<HTMLButtonElement>("retry");

const instructions = "Enter the code from Settings → Browser → Add new in Artisan.";

const show = (status: Status, paired: boolean) => {
  const view = Match.value(status).pipe(
    Match.tagsExhaustive({
      Unpaired: () => ({ state: "Not paired", title: "Pair this browser", detail: instructions }),
      Connecting: () => ({ state: "Connecting…", title: "Connecting to Artisan Editor…", detail: "" }),
      Connected: () => ({
        state: "Connected",
        title: "This browser is paired",
        detail: "Click the toolbar icon to share the current tab or take it back.",
      }),
      Offline: ({ problem, retry_at }) => ({
        state: "Offline",
        title: "Can’t reach Artisan Editor",
        detail: retry_at > 0 ? `${problem}. Trying again shortly.` : problem,
      }),
      Refused: ({ message }) => ({ state: "Not connected", title: "Pair this browser", detail: message }),
    }),
  );
  const refused = status._tag === "Refused";
  status_text.textContent = view.state;
  status_text.classList.toggle("success", status._tag === "Connected");
  status_detail.textContent = view.detail;
  status_detail.classList.toggle("danger", refused);
  title.textContent = view.title;
  retry.hidden = !paired || !refused;
  unpair_button.hidden = !paired && status._tag !== "Connecting" && status._tag !== "Offline";
  unpair_button.textContent = paired ? "Unpair" : "Cancel";
  pair_form.hidden = !refused && status._tag !== "Unpaired";
  status_text.hidden = status._tag === "Unpaired" || status._tag === "Connecting";
  if (status._tag === "Connected") set_code("");
  if (refused && (status.reason === "bad_code" || status.reason === "expired_code")) {
    code_input.focus();
    code_input.select();
  }
};

const ask = (request: unknown) =>
  Effect.tryPromise({ try: () => chrome.runtime.sendMessage(request), catch: message_of }).pipe(
    Effect.flatMap((raw) =>
      Option.match(Schema.decodeUnknownOption(Reply)(raw), {
        onNone: () => Effect.fail("The extension didn't answer."),
        onSome: (reply) =>
          Match.value(reply).pipe(
            Match.tagsExhaustive({
              Done: () => Effect.void,
              Rejected: ({ message }) => Effect.fail(message),
            }),
          ),
      }),
    ),
  );

const problem = (message: string) => {
  problem_text.hidden = message.length === 0;
  problem_text.textContent = message;
};

const run = (effect: Effect.Effect<void, string>) =>
  Effect.runFork(effect.pipe(Effect.catchAll((message) => Effect.sync(() => problem(message)))));

pair_form.addEventListener("submit", (event) => {
  event.preventDefault();
  problem("");
  run(ask(Pair.make({ code: code_input.value })));
});

retry.addEventListener("click", () => {
  problem("");
  run(ask(Retry.make({})));
});

unpair_button.addEventListener("click", () => {
  problem("");
  run(ask(Unpair.make({})));
});

const settings = load_settings.pipe(
  Effect.mapError((error) => `The extension couldn't read its settings. ${error.message}`),
);

const render = (status: Option.Option<Status>) =>
  Effect.gen(function* () {
    const current = yield* settings;
    const paired = Option.isSome(current.pairing);
    show(Option.getOrElse(status, () => paired ? Connecting.make({ address: current.address }) : Unpaired.make({})), paired);
  });

chrome.storage.session.onChanged.addListener((changes) => {
  const change = changes[status_key];
  if (change) run(render(status_from_change(change.newValue)));
});

run(Effect.flatMap(read_status, render));
set_code(new URLSearchParams(location.hash.slice(1)).get("code") ?? "");
