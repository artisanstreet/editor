import { Cause, Effect, Either, Match, Option, Schema, pipe } from "effect";
import { CdpEvent, publish } from "../cdp/events.ts";
import { connection_loop, kick, request_pairing } from "../connection/client.ts";
import { Done, Rejected, Request } from "../connection/messages.ts";
import { StorageError, drop_any_pending_pair, load_settings, save_address, socket_url } from "../connection/settings.ts";
import { publish_status, Unpaired } from "../connection/status.ts";
import { lock_for } from "../calls/tab-calls.ts";
import { CallError } from "../protocol/call-error.ts";
import { ensure_attached, page_info } from "../cdp/attach.ts";
import { request_paused } from "../origins/intercept.ts";
import { allows } from "../origins/allowlist.ts";
import { place_in_group } from "../tabs/groups.ts";
import { close_if_idle, close_tab, debugger_cancelled, end_pairing, every_step, tab_closed } from "../tabs/lifecycle.ts";
import { OriginPattern } from "../origins/allowlist.ts";
import { adopt_popup, add, idle_tabs, touch } from "../tabs/registry.ts";
import { message_of } from "../cdp/send.ts";
import { read_registry, reapply_badge, restore_registry, update_registry } from "../tabs/store.ts";
import { action_clicked } from "./action.ts";

const sweep_alarm = "artisan-sweep";

const run = (label: string, effect: Effect.Effect<unknown, unknown>) =>
  Effect.runFork(
    effect.pipe(Effect.catchAllCause((cause) => Effect.logError(`${label}: ${Cause.pretty(cause)}`))),
  );

const restored = Effect.runPromise(restore_registry);

const after_restore = (label: string, effect: Effect.Effect<unknown, unknown>) =>
  run(label, Effect.zipRight(Effect.promise(() => restored), effect));

const tabs_in_view = Effect.tryPromise({
  try: () => chrome.tabs.query({ active: true, lastFocusedWindow: true }),
  catch: message_of,
}).pipe(Effect.map((tabs) => tabs.flatMap((tab) => (tab.id === undefined ? [] : [tab.id]))));

const sweep = Effect.gen(function* () {
  const in_view = yield* tabs_in_view;
  const registry = yield* read_registry;
  yield* Effect.forEach(
    idle_tabs(registry, Date.now(), in_view),
    (tab) =>
      Effect.flatMap(lock_for(tab), (lock) => lock.withPermits(1)(close_if_idle(tab, Date.now(), in_view))).pipe(
        Effect.catchAll((error) => Effect.logWarning(`close idle tab t${tab}: ${error.message}`)),
      ),
    { discard: true },
  );
}).pipe(Effect.catchAll((message) => Effect.logWarning(`idle sweep skipped: Chrome couldn't say which tabs are in view: ${message}`)));

const used_by_the_user = (tab: number) => update_registry((current) => touch(current, tab, Date.now()));

const inside = (patterns: ReadonlyArray<OriginPattern>, url: string) =>
  url === "about:blank" || url === "" || allows(patterns, url);

const guarded_popup_ready = (tab: number, url: string, patterns: ReadonlyArray<OriginPattern>) =>
  inside(patterns, url)
    ? Effect.gen(function* () {
        yield* ensure_attached(tab, true);
        const live = yield* page_info(tab);
        return inside(patterns, live.url);
      })
    : Effect.succeed(false);

const adopt = (details: chrome.webNavigation.WebNavigationSourceCallbackDetails) =>
  Effect.gen(function* () {
    const registry = yield* read_registry;
    yield* Option.match(adopt_popup(registry, details.sourceTabId, details.tabId, Date.now()), {
      onNone: () => Effect.void,
      onSome: (entry) =>
        Effect.gen(function* () {
          const ready = yield* Option.match(entry.allowed_origins, {
            onNone: () => Effect.succeed(true),
            onSome: (patterns) =>
              guarded_popup_ready(details.tabId, details.url, patterns).pipe(
                Effect.catchAll((error) =>
                  Effect.as(Effect.logWarning(`guard popup t${details.tabId}: ${error.message}`), false),
                ),
              ),
          });
          yield* ready
            ? Effect.zipRight(
                update_registry((current) => add(current, entry)),
                place_in_group(details.tabId, { id: entry.thread, title: entry.title }),
              )
            : close_tab(details.tabId);
        }),
    });
  });

