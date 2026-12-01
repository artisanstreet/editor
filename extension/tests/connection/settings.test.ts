import { Either } from "effect";
import { expect, test } from "vitest";
import { socket_url } from "../../src/connection/settings.ts";

test("the extension only connects to a Forge on this computer", () => {
  expect(socket_url("127.0.0.1:47901")).toEqual(Either.right("ws://127.0.0.1:47901/"));
  expect(socket_url(" localhost:5000 ")).toEqual(Either.right("ws://localhost:5000/"));
  expect(Either.isRight(socket_url("[::1]:47901"))).toBe(true);
  expect(Either.isLeft(socket_url("192.168.1.20:47901"))).toBe(true);
  expect(Either.isLeft(socket_url("ws://forge.example.com:47901"))).toBe(true);
  expect(Either.isLeft(socket_url("http://127.0.0.1:47901"))).toBe(true);
});
