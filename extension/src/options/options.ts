import { Effect, Match, Option, Schema, pipe } from "effect";
import { message_of } from "../cdp/send.ts";
import { Pair, Reply, SetAddress, Unpair } from "../connection/messages.ts";
import { default_browser_name, load_settings } from "../connection/settings.ts";
import { Connecting, Status, Unpaired, read_status, status_from_change, status_key } from "../connection/status.ts";

const element = <T extends HTMLElement>(id: string) =>
  pipe(
    Option.fromNullable(document.getElementById(id) as T | null),
    Option.getOrThrowWith(() => new Error(`invariant: the options page has #${id}`)),
  );

const dot = element<HTMLSpanElement>("status-dot");
const status_text = element<HTMLSpanElement>("status-text");
const status_detail = element<HTMLParagraphElement>("status-detail");
const unpair_button = element<HTMLButtonElement>("unpair");
const pair_section = element<HTMLElement>("pair-section");
const pair_form = element<HTMLFormElement>("pair-form");
const code_input = element<HTMLInputElement>("code");
const name_input = element<HTMLInputElement>("name");
const pair_problem = element<HTMLParagraphElement>("pair-problem");
const address_form = element<HTMLFormElement>("address-form");
const address_input = element<HTMLInputElement>("address");

type Look = { readonly tone: string; readonly text: string; readonly detail: string; readonly wants_pairing: boolean };

const look_of = (status: Status): Look =>
  Match.value(status).pipe(
    Match.tagsExhaustive({
      Unpaired: () => ({ tone: "", text: "Not paired", detail: "Pair this browser to let agents use it.", wants_pairing: true }),
      Connecting: ({ address }) => ({ tone: "warn", text: "Connecting…", detail: `Reaching Forge at ${address}.`, wants_pairing: false }),
      Connected: ({ address, forge_version }) => ({
        tone: "good",
        text: "Connected",
        detail: `Agents can use this browser through Forge ${forge_version} at ${address}.`,
        wants_pairing: false,
      }),
      Offline: ({ problem, retry_at }) => ({
        tone: "warn",
        text: "Offline",
        detail: retry_at > 0 ? `${problem}. Trying again shortly.` : problem,
        wants_pairing: false,
      }),
      Refused: ({ message }) => ({ tone: "bad", text: "Not connected", detail: message, wants_pairing: true }),
    }),
  );

const shown = { status: Unpaired.make({}) as Status, has_key: false };

const render = () => {
  const look = look_of(shown.status);
  dot.className = `dot ${look.tone}`;
  status_text.textContent = look.text;
  status_detail.textContent = look.detail;
  unpair_button.hidden = !shown.has_key && shown.status._tag === "Unpaired";
  unpair_button.textContent = shown.has_key ? "Unpair this browser" : "Cancel pairing";
  pair_section.hidden = shown.has_key && !look.wants_pairing;
};

const show = (status: Status) => {
  shown.status = status;
  render();
};

const learn_key = load_settings.pipe(
  Effect.map((settings) => {
    shown.has_key = Option.isSome(settings.pairing);
    render();
  }),
  Effect.mapError((error) => `The extension couldn't read its settings: ${error.message}`),
);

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

const problem = (message: Option.Option<string>) => {
  pair_problem.hidden = Option.isNone(message);
  pair_problem.textContent = Option.getOrElse(message, () => "");
};

const run = (effect: Effect.Effect<void, string>) =>
  void Effect.runPromise(
    effect.pipe(Effect.catchAll((message) => Effect.sync(() => problem(Option.some(message))))),
  );

pair_form.addEventListener("submit", (event) => {
  event.preventDefault();
  problem(Option.none());
  run(ask(Pair.make({ code: code_input.value, name: name_input.value.trim(), address: address_input.value.trim() })));
});

address_form.addEventListener("submit", (event) => {
  event.preventDefault();
  run(ask(SetAddress.make({ address: address_input.value.trim() })));
});

unpair_button.addEventListener("click", () => run(ask(Unpair.make({}))));

chrome.storage.session.onChanged.addListener((changes) =>
  Option.match(
    Option.flatMap(Option.fromNullable(changes[status_key]), (change) => status_from_change(change.newValue)),
    { onNone: () => undefined, onSome: show },
  ),
);

chrome.storage.local.onChanged.addListener(() => run(learn_key));

run(
  Effect.gen(function* () {
    const settings = yield* load_settings.pipe(
      Effect.mapError((error) => `The extension couldn't read its settings: ${error.message}`),
    );
    shown.has_key = Option.isSome(settings.pairing);
    address_input.value ||= settings.address;
    name_input.value ||= Option.getOrElse(settings.name, default_browser_name);
    const status = yield* read_status;
    show(Option.getOrElse(status, () => (Option.isSome(settings.pairing) ? Connecting.make({ address: settings.address }) : Unpaired.make({}))));
    code_input.value ||= new URLSearchParams(location.hash.slice(1)).get("code") ?? "";
  }),
);
