import { Data, Deferred, Duration, Effect, Option, Queue, Ref, Scope } from "effect";
import { message_of } from "../cdp/send.ts";
import { Bytes, Session, open, seal } from "./keys.ts";

const open_within = Duration.seconds(10);

type Raw = Data.TaggedEnum<{
  Text: { readonly text: string };
  Binary: { readonly bytes: Bytes };
  Closed: { readonly code: number; readonly reason: string };
}>;
const Raw = Data.taggedEnum<Raw>();

export type SocketEvent = Data.TaggedEnum<{
  Message: { readonly text: string; readonly sealed: boolean };
  Closed: { readonly code: number; readonly reason: string };
  Broken: { readonly problem: string };
}>;
export const SocketEvent = Data.taggedEnum<SocketEvent>();

export class ConnectError extends Data.TaggedError("ConnectError")<{ readonly url: string; readonly message: string }> {}

export class Socket extends Data.Class<{
  readonly send: (text: string) => Effect.Effect<void>;
  readonly take: Effect.Effect<SocketEvent>;
  readonly secure: (session: Session) => Effect.Effect<void>;
}> {}

const connect = (url: string, events: Queue.Queue<Raw>, opened: Deferred.Deferred<void, ConnectError>) =>
  Effect.try({
    try: () => {
      const socket = new WebSocket(url);
      socket.binaryType = "arraybuffer";
      socket.onopen = () => Deferred.unsafeDone(opened, Effect.void);
      socket.onmessage = (event) => {
        if (typeof event.data === "string") Queue.unsafeOffer(events, Raw.Text({ text: event.data }));
        if (event.data instanceof ArrayBuffer) Queue.unsafeOffer(events, Raw.Binary({ bytes: new Uint8Array(event.data) }));
      };
      socket.onclose = (event) => {
        Queue.unsafeOffer(events, Raw.Closed({ code: event.code, reason: event.reason }));
        Deferred.unsafeDone(opened, Effect.fail(new ConnectError({ url, message: `closed before opening (code ${event.code})` })));
      };
      return socket;
    },
    catch: (error) => new ConnectError({ url, message: message_of(error) }),
  });

const deliver = (socket: WebSocket, payload: string | Bytes) =>
  Effect.try(() => socket.send(payload)).pipe(
    Effect.catchAll((error) => Effect.logWarning(`socket send failed: ${String(error.error)}`)),
  );

export const open_socket = (url: string): Effect.Effect<Socket, ConnectError, Scope.Scope> =>
  Effect.gen(function* () {
    const events = yield* Queue.unbounded<Raw>();
    const session = yield* Ref.make(Option.none<Session>());
    const sending = yield* Effect.makeSemaphore(1);
    const opened = yield* Deferred.make<void, ConnectError>();
    const socket = yield* Effect.acquireRelease(connect(url, events, opened), (held) => Effect.sync(() => held.close()));
    yield* Deferred.await(opened).pipe(
      Effect.timeoutFail({
        duration: open_within,
        onTimeout: () => new ConnectError({ url, message: `the connection didn't open within ${Duration.toSeconds(open_within)} s` }),
      }),
    );
    const send = (text: string) =>
      sending.withPermits(1)(
        Effect.flatMap(Ref.get(session), (held) =>
          Option.match(held, {
            onNone: () => deliver(socket, text),
            onSome: (keys) =>
              seal(keys, text).pipe(
                Effect.flatMap((sealed) => deliver(socket, sealed)),
                Effect.catchAll((error) =>
                  Effect.logError(`${error.step}: ${error.message}`).pipe(Effect.zipRight(Effect.sync(() => socket.close()))),
                ),
              ),
          }),
        ),
      );
    const take = Effect.flatMap(Queue.take(events), (raw) =>
      Raw.$match(raw, {
        Text: ({ text }) => Effect.succeed(SocketEvent.Message({ text, sealed: false })),
        Closed: ({ code, reason }) => Effect.succeed(SocketEvent.Closed({ code, reason })),
        Binary: ({ bytes }) =>
          Effect.flatMap(Ref.get(session), (held) =>
            Option.match(held, {
              onNone: () => Effect.succeed(SocketEvent.Broken({ problem: "Forge sent a sealed frame before the handshake finished" })),
              onSome: (keys) =>
                open(keys, bytes).pipe(
                  Effect.map((text) => SocketEvent.Message({ text, sealed: true })),
                  Effect.catchAll((error) =>
                    Effect.succeed(SocketEvent.Broken({ problem: `${error.step}: Forge's frame didn't verify (${error.message})` })),
                  ),
                ),
            }),
          ),
      }),
    );
    return new Socket({
      send,
      take,
      secure: (keys) => Ref.set(session, Option.some(keys)),
    });
  });