const handle_request = (raw: unknown) =>
  Option.match(Schema.decodeUnknownOption(Request)(raw), {
    onNone: () => Effect.succeed(Rejected.make({ message: "That isn't a request the extension reads." })),
    onSome: (request) =>
      Match.value(request).pipe(
        Match.tagsExhaustive({
          Pair: (pair) =>
            pipe(
              request_pairing(pair),
              Effect.as(Done.make({})),
              Effect.catchAll((error) => Effect.succeed(Rejected.make({ message: error.message }))),
            ),
          Unpair: () =>
            pipe(
              every_step<CallError | StorageError, never>([end_pairing, drop_any_pending_pair]),
              Effect.zipRight(publish_status(Unpaired.make({}))),
              Effect.ensuring(kick),
              Effect.as(Done.make({})),
              Effect.catchAll((error) => Effect.succeed(Rejected.make({ message: error.message }))),
            ),
          SetAddress: ({ address }) =>
            Either.match(socket_url(address), {
              onLeft: (problem) => Effect.succeed(Rejected.make({ message: problem })),
              onRight: () =>
                pipe(
                  load_settings,
                  Effect.flatMap((current) => (current.address === address ? Effect.void : end_pairing)),
                  Effect.zipRight(drop_any_pending_pair),
                  Effect.zipRight(save_address(address)),
                  Effect.ensuring(kick),
                  Effect.as(Done.make({})),
                  Effect.catchAll((error) => Effect.succeed(Rejected.make({ message: error.message }))),
                ),
            }),
        }),
      ),
  });

chrome.debugger.onEvent.addListener((source, method, params) =>
  Option.match(Option.fromNullable(source.tabId), {
    onNone: () => undefined,
    onSome: (tab) =>
      method === "Fetch.requestPaused"
        ? void after_restore(`t${tab} paused request`, request_paused(tab, params))
        : publish(new CdpEvent({ tab, method, params })),
  }),
);

chrome.debugger.onDetach.addListener((source, reason) =>
  Option.match(Option.fromNullable(source.tabId), {
    onNone: () => undefined,
    onSome: (tab) =>
      void after_restore(
        `t${tab} detached`,
        reason === "canceled_by_user" ? debugger_cancelled(tab) : tab_closed(tab),
      ),
  }),
);

chrome.tabs.onRemoved.addListener((tab) => void after_restore(`t${tab} closed`, tab_closed(tab)));

chrome.tabs.onUpdated.addListener((tab, change) => {
  change.url === undefined ? undefined : void after_restore(`t${tab} navigated`, used_by_the_user(tab));
  change.status === "complete" ? void after_restore(`t${tab} badge`, reapply_badge(tab)) : undefined;
});

chrome.tabs.onActivated.addListener(({ tabId }) => void after_restore(`t${tabId} activated`, used_by_the_user(tabId)));

chrome.action.onClicked.addListener((tab) => void after_restore("toolbar button", action_clicked(tab)));

chrome.webNavigation.onCreatedNavigationTarget.addListener(
  (details) => void after_restore(`t${details.tabId} popup`, adopt(details)),
);

chrome.alarms.onAlarm.addListener((alarm) =>
  alarm.name === sweep_alarm ? void after_restore("idle sweep", sweep) : undefined,
);

const one_request_at_a_time = Effect.unsafeMakeSemaphore(1);

chrome.runtime.onMessage.addListener((message, _sender, respond) => {
  void Effect.runPromise(one_request_at_a_time.withPermits(1)(handle_request(message))).then(respond);
  return true;
});

chrome.runtime.onInstalled.addListener((details) =>
  details.reason === "install" ? void chrome.runtime.openOptionsPage() : undefined,
);

chrome.runtime.onStartup.addListener(() => void run("startup", Effect.logInfo("browser started")));

void chrome.alarms.create(sweep_alarm, { periodInMinutes: 1 });

after_restore("connection", connection_loop);
