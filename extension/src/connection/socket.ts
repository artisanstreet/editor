import { Data, Duration, Effect, Queue, Scope } from "effect";

const open_within = Duration.seconds(10);

export type SocketEvent = Data.TaggedEnum<{
  Message: { readonly text: string };
  Closed: { readonly code: number; readonly reason: string };
}>;
export const SocketEvent = Data.taggedEnum<SocketEvent>();

export class ConnectError extends Data.TaggedError("ConnectError")<{ readonly url: string; readonly message: string }> {}

export class Socket extends Data.Class<{
  readonly send: (text: string) => Effect.Effect<void>;
  readonly events: Queue.Queue<SocketEvent>;
}> {}

const connect = (url: string, events: Queue.Queue<SocketEvent>) =>
  Effect.async<WebSocket, ConnectError>((resume) => {
    const socket = new WebSocket(url);
    socket.onopen = () => resume(Effect.succeed(socket));
    socket.onmessage = (event) => {
      if (typeof event.data === "string") Queue.unsafeOffer(events, SocketEvent.Message({ text: event.data }));
    };
    socket.onclose = (event) => {
      Queue.unsafeOffer(events, SocketEvent.Closed({ code: event.code, reason: event.reason }));
      resume(Effect.fail(new ConnectError({ url, message: `closed before opening (code ${event.code})` })));
    };
    return Effect.sync(() => socket.close());
  });

export const open_socket = (url: string): Effect.Effect<Socket, ConnectError, Scope.Scope> =>
  Effect.gen(function* () {
    const events = yield* Queue.unbounded<SocketEvent>();
    const socket = yield* Effect.acquireRelease(
      connect(url, events).pipe(
        Effect.timeoutFail({
          duration: open_within,
          onTimeout: () => new ConnectError({ url, message: `the connection didn't open within ${Duration.toSeconds(open_within)} s` }),
        }),
      ),
      (open) => Effect.sync(() => open.close()),
    );
    return new Socket({
      events,
      send: (text) =>
        Effect.try(() => socket.send(text)).pipe(
          Effect.catchAll((error) => Effect.logWarning(`socket send failed: ${String(error.error)}`)),
        ),
    });
  });
