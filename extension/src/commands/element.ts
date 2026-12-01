import { Array, Data, Effect, Either, Option, Schema, pipe } from "effect";
import { CallError, call_error } from "../protocol/call-error.ts";
import { send, send_as } from "../cdp/send.ts";
import { is_blocked, is_main_frame_event, next_event, seen, watch } from "../cdp/events.ts";
import { refs_of } from "../calls/tab-calls.ts";
import { lookup } from "../snapshot/refs.ts";
import { TabContext } from "./context.ts";

export class Point extends Data.Class<{ readonly x: number; readonly y: number }> {}

const Quads = Schema.Struct({ quads: Schema.Array(Schema.Array(Schema.Number)) });

const Viewport = Schema.Struct({
  cssVisualViewport: Schema.Struct({
    pageX: Schema.Number,
    pageY: Schema.Number,
    clientWidth: Schema.Number,
    clientHeight: Schema.Number,
  }),
  cssContentSize: Schema.Struct({ width: Schema.Number, height: Schema.Number }),
  visualViewport: Schema.Struct({ clientWidth: Schema.Number }),
});
export type Viewport = typeof Viewport.Type;

export const viewport_of = (tab: number) => send_as(tab, "Page.getLayoutMetrics", {}, Viewport);

const RemoteObject = Schema.Struct({ object: Schema.Struct({ objectId: Schema.String }) });

export const backend_of = (context: TabContext, ref: string): Effect.Effect<number, CallError> =>
  Effect.flatMap(refs_of(context.tab), (state) => Either.match(lookup(state, ref), { onLeft: Effect.fail, onRight: Effect.succeed }));

export const object_of = (tab: number, backend: number) =>
  Effect.map(send_as(tab, "DOM.resolveNode", { backendNodeId: backend }, RemoteObject), (reply) => reply.object.objectId);

class Box extends Data.Class<{ readonly left: number; readonly top: number; readonly right: number; readonly bottom: number }> {}

const box_of = (quad: ReadonlyArray<number>) =>
  pipe(
    Array.chunksOf(quad, 2),
    (points) =>
      new Box({
        left: Math.min(...points.map(([x]) => x ?? 0)),
        top: Math.min(...points.map(([, y]) => y ?? 0)),
        right: Math.max(...points.map(([x]) => x ?? 0)),
        bottom: Math.max(...points.map(([, y]) => y ?? 0)),
      }),
  );

const visible_part = (box: Box, viewport: Viewport) =>
  new Box({
    left: Math.max(box.left, 0),
    top: Math.max(box.top, 0),
    right: Math.min(box.right, viewport.cssVisualViewport.clientWidth),
    bottom: Math.min(box.bottom, viewport.cssVisualViewport.clientHeight),
  });

const has_area = (box: Box) => box.right - box.left >= 1 && box.bottom - box.top >= 1;

export const element_box = (tab: number, backend: number, ref: string) =>
  Effect.gen(function* () {
    yield* send(tab, "DOM.scrollIntoViewIfNeeded", { backendNodeId: backend }).pipe(
      Effect.catchIf(
        (error) => error.kind === "browser",
        () => Effect.void,
      ),
    );
    const quads = yield* send_as(tab, "DOM.getContentQuads", { backendNodeId: backend }, Quads).pipe(
      Effect.catchIf(
        (error) => error.kind === "browser",
        () => Effect.fail(call_error("invalid", `${ref} has no box on the page (hidden or not rendered)`)),
      ),
    );
    const viewport = yield* viewport_of(tab);
    return yield* pipe(
      quads.quads,
      Array.filter((quad) => quad.length === 8),
      Array.map(box_of),
      Array.map((box) => visible_part(box, viewport)),
      Array.findFirst(has_area),
      Option.match({
        onNone: () => Effect.fail(call_error("invalid", `${ref} is not visible in the viewport`)),
        onSome: Effect.succeed,
      }),
    );
  });

export const element_point = (tab: number, backend: number, ref: string) =>
  Effect.map(
    element_box(tab, backend, ref),
    (box) => new Point({ x: (box.left + box.right) / 2, y: (box.top + box.bottom) / 2 }),
  );

const NodeAtPoint = Schema.Struct({ backendNodeId: Schema.Number });
const Covering = Schema.Struct({ result: Schema.Struct({ value: Schema.optional(Schema.NullOr(Schema.String)) }) });

