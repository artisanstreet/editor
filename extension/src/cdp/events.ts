import { Data, Effect, Option, Queue, Schema, Scope, pipe } from "effect";

export class CdpEvent extends Data.Class<{
  readonly tab: number;
  readonly method: string;
  readonly params: unknown;
}> {}

export const blocked_method = "Artisan.blocked";

type Listener = (event: CdpEvent) => void;

const listeners = new Map<number, Set<Listener>>();

export const publish = (event: CdpEvent) => {
  listeners.get(event.tab)?.forEach((listener) => listener(event));
};

const kept_at_most = 256;

export class Watch extends Data.Class<{
  readonly log: Array<CdpEvent>;
  readonly arrivals: Queue.Queue<CdpEvent>;
}> {}

const keep = (current: Watch, event: CdpEvent) => {
  current.log.push(event);
  current.log.splice(0, Math.max(0, current.log.length - kept_at_most));
  Queue.unsafeOffer(current.arrivals, event);
};

export const watch = (tab: number, wanted: (event: CdpEvent) => boolean): Effect.Effect<Watch, never, Scope.Scope> =>
  Effect.acquireRelease(
    Effect.flatMap(Queue.sliding<CdpEvent>(kept_at_most), (arrivals) =>
      Effect.sync(() => {
        const current = new Watch({ log: [], arrivals });
        const listener: Listener = (event) => (wanted(event) ? keep(current, event) : undefined);
        const set = listeners.get(tab) ?? new Set<Listener>();
        set.add(listener);
        listeners.set(tab, set);
        return { current, listener };
      }),
    ),
    ({ listener }) =>
      Effect.sync(() => {
        const set = listeners.get(tab);
        set?.delete(listener);
        set?.size === 0 && listeners.delete(tab);
      }),
  ).pipe(Effect.map(({ current }) => current));

export const seen = (current: Watch, predicate: (event: CdpEvent) => boolean): Option.Option<CdpEvent> =>
  pipe(current.log.find(predicate), Option.fromNullable);

export const await_event = (current: Watch, predicate: (event: CdpEvent) => boolean): Effect.Effect<CdpEvent> =>
  Effect.suspend(() =>
    Option.match(seen(current, predicate), {
      onSome: (event) => Effect.succeed(event),
      onNone: () => Queue.take(current.arrivals).pipe(Effect.repeat({ until: predicate })),
    }),
  );

export const next_event = (
  current: Watch,
  predicate: (event: CdpEvent) => boolean,
  timeout_ms: number,
): Effect.Effect<Option.Option<CdpEvent>> => Effect.timeoutOption(await_event(current, predicate), timeout_ms);

const FrameIdParams = Schema.Struct({ frameId: Schema.String });
const FrameNavigatedParams = Schema.Struct({
  frame: Schema.Struct({ id: Schema.String, parentId: Schema.optional(Schema.String) }),
});

export const frame_of = (event: CdpEvent): Option.Option<string> =>
  pipe(
    Schema.decodeUnknownOption(FrameIdParams)(event.params),
    Option.map((params) => params.frameId),
    Option.orElse(() =>
      pipe(
        Schema.decodeUnknownOption(FrameNavigatedParams)(event.params),
        Option.map((params) => params.frame.id),
      ),
    ),
  );

export const is_main_frame_event = (main_frame: string, methods: ReadonlyArray<string>) => (event: CdpEvent) =>
  methods.includes(event.method) && Option.contains(frame_of(event), main_frame);

export const is_blocked = (event: CdpEvent) => event.method === blocked_method;
