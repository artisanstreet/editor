import { readFileSync } from "node:fs";
import { Effect, Either, Option } from "effect";
import { code_key, code_proof, paired_proof, proof } from "../../src/connection/proof.ts";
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
    expect(JSON.parse(encode_outbound(Pair.make({ protocol: 1, nonce: "n", code_proof: "p", name: "Helium", product: "Chrome/138.0.0.0" })))).toEqual({
      type: "pair",
      protocol: 1,
      nonce: "n",
      code_proof: "p",
      name: "Helium",
      product: "Chrome/138.0.0.0",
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
  test("every frame Forge sends decodes and every frame the extension sends matches Forge's", async () => {
    const wire = JSON.parse(readFileSync(new URL("./wire.json", import.meta.url), "utf8")) as {
      forge: Array<unknown>;
      extension: Array<unknown>;
      proofs: {
        key: string;
        browser_nonce: string;
        forge_nonce: string;
        forge: string;
        browser: string;
        code: string;
        code_key: string;
        pair: string;
        paired: string;
      };
    };
    wire.forge.forEach((frame) => expect(Either.isRight(decode_inbound(JSON.stringify(frame)))).toBe(true));
    const product = "Chrome/138.0.0.0";
    const sent = [
      Pair.make({
        protocol: 1,
        nonce: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        code_proof: "be37f7927fc32f0749125be54094d98386c553d5bb7d93c1f723dcf8de293c79",
        name: "Helium",
        product,
        replaces: "brw_0192e0b4-7d0e-7c3a-9a55-0c6f1d2e3a4b",
      }),
      Hello.make({ protocol: 1, browser: "brw_0192e0b4-7d0e-7c3a-9a55-0c6f1d2e3a4b", nonce: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", product }),
      Prove.make({ proof: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08" }),
      Ping.make({}),
      result_frame("7", Either.right({ tabs: [] })),
      result_frame("7", Either.left(call_error("no_tab", "t3 is not open"))),
    ].map((frame) => JSON.parse(encode_outbound(frame)) as unknown);
    expect(sent).toEqual(wire.extension);
    const { key, browser_nonce, forge_nonce } = wire.proofs;
    expect(await Effect.runPromise(proof("forge", key, browser_nonce, forge_nonce))).toBe(wire.proofs.forge);
    expect(await Effect.runPromise(proof("browser", key, browser_nonce, forge_nonce))).toBe(wire.proofs.browser);
    const key_of_code = await Effect.runPromise(code_key(wire.proofs.code.toLowerCase()));
    expect(key_of_code).toBe(wire.proofs.code_key);
    expect(await Effect.runPromise(code_proof(key_of_code, browser_nonce))).toBe(wire.proofs.pair);
    expect(await Effect.runPromise(paired_proof(key_of_code, browser_nonce, key))).toBe(wire.proofs.paired);
  });
});
