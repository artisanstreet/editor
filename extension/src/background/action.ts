import { Effect, Match, Option, pipe } from "effect";
import { message_of } from "../cdp/send.ts";
import { load_settings } from "../connection/settings.ts";
import { unreachable_url } from "../cdp/attach.ts";
import { take_back } from "../tabs/lifecycle.ts";
import { get, lend } from "../tabs/registry.ts";
import { read_registry, show_refusal, update_registry } from "../tabs/store.ts";

const lend_tab = (tab: number, url: string) =>
  unreachable_url(url)
    ? show_refusal(tab, "browser pages, the Web Store and other extensions can't be lent")
    : update_registry((registry) => lend(registry, tab, Date.now()));

const open_options = Effect.tryPromise({ try: () => chrome.runtime.openOptionsPage(), catch: message_of }).pipe(
  Effect.catchAll((message) => Effect.logWarning(`open the options page: ${message}`)),
);

export const action_clicked = (tab: chrome.tabs.Tab) =>
  pipe(
    Option.fromNullable(tab.id),
    Option.match({
      onNone: () => Effect.void,
      onSome: (id) =>
        Effect.gen(function* () {
          const registered = Option.isSome(get(yield* read_registry, id));
          const paired = Option.isSome((yield* load_settings).pairing);
          yield* Match.value({ registered, paired }).pipe(
            Match.when({ registered: true }, () => take_back(id, Option.none())),
            Match.when({ paired: true }, () => lend_tab(id, tab.url ?? "")),
            Match.orElse(() => open_options),
          );
        }),
    }),
  );
