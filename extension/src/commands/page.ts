import { Array, Data, Duration, Effect, Either, Match, Option, Schedule, Schema, pipe } from "effect";
import { page_info } from "../cdp/attach.ts";
import { CdpEvent, is_blocked, is_main_frame_event, next_event, seen, watch } from "../cdp/events.ts";
import { message_of, send, send_as } from "../cdp/send.ts";
import { is_waiting, refs_of, set_refs } from "../calls/tab-calls.ts";
import { CallError, call_error } from "../protocol/call-error.ts";
import { CommandOf, WaitTarget } from "../protocol/command.ts";
import { Thread } from "../protocol/frames.ts";
import { AxNode, decode_tree, normalise } from "../snapshot/ax-node.ts";
import { ChildFrame, FrameTree, build_outline } from "../snapshot/outline.ts";
import { lookup } from "../snapshot/refs.ts";
import { LentTab, activity, add, handle_of, remove, visible_to } from "../tabs/registry.ts";
import { close_tab, take_back } from "../tabs/lifecycle.ts";
import { read_registry, update_registry } from "../tabs/store.ts";
import { OwnedTab, TabContext, with_page } from "./context.ts";
import { Viewport, blocked_error, element_box, object_of, viewport_of } from "./element.ts";

const History = Schema.Struct({
  currentIndex: Schema.Number,
  entries: Schema.Array(Schema.Struct({ id: Schema.Number, url: Schema.String })),
});

const settle_navigation = (context: TabContext, start: Effect.Effect<unknown, CallError>) =>
  Effect.scoped(
    Effect.gen(function* () {
      const settled = (event: CdpEvent) =>
        event.method === "Page.loadEventFired" ||
        is_main_frame_event(context.attached.main_frame, ["Page.navigatedWithinDocument"])(event) ||
        is_blocked(event);
      const events = yield* watch(context.tab, settled);
      yield* start;
      yield* next_event(events, settled, 30_000);
      yield* Option.match(seen(events, is_blocked), {
        onNone: () => Effect.void,
        onSome: (event) => Effect.fail(blocked_error(event.params)),
      });
      return yield* page_info(context.tab);
    }),
  );

export const history = (context: TabContext, action: CommandOf<"history">["action"]) =>
  Match.value(action).pipe(
    Match.when("reload", () => settle_navigation(context, send(context.tab, "Page.reload"))),
    Match.orElse((direction) =>
      Effect.gen(function* () {
        const list = yield* send_as(context.tab, "Page.getNavigationHistory", {}, History);
        const target = list.currentIndex + (direction === "back" ? -1 : 1);
        const entry = yield* Option.match(Array.get(list.entries, target), {
          onNone: () => Effect.fail(call_error("invalid", `there is no page to go ${direction} to`)),
          onSome: Effect.succeed,
        });
        return yield* settle_navigation(context, send(context.tab, "Page.navigateToHistoryEntry", { entryId: entry.id }));
      }),
    ),
  );

const FrameTreeReply = Schema.Struct({
  frameTree: Schema.Unknown,
});

interface RawFrame {
  readonly frame: { readonly id: string };
  readonly childFrames?: ReadonlyArray<RawFrame>;
}

const RawFrame: Schema.Schema<RawFrame> = Schema.Struct({
  frame: Schema.Struct({ id: Schema.String }),
  childFrames: Schema.optional(Schema.Array(Schema.suspend(() => RawFrame))),
});

const FrameOwner = Schema.Struct({ backendNodeId: Schema.Number });

const ax_nodes = (tab: number, frame: Option.Option<string>) =>
  pipe(
    send(tab, "Accessibility.getFullAXTree", Option.match(frame, { onNone: () => ({}), onSome: (frameId) => ({ frameId }) })),
    Effect.flatMap((reply) =>
      Either.match(decode_tree(reply), {
        onLeft: () => Effect.fail(call_error("browser", "Accessibility.getFullAXTree answered unexpectedly")),
        onRight: (tree) => Effect.succeed(Array.map(tree.nodes, normalise)),
      }),
    ),
  );

class ReadFrames extends Data.Class<{ readonly frames: ReadonlyArray<ChildFrame>; readonly unreadable: number }> {}

