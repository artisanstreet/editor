import { Effect, Ref } from "effect";
import { expect, test } from "vitest";
import { Session } from "../../src/connection/keys.ts";
import { open_socket } from "../../src/connection/socket.ts";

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
  Object.assign(globalThis, { WebSocket: FakeWebSocket });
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
