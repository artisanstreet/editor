import { Effect, pipe } from "effect";

const hex = (buffer: ArrayBuffer) => Array.from(new Uint8Array(buffer), (byte) => byte.toString(16).padStart(2, "0")).join("");

const sha256_hex = (text: string) =>
  Effect.promise(() => crypto.subtle.digest("SHA-256", new TextEncoder().encode(text))).pipe(Effect.map(hex));

export const fresh_nonce = Effect.sync(() =>
  pipe(crypto.getRandomValues(new Uint8Array(32)), (bytes) =>
    btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, ""),
  ),
);

export type Role = "forge" | "browser";

export const proof = (role: Role, key: string, browser_nonce: string, forge_nonce: string) =>
  Effect.flatMap(sha256_hex(key), (secret) =>
    sha256_hex(`artisan-browser/${role}\n${secret}\n${browser_nonce}\n${forge_nonce}`),
  );

export const normalised_code = (code: string) => code.replace(/[^0-9a-z]/gi, "").toUpperCase();

const code_iterations = 200_000;

export const code_key = (code: string) =>
  Effect.promise(async () => {
    const encoder = new TextEncoder();
    const password = await crypto.subtle.importKey("raw", encoder.encode(normalised_code(code)), "PBKDF2", false, [
      "deriveBits",
    ]);
    return crypto.subtle.deriveBits(
      { name: "PBKDF2", hash: "SHA-256", salt: encoder.encode("artisan-browser/pair"), iterations: code_iterations },
      password,
      256,
    );
  }).pipe(Effect.map(hex));

export const code_proof = (key_of_code: string, nonce: string) =>
  sha256_hex(`artisan-browser/pair\n${key_of_code}\n${nonce}`);

export const paired_proof = (key_of_code: string, nonce: string, key: string) =>
  sha256_hex(`artisan-browser/paired\n${key_of_code}\n${nonce}\n${key}`);
