import { Effect, Either, Match, Option, Schema, pipe } from "effect";
import { message_of } from "../cdp/send.ts";
import { Pair, Reply, SetAddress, Unpair } from "../connection/messages.ts";
import { load_settings, socket_url } from "../connection/settings.ts";
import { mount_code } from "./otp.ts";
import { Connecting, Status, Unpaired, read_status, status_from_change, status_key } from "../connection/status.ts";

const element = <T extends HTMLElement>(id: string) =>
  pipe(
    Option.fromNullable(document.getElementById(id) as T | null),
    Option.getOrThrowWith(() => new Error(`invariant: the options page has #${id}`)),
  );

const title = element<HTMLHeadingElement>("title");
const access = element<HTMLParagraphElement>("access");
const status_text = element<HTMLSpanElement>("status-text");
const status_detail = element<HTMLParagraphElement>("status-detail");
const unpair_button = element<HTMLButtonElement>("unpair");
const pair_form = element<HTMLFormElement>("pair-form");
const code_input = element<HTMLInputElement>("code");
const connect = element<HTMLButtonElement>("connect");
const set_code = mount_code(element("otp"), code_input, connect, element("code-hint"));
const problem_text = element<HTMLParagraphElement>("problem");
const forge = element<HTMLDetailsElement>("forge");
const address_detail = element<HTMLParagraphElement>("address-detail");
const address_form = element<HTMLFormElement>("address-form");
const address_input = element<HTMLInputElement>("address");

const instructions = "In Artisan, open Settings → Browser and choose Add new. Enter the code here.";

const show = (status: Status, paired: boolean) => {
  const view = Match.value(status).pipe(
    Match.tagsExhaustive({
      Unpaired: () => ({ state: "Not paired", title: "Pair this browser", detail: instructions }),
      Connecting: ({ address }) => ({ state: "Connecting…", title: "Connecting to Forge", detail: address }),
      Connected: () => ({
        state: "Connected",
        title: "This browser is paired",
        detail: "Agents open background tabs grouped by thread. Click the Artisan extension to share the current tab or take it back.",
      }),
      Offline: ({ problem, retry_at }) => ({
        state: "Offline",
        title: "Can’t reach Forge",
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
  address_detail.textContent = paired
    ? "Changing the address unpairs this browser."
    : "Use the address shown with the code if it differs from the default.";
  unpair_button.hidden = !paired && status._tag !== "Connecting" && status._tag !== "Offline";
  unpair_button.textContent = paired ? "Unpair" : "Cancel";
  pair_form.hidden = !refused && status._tag !== "Unpaired";
  access.hidden = pair_form.hidden;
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

const submit = (form: HTMLFormElement, request: () => Effect.Effect<void, string>) =>
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    problem("");
    run(Either.match(socket_url(address_input.value), { onLeft: Effect.fail, onRight: request }));
  });

submit(pair_form, () => ask(Pair.make({ code: code_input.value, address: address_input.value.trim() })));
submit(address_form, () =>
  ask(SetAddress.make({ address: address_input.value.trim() })).pipe(
    Effect.tap(() => Effect.sync(() => {
      forge.open = false;
      if (!pair_form.hidden) code_input.focus();
    })),
  ),
);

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
    address_input.value ||= current.address;
    show(Option.getOrElse(status, () => paired ? Connecting.make({ address: current.address }) : Unpaired.make({})), paired);
  });

chrome.storage.session.onChanged.addListener((changes) => {
  const change = changes[status_key];
  if (change) run(render(status_from_change(change.newValue)));
});

run(Effect.flatMap(read_status, render));
set_code(new URLSearchParams(location.hash.slice(1)).get("code") ?? "");