const covering_of = `function (target) {
  for (let node = this; node; node = node.parentNode ?? (node instanceof ShadowRoot ? node.host : null)) {
    if (node === target) return null;
  }
  const label = (this.getAttribute?.("aria-label") ?? this.textContent ?? "").trim().slice(0, 40);
  return [String(this.localName ?? "node"), this.id ? "#" + this.id : "", label ? " " + JSON.stringify(label) : ""].join("");
}`;

export const reachable_point = (tab: number, backend: number, ref: string) =>
  Effect.gen(function* () {
    const point = yield* element_point(tab, backend, ref);
    const hit = yield* send_as(
      tab,
      "DOM.getNodeForLocation",
      { x: Math.round(point.x), y: Math.round(point.y), includeUserAgentShadowDOM: true, ignorePointerEventsNone: false },
      NodeAtPoint,
    );
    yield* hit.backendNodeId === backend
      ? Effect.void
      : Effect.gen(function* () {
          const hit_object = yield* object_of(tab, hit.backendNodeId);
          const target_object = yield* object_of(tab, backend);
          const reply = yield* send_as(
            tab,
            "Runtime.callFunctionOn",
            { objectId: hit_object, functionDeclaration: covering_of, arguments: [{ objectId: target_object }], returnByValue: true },
            Covering,
          );
          yield* Option.match(Option.fromNullable(reply.result.value), {
            onNone: () => Effect.void,
            onSome: (covering) =>
              Effect.fail(
                call_error(
                  "obstructed",
                  `${ref} is covered by ${covering} at its centre; deal with what covers it, then take a new snapshot`,
                ),
              ),
          });
        });
    return point;
  });

const button_bits = { left: 1, right: 2, middle: 4 } as const;

export const move_to = (tab: number, point: Point) =>
  send(tab, "Input.dispatchMouseEvent", { type: "mouseMoved", x: point.x, y: point.y, button: "none", buttons: 0 });

export const click_at = (tab: number, point: Point, button: "left" | "right" | "middle", count: number) =>
  pipe(
    move_to(tab, point),
    Effect.zipRight(
      Effect.forEach(
        Array.range(1, count),
        (click_count) =>
          pipe(
            send(tab, "Input.dispatchMouseEvent", {
              type: "mousePressed",
              x: point.x,
              y: point.y,
              button,
              buttons: button_bits[button],
              clickCount: click_count,
            }),
            Effect.zipRight(
              send(tab, "Input.dispatchMouseEvent", {
                type: "mouseReleased",
                x: point.x,
                y: point.y,
                button,
                buttons: 0,
                clickCount: click_count,
              }),
            ),
          ),
        { discard: true },
      ),
    ),
  );

const started_methods = ["Page.frameRequestedNavigation", "Page.frameStartedLoading", "Page.navigatedWithinDocument"];
const settled_methods = ["Page.frameStoppedLoading", "Page.navigatedWithinDocument"];
const committed_methods = ["Page.frameNavigated", "Page.navigatedWithinDocument"];

const BlockedParams = Schema.Struct({ url: Schema.String });

export const blocked_error = (params: unknown) =>
  call_error(
    "blocked_origin",
    pipe(
      Schema.decodeUnknownOption(BlockedParams)(params),
      Option.match({
        onNone: () => "navigation blocked: the origin is not in this tab's allowed_origins",
        onSome: ({ url }) => `navigation to ${url} blocked: the origin is not in this tab's allowed_origins`,
      }),
    ),
  );

export const with_aftermath = (context: TabContext, action: Effect.Effect<unknown, CallError>) =>
  Effect.scoped(
    Effect.gen(function* () {
      const main = context.attached.main_frame;
      const events = yield* watch(
        context.tab,
        (event) =>
          is_main_frame_event(main, [...started_methods, ...settled_methods, ...committed_methods])(event) || is_blocked(event),
      );
      yield* action;
      const started = yield* next_event(
        events,
        (event) => is_main_frame_event(main, started_methods)(event) || is_blocked(event),
        250,
      );
      yield* Option.isSome(started)
        ? next_event(events, (event) => is_main_frame_event(main, settled_methods)(event) || is_blocked(event), 10_000)
        : Effect.void;
      yield* Option.match(seen(events, is_blocked), {
        onNone: () => Effect.void,
        onSome: (event) => Effect.fail(blocked_error(event.params)),
      });
      return Option.isSome(seen(events, is_main_frame_event(main, committed_methods)));
    }),
  );