const child_frames = (tab: number, frame: RawFrame): Effect.Effect<ReadFrames> =>
  Effect.map(
    Effect.forEach(frame.childFrames ?? [], (child) =>
      Effect.gen(function* () {
        const owner = yield* send_as(tab, "DOM.getFrameOwner", { frameId: child.frame.id }, FrameOwner);
        const nodes: ReadonlyArray<AxNode> = yield* ax_nodes(tab, Option.some(child.frame.id));
        const inner = yield* child_frames(tab, child);
        return Either.right(
          new ReadFrames({
            frames: [new ChildFrame({ owner: owner.backendNodeId, tree: new FrameTree({ nodes, frames: inner.frames }) })],
            unreadable: inner.unreadable,
          }),
        );
      }).pipe(Effect.catchAll((error) => Effect.succeed(Either.left(error)))),
    ),
    (read) =>
      new ReadFrames({
        frames: Array.flatMap(Array.getRights(read), (found) => found.frames),
        unreadable: Array.getLefts(read).length + Array.reduce(Array.getRights(read), 0, (sum, found) => sum + found.unreadable),
      }),
  );

export const snapshot = (context: TabContext, max_items: number) =>
  Effect.gen(function* () {
    const reply = yield* send_as(context.tab, "Page.getFrameTree", {}, FrameTreeReply);
    const root = yield* Schema.decodeUnknown(RawFrame, { onExcessProperty: "ignore" })(reply.frameTree).pipe(
      Effect.mapError(() => call_error("browser", "Page.getFrameTree answered unexpectedly")),
    );
    const nodes = yield* ax_nodes(context.tab, Option.none());
    const children = yield* child_frames(context.tab, root);
    const previous = yield* refs_of(context.tab);
    const outline = build_outline(new FrameTree({ nodes, frames: children.frames }), max_items, previous);
    yield* set_refs(context.tab, outline.refs);
    const note = children.unreadable > 0 ? `\n(${children.unreadable} embedded frame(s) couldn't be read and are missing above)` : "";
    return yield* with_page(context, { outline: outline.outline + note, truncated: outline.truncated });
  });

const Screenshot = Schema.Struct({ data: Schema.String });
const max_width = 1600;
const tallest_css_px = 8000;

export const png_size = (base64: string) =>
  pipe(
    Uint8Array.from(atob(base64.slice(0, 44)), (char) => char.charCodeAt(0)),
    (bytes) => new DataView(bytes.buffer),
    (view) =>
      view.byteLength >= 24 ? { width: view.getUint32(16), height: view.getUint32(20) } : { width: 0, height: 0 },
  );

export const device_pixel_ratio = (viewport: Viewport) =>
  viewport.cssVisualViewport.clientWidth > 0 && viewport.visualViewport.clientWidth > 0
    ? viewport.visualViewport.clientWidth / viewport.cssVisualViewport.clientWidth
    : 1;

export const screenshot = (context: TabContext, command: CommandOf<"screenshot">) =>
  Effect.gen(function* () {
    const viewport = yield* viewport_of(context.tab);
    const ratio = device_pixel_ratio(viewport);
    const visual = viewport.cssVisualViewport;
    const area = yield* Option.match(command.ref, {
      onSome: (ref) =>
        Effect.gen(function* () {
          const state = yield* refs_of(context.tab);
          const backend = yield* Either.match(lookup(state, ref), { onLeft: Effect.fail, onRight: Effect.succeed });
          const box = yield* element_box(context.tab, backend, ref);
          const scrolled = (yield* viewport_of(context.tab)).cssVisualViewport;
          return { x: box.left + scrolled.pageX, y: box.top + scrolled.pageY, width: box.right - box.left, height: box.bottom - box.top };
        }),
      onNone: () =>
        Effect.succeed(
          command.full_page
            ? { x: 0, y: 0, width: viewport.cssContentSize.width, height: Math.min(viewport.cssContentSize.height, tallest_css_px) }
            : { x: visual.pageX, y: visual.pageY, width: visual.clientWidth, height: visual.clientHeight },
        ),
    });
    const scale = Math.min(1, max_width / Math.max(1, area.width * ratio));
    const shot = yield* send_as(
      context.tab,
      "Page.captureScreenshot",
      {
        format: "png",
        clip: { ...area, scale },
        captureBeyondViewport: command.full_page,
        fromSurface: true,
      },
      Screenshot,
    );
    const cropped = command.full_page && viewport.cssContentSize.height > tallest_css_px;
    return yield* with_page(context, { png: shot.data, ...png_size(shot.data), cropped });
  });

