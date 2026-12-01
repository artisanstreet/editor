import { Effect, Option, Schema } from "effect";
import { message_of } from "../cdp/send.ts";
import { RefusalReason } from "../protocol/frames.ts";

export const Status = Schema.Union(
  Schema.TaggedStruct("Unpaired", {}),
  Schema.TaggedStruct("Connecting", { address: Schema.String }),
  Schema.TaggedStruct("Connected", { address: Schema.String, forge_version: Schema.String }),
  Schema.TaggedStruct("Offline", { address: Schema.String, problem: Schema.String, retry_at: Schema.Number }),
  Schema.TaggedStruct("Refused", { reason: RefusalReason, message: Schema.String }),
);
export type Status = typeof Status.Type;
export const [Unpaired, Connecting, Connected, Offline, Refused] = Status.members;

const status_key = "status";

export const publish_status = (status: Status) =>
  Effect.tryPromise({
    try: () => chrome.storage.session.set({ [status_key]: Schema.encodeSync(Status)(status) }),
    catch: message_of,
  }).pipe(Effect.catchAll((message) => Effect.logWarning(`publish status: ${message}`)));

export const read_status = Effect.tryPromise({
  try: () => chrome.storage.session.get(status_key),
  catch: message_of,
}).pipe(
  Effect.map((stored) => Schema.decodeUnknownOption(Status)(stored[status_key])),
  Effect.orElseSucceed(() => Option.none<Status>()),
);

export const status_from_change = (value: unknown) => Schema.decodeUnknownOption(Status)(value);

export { status_key };
