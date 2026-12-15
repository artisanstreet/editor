import { Effect, Either, Fiber, Ref, TestClock, TestContext } from "effect";
import { afterEach, expect, test, vi } from "vitest";
import { Session } from "../../src/connection/keys.ts";
import { open_socket } from "../../src/connection/socket.ts";

afterEach(() => {
  vi.unstubAllGlobals();
});

class PendingSocket {
  closed = false;
  close() {
    this.closed = true;
  }
}

test("the deadline closes an unanswered socket and cancelling closes its retry", async () => {
  const attempts: Array<PendingSocket> = [];
  vi.stubGlobal(
    "WebSocket",
    class extends PendingSocket {
      constructor() {
        super();
        attempts.push(this);
      }
    },
  );
  const opening = Effect.scoped(open_socket("ws://127.0.0.1:47901/")).pipe(Effect.either);
  const result = await Effect.runPromise(
    Effect.gen(function* () {
      const attempt = yield* Effect.fork(opening);
      yield* TestClock.adjust("11 seconds");
      const timed_out = yield* Fiber.join(attempt);
      const retry = yield* Effect.fork(opening);
      yield* TestClock.adjust("100 millis");
      yield* Fiber.interrupt(retry);
      return timed_out;
    }).pipe(Effect.provide(TestContext.TestContext)),
  );
  expect(Either.isLeft(result)).toBe(true);
  expect(attempts.map((socket) => socket.closed)).toEqual([true, true]);
});

class FakeWebSocket {
  static opened: Array<FakeWebSocket> = [];
  binaryType = "blob";
  onopen: (() => void) | undefined;
  onmessage: ((event: { data: unknown }) => void) | undefined;
  onclose: ((event: { code: number; reason: string }) => void) | undefined;
  readonly sent: Array<unknown> = [];

  constructor(readonly url: string) {
    FakeWebSocket.opened.push(this);
    queueMicrotask(() => this.onopen?.());
  }

  send(payload: unknown) {
    this.sent.push(payload);
  }

  close() {
    this.onclose?.({ code: 1000, reason: "" });
  }
}

test("a frame the extension can't seal ends the connection instead of vanishing", async () => {
  vi.stubGlobal("WebSocket", FakeWebSocket);
  const unusable = await crypto.subtle.generateKey({ name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  const session = new Session({
    seal_key: unusable,
    open_key: unusable,
    sealed: Ref.unsafeMake(0),
    opened: Ref.unsafeMake(0),
  });
  const event = await Effect.runPromise(
    Effect.scoped(
      Effect.gen(function* () {
        const socket = yield* open_socket("ws://127.0.0.1:47901/");
        yield* socket.secure(session);
        yield* socket.send(JSON.stringify({ type: "ping" }));
        return yield* socket.take.pipe(Effect.timeout("2 seconds"));
      }),
    ),
  );
  expect(event._tag).toBe("Closed");
  expect(FakeWebSocket.opened.flatMap((socket) => socket.sent)).toEqual([]);
});
