import { Data, Effect, Either, Ref } from "effect";

export type Bytes = Uint8Array<ArrayBuffer>;

const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { fatal: true });

export const forge_signs = encoder.encode("artisan-browser/2 forge\n");
export const browser_signs = encoder.encode("artisan-browser/2 browser\n");
const forge_to_browser = "artisan-browser/2 forge to browser";
const browser_to_forge = "artisan-browser/2 browser to forge";
const code_iterations = 200_000;

export class KeyError extends Data.TaggedError("KeyError")<{ readonly step: string; readonly message: string }> {}

const subtle = <A>(step: string, run: () => Promise<A>) =>
  Effect.tryPromise({
    try: run,
    catch: (error) => new KeyError({ step, message: error instanceof Error ? error.message : String(error) }),
  });

export const text_bytes = (text: string): Bytes => encoder.encode(text);

export const encode = (bytes: Bytes) =>
  btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join(""))
    .replaceAll("+", "-")
    .replaceAll("/", "_")
    .replace(/=+$/, "");

export const decode = (text: string, what: string): Either.Either<Bytes, string> =>
  Either.try({
    try: () => Uint8Array.from(atob(text.replaceAll("-", "+").replaceAll("_", "/")), (char) => char.charCodeAt(0)),
    catch: () => `Forge sent a ${what} that isn't base64url`,
  });

export const concat = (parts: ReadonlyArray<Bytes>): Bytes => {
  const out = new Uint8Array(parts.reduce((total, part) => total + part.length, 0));
  parts.reduce((offset, part) => {
    out.set(part, offset);
    return offset + part.length;
  }, 0);
  return out;
};

const length_prefixed = (bytes: Bytes): Bytes => {
  const out = new Uint8Array(4 + bytes.length);
  new DataView(out.buffer).setUint32(0, bytes.length);
  out.set(bytes, 4);
  return out;
};

export const transcript = (label: string, fields: ReadonlyArray<Bytes>) =>
  subtle("hash the handshake", () =>
    crypto.subtle.digest("SHA-256", concat([encoder.encode(label), ...fields].map(length_prefixed))),
  ).pipe(Effect.map((digest): Bytes => new Uint8Array(digest)));

export const normalised_code = (code: string) => code.replace(/[^0-9a-z]/gi, "").toUpperCase();

export const code_key = (code: string) =>
  Effect.gen(function* () {
    const password = yield* subtle("read the pairing code", () =>
      crypto.subtle.importKey("raw", encoder.encode(normalised_code(code)), "PBKDF2", false, ["deriveBits"]),
    );
    const bits = yield* subtle("stretch the pairing code", () =>
      crypto.subtle.deriveBits(
        { name: "PBKDF2", hash: "SHA-256", salt: encoder.encode("artisan-browser/pair"), iterations: code_iterations },
        password,
        256,
      ),
    );
    return new Uint8Array(bits) as Bytes;
  });

export const hex = (bytes: Bytes) => Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");

export const mac = (key: Bytes, data: Bytes) =>
  Effect.gen(function* () {
    const imported = yield* subtle("read the code key", () =>
      crypto.subtle.importKey("raw", key, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]),
    );
    const signed = yield* subtle("prove the pairing code", () => crypto.subtle.sign("HMAC", imported, data));
    return encode(new Uint8Array(signed));
  });

export class Device extends Data.Class<{ readonly signing: CryptoKey; readonly identity: Bytes }> {}

export const new_device = Effect.gen(function* () {
  const pair = yield* subtle("make this browser's key", () =>
    crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, false, ["sign", "verify"]),
  );
  const raw = yield* subtle("read this browser's public key", () => crypto.subtle.exportKey("raw", pair.publicKey));
  return new Device({ signing: pair.privateKey, identity: new Uint8Array(raw) });
});

export const sign = (device: Device, message: Bytes) =>
  subtle("sign the handshake", () => crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, device.signing, message)).pipe(
    Effect.map((signature) => encode(new Uint8Array(signature))),
  );

