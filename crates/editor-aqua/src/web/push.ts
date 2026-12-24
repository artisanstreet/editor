import { Option, Schema } from "effect";

const route = Schema.String.pipe(Schema.pattern(/^[a-zA-Z0-9_.-]{1,128}\|[a-zA-Z0-9_.-]{1,128}$/));
const message = Schema.parseJson(
  Schema.Struct({
    title: Schema.Literal("Artisan Editor"),
    body: Schema.String.pipe(Schema.nonEmptyString(), Schema.maxLength(180)),
    tag: route,
  }),
);

export const decode = Schema.decodeUnknown(message);
export const thread = (tag: string) =>
  Option.map(Schema.decodeUnknownOption(route)(tag), (id) => id.replace("|", "/"));

type Page = Pick<WindowClient, "visibilityState"> & { readonly path: string | null };

export const watching = (pages: readonly Page[], tag: string) =>
  Option.exists(thread(tag), (path) =>
    pages.some((page) => page.visibilityState === "visible" && page.path === path),
  );

export const destination = <P extends Page>(pages: readonly P[], path: string) =>
  pages.find((page) => page.path === path) ??
  pages.find((page) => page.visibilityState === "visible") ??
  pages[0];
