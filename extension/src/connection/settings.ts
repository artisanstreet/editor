import { Data, Effect, Either, Option, Schema, pipe } from "effect";
import { message_of } from "../cdp/send.ts";
import { normalised_code } from "./keys.ts";
import { PairRequest } from "./messages.ts";

export const default_address = "127.0.0.1:47901";

const Stored = Schema.Struct({
  address: Schema.optional(Schema.String),
  browser: Schema.optional(Schema.String),
  forge: Schema.optional(Schema.String),
});

export class Pairing extends Data.Class<{ readonly browser: string; readonly forge: string }> {}

export class Settings extends Data.Class<{
  readonly address: string;
  readonly pairing: Option.Option<Pairing>;
}> {}

export class StorageError extends Data.TaggedError("StorageError")<{ readonly step: string; readonly message: string }> {}

const non_empty = (value: string | undefined) => Option.filter(Option.fromNullable(value?.trim()), (text) => text.length > 0);

export const settings_from = (raw: unknown): Settings =>
  pipe(
    Schema.decodeUnknownOption(Stored)(raw),
    Option.getOrElse((): typeof Stored.Type => ({})),
    (stored) =>
      new Settings({
        address: Option.getOrElse(non_empty(stored.address), () => default_address),
        pairing: Option.map(
          Option.all([non_empty(stored.browser), non_empty(stored.forge)]),
          ([browser, forge]) => new Pairing({ browser, forge }),
        ),
      }),
  );

export const load_settings = Effect.tryPromise({
  try: () => chrome.storage.local.get(["address", "browser", "forge"]),
  catch: (error) => new StorageError({ step: "load settings", message: message_of(error) }),
}).pipe(Effect.map(settings_from));

export const save_pairing = (pairing: Pairing, address: string) =>
  Effect.tryPromise({
    try: async () => {
      await chrome.storage.local.set({ browser: pairing.browser, forge: pairing.forge, address });
      await chrome.storage.local.remove(["key", "name"]);
    },
    catch: (error) => new StorageError({ step: "save pairing", message: message_of(error) }),
  });

export const forget_pairing = Effect.tryPromise({
  try: () => chrome.storage.local.remove(["browser", "forge", "key", "name"]),
  catch: (error) => new StorageError({ step: "forget pairing", message: message_of(error) }),
});

const alphabet = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

export const pairing_request = (input: string) => {
  const text = normalised_code(input);
  const code = text.slice(0, 8);
  const route = [...text.slice(8)].reduce((value, letter) => value * 32 + alphabet.indexOf(letter), 0);
  const port = route % 65536;
  return Option.liftPredicate(text, (value) => /^[A-HJ-NP-Z2-9]{8}$/.test(value) ||
    (/^[A-HJ-NP-Z2-9]{8}[A-D][A-HJ-NP-Z2-9]{3}$/.test(value) && port !== 0)).pipe(
    Option.map((value) => PairRequest.make({
      code,
      address: value.length === 8 ? default_address : `${route >= 65536 ? "[::1]" : "127.0.0.1"}:${port}`,
    })),
  );
};

const pending_key = "pending_pair";

export const read_pending_pair = Effect.tryPromise({
  try: () => chrome.storage.session.get(pending_key),
  catch: (error) => new StorageError({ step: "read the pairing request", message: message_of(error) }),
}).pipe(Effect.map((stored) => Schema.decodeUnknownOption(PairRequest)(stored[pending_key])));

export const hold_pending_pair = (request: PairRequest) =>
  Effect.tryPromise({
    try: () => chrome.storage.session.set({ [pending_key]: Schema.encodeSync(PairRequest)(request) }),
    catch: (error) => new StorageError({ step: "hold the pairing request", message: message_of(error) }),
  });

export const drop_any_pending_pair = Effect.tryPromise({
  try: () => chrome.storage.session.remove(pending_key),
  catch: (error) => new StorageError({ step: "drop the pairing request", message: message_of(error) }),
});

export const drop_pending_pair = (code: string) =>
  Effect.flatMap(read_pending_pair, (held) =>
    Option.exists(held, (request) => request.code === code)
      ? Effect.tryPromise({
          try: () => chrome.storage.session.remove(pending_key),
          catch: (error) => new StorageError({ step: "drop the pairing request", message: message_of(error) }),
        })
      : Effect.void,
  );

const loopback_hosts = ["127.0.0.1", "localhost", "[::1]"];

export const socket_url = (address: string): Either.Either<string, string> =>
  pipe(
    address.trim(),
    (text) => (/^wss?:\/\//i.test(text) ? text : `ws://${text}/`),
    (text) => Either.try({ try: () => new URL(text), catch: () => `${address} is not a valid address` }),
    Either.filterOrLeft(
      (url) => url.protocol === "ws:" || url.protocol === "wss:",
      () => `${address} is not a valid address`,
    ),
    Either.filterOrLeft(
      (url) => loopback_hosts.includes(url.hostname),
      () => `Forge listens for browsers on this computer only; ${address} isn't on this computer`,
    ),
    Either.map((url) => url.href),
  );

type UserAgentData = { readonly brands?: ReadonlyArray<{ readonly brand: string }> };

export const product = () =>
  pipe(
    (navigator as Navigator & { readonly userAgentData?: UserAgentData }).userAgentData?.brands ?? [],
    (brands) => brands.map((entry) => entry.brand),
    (brands) => brands.find((brand) => !/not.*brand|chromium/i.test(brand)) ?? brands.find((brand) => /chromium/i.test(brand)),
    Option.fromNullable,
    Option.map((brand) => brand.replace(/^Google /, "")),
    Option.getOrElse(() => "Chromium"),
  );
