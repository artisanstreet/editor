import { Effect, Option } from "effect";
import { Device } from "./keys.ts";
import { StorageError } from "./settings.ts";

const database = "artisan";
const devices = "devices";

const problem = (error: DOMException | null) => error?.message ?? "IndexedDB gave no reason";

const opened = (step: string) =>
  Effect.async<IDBDatabase, StorageError>((resume) => {
    const request = indexedDB.open(database, 1);
    request.onupgradeneeded = () => request.result.createObjectStore(devices);
    request.onsuccess = () => resume(Effect.succeed(request.result));
    request.onerror = () => resume(Effect.fail(new StorageError({ step, message: problem(request.error) })));
  });

const within = <A>(step: string, mode: IDBTransactionMode, act: (store: IDBObjectStore) => IDBRequest<A>) =>
  Effect.acquireUseRelease(
    opened(step),
    (db) =>
      Effect.async<A, StorageError>((resume) => {
        const transaction = db.transaction(devices, mode);
        const request = act(transaction.objectStore(devices));
        transaction.oncomplete = () => resume(Effect.succeed(request.result));
        transaction.onerror = () => resume(Effect.fail(new StorageError({ step, message: problem(transaction.error) })));
        transaction.onabort = () => resume(Effect.fail(new StorageError({ step, message: problem(transaction.error) })));
      }),
    (db) => Effect.sync(() => db.close()),
  );

const is_device = (value: unknown): value is { signing: CryptoKey; identity: Uint8Array<ArrayBuffer> } =>
  typeof value === "object" &&
  value !== null &&
  "signing" in value &&
  value.signing instanceof CryptoKey &&
  "identity" in value &&
  value.identity instanceof Uint8Array;

export const keep_device = (browser: string, device: Device) =>
  within("keep this browser's key", "readwrite", (store) =>
    store.put({ signing: device.signing, identity: device.identity }, browser),
  ).pipe(Effect.asVoid);

export const read_device = (browser: string) =>
  within("read this browser's key", "readonly", (store) => store.get(browser)).pipe(
    Effect.map((value: unknown) =>
      is_device(value) ? Option.some(new Device({ signing: value.signing, identity: value.identity })) : Option.none(),
    ),
  );

export const forget_devices = within("forget this browser's keys", "readwrite", (store) => store.clear()).pipe(
  Effect.asVoid,
);