const EvalReply = Schema.Struct({
  result: Schema.Struct({
    type: Schema.String,
    value: Schema.optional(Schema.Unknown),
    unserializableValue: Schema.optional(Schema.String),
    description: Schema.optional(Schema.String),
  }),
  exceptionDetails: Schema.optional(
    Schema.Struct({
      text: Schema.String,
      exception: Schema.optional(Schema.Struct({ description: Schema.optional(Schema.String) })),
    }),
  ),
});

const MainFrame = Schema.Struct({
  frameTree: Schema.Struct({ frame: Schema.Struct({ id: Schema.String, url: Schema.String, loaderId: Schema.String }) }),
});

const ContextCreated = Schema.Struct({
  context: Schema.Struct({
    uniqueId: Schema.String,
    auxData: Schema.Struct({ frameId: Schema.String, isDefault: Schema.Boolean }),
  }),
});

const default_context_of = (frame: string) => (event: CdpEvent) =>
  pipe(
    Schema.decodeUnknownOption(ContextCreated, { onExcessProperty: "ignore" })(event.params),
    Option.filter(({ context }) => context.auxData.isDefault && context.auxData.frameId === frame),
    Option.map(({ context }) => context.uniqueId),
  );

const context_wait_ms = 2000;

const main_world = (tab: number, frame: string) =>
  Effect.scoped(
    Effect.gen(function* () {
      const created = yield* watch(tab, (event) => event.method === "Runtime.executionContextCreated");
      yield* send(tab, "Runtime.disable");
      yield* send(tab, "Runtime.enable");
      const found = yield* next_event(created, (event) => Option.isSome(default_context_of(frame)(event)), context_wait_ms);
      return yield* Option.match(Option.flatMap(found, default_context_of(frame)), {
        onNone: () => Effect.fail(call_error("browser", `the page's script context didn't show up within ${context_wait_ms} ms`)),
        onSome: Effect.succeed,
      });
    }),
  );

const main_document = (tab: number) =>
  Effect.map(send_as(tab, "Page.getFrameTree", {}, MainFrame), (reply) => reply.frameTree.frame);

export const locate = (context: TabContext) =>
  Effect.map(main_document(context.tab), (frame) => ({ url: frame.url, document: frame.loaderId }));

const moved = (tab: number, url: string) =>
  call_error(
    "navigated",
    `${handle_of(tab)} moved to another document (${url}) since the script was approved; locate it and ask again`,
  );

const still_on = (tab: number, document: string) =>
  Effect.flatMap(main_document(tab), (current) =>
    current.loaderId === document ? Effect.succeed(current) : Effect.fail(moved(tab, current.url)),
  );

export const evaluate = (context: TabContext, expression: string, document: string) =>
  Effect.gen(function* () {
    const approved = yield* still_on(context.tab, document);
    const world = yield* main_world(context.tab, approved.id);
    yield* still_on(context.tab, document);
    const reply = yield* send_as(
      context.tab,
      "Runtime.evaluate",
      {
        expression,
        uniqueContextId: world,
        awaitPromise: true,
        returnByValue: true,
        userGesture: true,
        allowUnsafeEvalBlockedByCSP: true,
      },
      EvalReply,
    ).pipe(
      Effect.catchIf(
        (error) => error.kind === "browser" && /context/i.test(error.message),
        () => Effect.fail(moved(context.tab, approved.url)),
      ),
    );
    yield* Option.match(Option.fromNullable(reply.exceptionDetails), {
      onNone: () => Effect.void,
      onSome: (details) => Effect.fail(call_error("page", details.exception?.description ?? details.text)),
    });
    const value = reply.result.unserializableValue ?? reply.result.value ?? null;
    return yield* with_page(context, { value });
  });

const TextFound = Schema.Struct({ result: Schema.Struct({ value: Schema.optional(Schema.Unknown) }) });