export const verify = (identity: Bytes, message: Bytes, signature: Bytes) =>
  Effect.gen(function* () {
    const key = yield* subtle("read Forge's identity", () =>
      crypto.subtle.importKey("raw", identity, { name: "ECDSA", namedCurve: "P-256" }, false, ["verify"]),
    );
    return yield* subtle("check Forge's signature", () =>
      crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, key, signature, message),
    );
  });

export class Share extends Data.Class<{ readonly private_key: CryptoKey; readonly public_key: Bytes }> {}

export const new_share = Effect.gen(function* () {
  const pair = yield* subtle("make a key share", () =>
    crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, false, ["deriveBits"]),
  );
  const raw = yield* subtle("read the key share", () => crypto.subtle.exportKey("raw", pair.publicKey));
  return new Share({ private_key: pair.privateKey, public_key: new Uint8Array(raw) });
});

export type Side = "browser" | "forge";

export class Session extends Data.Class<{
  readonly seal_key: CryptoKey;
  readonly open_key: CryptoKey;
  readonly sealed: Ref.Ref<number>;
  readonly opened: Ref.Ref<number>;
}> {}

export const session_from_secret = (secret: Bytes, salt: Bytes, side: Side) =>
  Effect.gen(function* () {
    const base = yield* subtle("prepare the session secret", () =>
      crypto.subtle.importKey("raw", secret, "HKDF", false, ["deriveKey"]),
    );
    const direction = (info: string, usage: KeyUsage) =>
      subtle("derive a session key", () =>
        crypto.subtle.deriveKey(
          { name: "HKDF", hash: "SHA-256", salt, info: encoder.encode(info) },
          base,
          { name: "AES-GCM", length: 256 },
          false,
          [usage],
        ),
      );
    const [outgoing, incoming] = side === "browser" ? [browser_to_forge, forge_to_browser] : [forge_to_browser, browser_to_forge];
    return new Session({
      seal_key: yield* direction(outgoing, "encrypt"),
      open_key: yield* direction(incoming, "decrypt"),
      sealed: yield* Ref.make(0),
      opened: yield* Ref.make(0),
    });
  });

export const agree = (share: Share, theirs: Bytes, salt: Bytes, side: Side) =>
  Effect.gen(function* () {
    const peer = yield* subtle("read the other side's key share", () =>
      crypto.subtle.importKey("raw", theirs, { name: "ECDH", namedCurve: "P-256" }, false, []),
    );
    const secret = yield* subtle("agree on a session secret", () =>
      crypto.subtle.deriveBits({ name: "ECDH", public: peer }, share.private_key, 256),
    );
    return yield* session_from_secret(new Uint8Array(secret), salt, side);
  });

const frame_nonce = (counter: number): Bytes => {
  const nonce = new Uint8Array(12);
  new DataView(nonce.buffer).setBigUint64(4, BigInt(counter));
  return nonce;
};

export const seal = (session: Session, text: string) =>
  Effect.gen(function* () {
    const counter = yield* Ref.getAndUpdate(session.sealed, (count) => count + 1);
    const sealed = yield* subtle("seal a frame", () =>
      crypto.subtle.encrypt({ name: "AES-GCM", iv: frame_nonce(counter) }, session.seal_key, encoder.encode(text)),
    );
    return new Uint8Array(sealed) as Bytes;
  });

export const open = (session: Session, sealed: Bytes) =>
  Effect.gen(function* () {
    const counter = yield* Ref.getAndUpdate(session.opened, (count) => count + 1);
    const plain = yield* subtle(`open frame ${counter}`, () =>
      crypto.subtle.decrypt({ name: "AES-GCM", iv: frame_nonce(counter) }, session.open_key, sealed),
    );
    return yield* Effect.try({
      try: () => decoder.decode(plain),
      catch: () => new KeyError({ step: `open frame ${counter}`, message: "the frame isn't UTF-8 text" }),
    });
  });
