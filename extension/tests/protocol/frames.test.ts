import { readFileSync } from "node:fs";
import { Effect, Either, Option } from "effect";
import { browser_signs, code_key, concat, decode, encode, forge_signs, hex, mac, open, seal, session_from_secret, text_bytes, transcript, verify } from "../../src/connection/keys.ts";
import { describe, expect, test } from "vitest";
import { call_error } from "../../src/protocol/call-error.ts";
import { Hello, Pair, Ping, Prove, call_id_of, decode_inbound, encode_outbound, result_frame } from "../../src/protocol/frames.ts";

describe("inbound frames", () => {
  test("a call decodes with its thread and leaves the command for the dispatcher", () => {
    const frame = decode_inbound(
      JSON.stringify({ type: "call", id: "17", thread: { id: "01a2", title: "Fix the login page" }, command: { op: "snapshot", tab: "t1" } }),
    );
    expect(Either.getOrThrow(frame)).toEqual({
      _tag: "call",
      id: "17",
      thread: { id: "01a2", title: "Fix the login page" },
      command: { op: "snapshot", tab: "t1" },
    });
  });

  test("a refusal carries its reason and message", () => {
    const frame = decode_inbound(JSON.stringify({ type: "refused", reason: "expired_code", message: "That code expired" }));
    expect(Either.getOrThrow(frame)).toEqual({ _tag: "refused", reason: "expired_code", message: "That code expired" });
  });

  test("unknown frame types and broken JSON are rejected", () => {
    expect(Either.isLeft(decode_inbound(JSON.stringify({ type: "surprise" })))).toBe(true);
    expect(Either.isLeft(decode_inbound("{not json"))).toBe(true);
    expect(Either.isLeft(decode_inbound(JSON.stringify({ type: "refused", reason: "because" })))).toBe(true);
  });

  test("a call with a broken thread still yields its id so it can be answered", () => {
    const text = JSON.stringify({ type: "call", id: "9", thread: 3, command: {} });
    expect(Either.isLeft(decode_inbound(text))).toBe(true);
    expect(call_id_of(text)).toEqual(Option.some("9"));
  });
});

describe("outbound frames", () => {
  test("handshake frames use the wire type field", () => {
    expect(
      JSON.parse(encode_outbound(Pair.make({ protocol: 2, share: "s", identity: "i", code_proof: "p", name: "Helium", product: "Helium 138" }))),
    ).toEqual({
      type: "pair",
      protocol: 2,
      share: "s",
      identity: "i",
      code_proof: "p",
      name: "Helium",
      product: "Helium 138",
    });
    expect(JSON.parse(encode_outbound(Ping.make({})))).toEqual({ type: "ping" });
  });

  test("results carry either ok or a typed error, never both", () => {
    expect(JSON.parse(encode_outbound(result_frame("17", Either.right({ tab: "t1", found: true }))))).toEqual({
      type: "result",
      id: "17",
      ok: { tab: "t1", found: true },
    });
    expect(
      JSON.parse(encode_outbound(result_frame("18", Either.left(call_error("stale_ref", "e12 is from an older snapshot"))))),
    ).toEqual({ type: "result", id: "18", error: { kind: "stale_ref", message: "e12 is from an older snapshot" } });
  });
});

describe("the wire contract shared with Forge", () => {
  test("every frame and every proof matches what Forge sends and checks", async () => {
    const wire = JSON.parse(readFileSync(new URL("./wire.json", import.meta.url), "utf8")) as {
      forge: Array<unknown>;
      extension: Array<unknown>;
      proofs: Record<string, string>;
    };
    const v = wire.proofs as Record<
      | "browser"
      | "identity"
      | "share"
      | "forge"
      | "forge_share"
      | "code"
      | "code_key"
      | "pair"
      | "paired"
      | "forge_signature"
      | "browser_signature"
      | "secret"
      | "welcome"
      | "sealed_welcome"
      | "ping"
      | "sealed_ping",
      string
    >;
    wire.forge.forEach((frame) => expect(Either.isRight(decode_inbound(JSON.stringify(frame)))).toBe(true));
    const product = "Helium 138";
    const sent = [
      Pair.make({ protocol: 2, share: v.share, identity: v.identity, code_proof: v.pair, name: "Helium", product, replaces: v.browser }),
      Hello.make({ protocol: 2, browser: v.browser, share: v.share, product }),
      Prove.make({ signature: v.browser_signature }),
      Ping.make({}),
      result_frame("7", Either.right({ tabs: [] })),
      result_frame("7", Either.left(call_error("no_tab", "t3 is not open"))),
    ].map((frame) => JSON.parse(encode_outbound(frame)) as unknown);
    expect(sent).toEqual(wire.extension);
    const bytes = (text: string) => Either.getOrThrow(decode(text, "fixture"));
    const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);
    const key_of_code = await run(code_key(v.code.toLowerCase()));
    expect(hex(key_of_code)).toBe(v.code_key);
    const offered = await run(transcript("artisan-browser/2 pair", [bytes(v.share), bytes(v.identity)]));
    expect(await run(mac(key_of_code, offered))).toBe(v.pair);
    const settled = await run(
      transcript("artisan-browser/2 paired", [bytes(v.share), bytes(v.identity), text_bytes(v.browser), bytes(v.forge), bytes(v.forge_share)]),
    );
    expect(await run(mac(key_of_code, settled))).toBe(v.paired);
    const hello = await run(
      transcript("artisan-browser/2 hello", [text_bytes(v.browser), bytes(v.identity), bytes(v.share), bytes(v.forge), bytes(v.forge_share)]),
    );
    expect(await run(verify(bytes(v.forge), concat([forge_signs, hello]), bytes(v.forge_signature)))).toBe(true);
    expect(await run(verify(bytes(v.forge), concat([browser_signs, hello]), bytes(v.forge_signature)))).toBe(false);
    expect(await run(verify(bytes(v.identity), concat([browser_signs, hello]), bytes(v.browser_signature)))).toBe(true);
    const browser_side = await run(session_from_secret(bytes(v.secret), hello, "browser"));
    expect(encode(await run(seal(browser_side, v.ping)))).toBe(v.sealed_ping);
    expect(await run(open(browser_side, bytes(v.sealed_welcome)))).toBe(v.welcome);
    const replayed = await run(Effect.either(open(browser_side, bytes(v.sealed_welcome))));
    expect(Either.isLeft(replayed)).toBe(true);
  });
});