const contains_text = (tab: number, text: string) =>
  send_as(
    tab,
    "Runtime.evaluate",
    { expression: `(document.body?.innerText ?? "").includes(${JSON.stringify(text)})`, returnByValue: true },
    TextFound,
  ).pipe(Effect.map((reply) => reply.result.value === true));

const element_present = (context: TabContext, ref: string) =>
  Effect.gen(function* () {
    const state = yield* refs_of(context.tab);
    const backend = yield* Either.match(lookup(state, ref), { onLeft: Effect.fail, onRight: Effect.succeed });
    const object = yield* object_of(context.tab, backend);
    const reply = yield* send_as(
      context.tab,
      "Runtime.callFunctionOn",
      {
        objectId: object,
        functionDeclaration: "function () { return this.isConnected && this.getClientRects().length > 0; }",
        returnByValue: true,
      },
      TextFound,
    );
    return reply.result.value === true;
  }).pipe(Effect.catchIf((error) => error.kind === "stale_ref", () => Effect.succeed(false)));

const present = (context: TabContext, target: WaitTarget) =>
  Match.value(target).pipe(
    Match.tagsExhaustive({
      Text: ({ text }) => contains_text(context.tab, text),
      Url: ({ url }) => Effect.map(page_info(context.tab), (info) => info.url.includes(url)),
      Element: ({ ref }) => element_present(context, ref),
    }),
    Effect.map(Option.some),
    Effect.catchIf(
      (error) => error.kind === "browser",
      () => Effect.succeed(Option.none<boolean>()),
    ),
  );

const describe_target = (target: WaitTarget) =>
  Match.value(target).pipe(
    Match.tagsExhaustive({
      Text: ({ text }) => `text ${JSON.stringify(text)}`,
      Url: ({ url }) => `a url containing ${JSON.stringify(url)}`,
      Element: ({ ref }) => ref,
    }),
  );

export const wait_for = (context: TabContext, command: CommandOf<"wait_for">) =>
  pipe(
    present(context, command.target),
    Effect.repeat({
      until: (found) => Option.contains(found, !command.gone),
      schedule: Schedule.spaced(Duration.millis(100)),
    }),
    Effect.timeoutFail({
      duration: Duration.millis(command.timeout_ms),
      onTimeout: () =>
        call_error(
          "timeout",
          `${describe_target(command.target)} did not ${command.gone ? "go away" : "appear"} within ${command.timeout_ms} ms`,
        ),
    }),
    Effect.zipRight(with_page(context, { found: !command.gone })),
  );

export const close = (context: OwnedTab) =>
  Effect.gen(function* () {
    yield* Match.value(context.entry).pipe(
      Match.tagsExhaustive({
        Agent: (entry) =>
          Effect.zipRight(
            update_registry((registry) => remove(registry, context.tab)),
            close_tab(context.tab).pipe(Effect.tapError(() => update_registry((registry) => add(registry, entry)))),
          ),
        Lent: () => take_back(context.tab, Option.some(context.call)),
      }),
    );
    return { closed: handle_of(context.tab) };
  });

export const list_tabs = (thread: Thread) =>
  Effect.gen(function* () {
    const registry = yield* read_registry;
    const tabs = yield* Effect.forEach(visible_to(registry, thread.id), (entry) =>
      Effect.tryPromise({ try: () => chrome.tabs.get(entry.tab), catch: message_of }).pipe(
        Effect.map((info) =>
          Option.some({
            tab: handle_of(entry.tab),
            url: info.url ?? info.pendingUrl ?? "",
            title: info.title ?? "",
            ...Match.value(entry).pipe(
              Match.tagsExhaustive({
                Agent: (agent) => Option.match(agent.name, { onNone: () => ({}), onSome: (name) => ({ name }) }),
                Lent: () => ({}),
              }),
            ),
            lent: Schema.is(LentTab)(entry),
            running: activity(registry, entry.tab).running > 0,
            waiting: is_waiting(entry.tab),
          }),
        ),
        Effect.catchIf(
          (message) => /No tab with id/i.test(message),
          () => Effect.succeed(Option.none()),
        ),
        Effect.mapError((message) => call_error("browser", `Chrome couldn't describe ${handle_of(entry.tab)}: ${message}`)),
      ),
    );
    return { tabs: Array.getSomes(tabs) };
  });
