import { Schema } from "effect";

export const PairRequest = Schema.TaggedStruct("Pair", {
  code: Schema.String,
  name: Schema.String,
  address: Schema.String,
});
export type PairRequest = typeof PairRequest.Type;

export const Request = Schema.Union(
  PairRequest,
  Schema.TaggedStruct("Unpair", {}),
  Schema.TaggedStruct("SetAddress", { address: Schema.String }),
);
export type Request = typeof Request.Type;
export const [Pair, Unpair, SetAddress] = Request.members;

export const Reply = Schema.Union(
  Schema.TaggedStruct("Done", {}),
  Schema.TaggedStruct("Rejected", { message: Schema.String }),
);
export type Reply = typeof Reply.Type;
export const [Done, Rejected] = Reply.members;
