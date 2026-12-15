import { Schema } from "effect";

export const PairRequest = Schema.TaggedStruct("Pair", {
  code: Schema.String,
  address: Schema.String,
});
export type PairRequest = typeof PairRequest.Type;

export const Request = Schema.Union(
  Schema.TaggedStruct("Pair", { code: Schema.String }),
  Schema.TaggedStruct("Unpair", {}),
  Schema.TaggedStruct("Retry", {}),
);
export type Request = typeof Request.Type;
export const [Pair, Unpair, Retry] = Request.members;

export const Reply = Schema.Union(
  Schema.TaggedStruct("Done", {}),
  Schema.TaggedStruct("Rejected", { message: Schema.String }),
);
export type Reply = typeof Reply.Type;
export const [Done, Rejected] = Reply.members;
