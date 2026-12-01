import { Array, Either, Match, Option, Schema, pipe } from "effect";
import { CallError, call_error } from "../protocol/call-error.ts";

export const HostPattern = Schema.Union(
  Schema.TaggedStruct("Exact", { host: Schema.String }),
  Schema.TaggedStruct("Subdomains", { suffix: Schema.String }),
);
export type HostPattern = typeof HostPattern.Type;

export const PortPattern = Schema.Union(
  Schema.TaggedStruct("DefaultPort", {}),
  Schema.TaggedStruct("AnyPort", {}),
  Schema.TaggedStruct("Port", { port: Schema.String }),
);
export type PortPattern = typeof PortPattern.Type;

export const OriginPattern = Schema.Struct({
  scheme: Schema.OptionFromNullOr(Schema.String),
  host: HostPattern,
  port: PortPattern,
});
export type OriginPattern = typeof OriginPattern.Type;

const [Exact, Subdomains] = HostPattern.members;
const [DefaultPort, AnyPort, Port] = PortPattern.members;

const parse_url = (text: string): Option.Option<URL> =>
  Either.try(() => new URL(text)).pipe(Either.getRight);

const invalid = (pattern: string, why: string) =>
  call_error("invalid", `allowed_origins entry ${JSON.stringify(pattern)} ${why}`);

const split_scheme = (pattern: string) =>
  pipe(
    pattern.indexOf("://"),
    (at) =>
      at < 0
        ? { scheme: Option.none<string>(), rest: pattern }
        : { scheme: Option.some(pattern.slice(0, at).toLowerCase()), rest: pattern.slice(at + 3) },
  );

const split_port = (authority: string) =>
  pipe(authority.match(/^(.*?)(?::(\*|\d+))?$/), (match) => ({
    host: match?.[1] ?? authority,
    port: Option.fromNullable(match?.[2]),
  }));

export const parse_pattern = (pattern: string): Either.Either<OriginPattern, CallError> => {
  const trimmed = pattern.trim();
  const { scheme, rest } = split_scheme(trimmed);
  const authority = rest.split("/")[0] ?? "";
  const { host, port } = split_port(authority);
  const wildcard = host.startsWith("*.");
  const bare_host = wildcard ? host.slice(2) : host;
  const normalised = pipe(
    parse_url(`http://${bare_host}`),
    Option.filter((url) => url.hostname.length > 0 && !bare_host.includes("*")),
    Option.map((url) => url.hostname),
  );
  return Option.match(normalised, {
    onNone: () => Either.left(invalid(pattern, "is not an origin like https://example.com or *.example.com")),
    onSome: (hostname) =>
      Either.right(
        OriginPattern.make({
          scheme,
          host: wildcard ? Subdomains.make({ suffix: hostname }) : Exact.make({ host: hostname }),
          port: Option.match(port, {
            onNone: () => DefaultPort.make({}),
            onSome: (value) => (value === "*" ? AnyPort.make({}) : Port.make({ port: String(Number(value)) })),
          }),
        }),
      ),
  });
};

export const parse_patterns = (patterns: ReadonlyArray<string>) =>
  Either.all(Array.map(patterns, parse_pattern));

const scheme_matches = (pattern: OriginPattern, url: URL) =>
  Option.match(pattern.scheme, {
    onNone: () => url.protocol === "http:" || url.protocol === "https:",
    onSome: (scheme) => url.protocol === `${scheme}:`,
  });

const host_matches = (pattern: HostPattern, hostname: string) =>
  Match.value(pattern).pipe(
    Match.tagsExhaustive({
      Exact: ({ host }) => hostname === host,
      Subdomains: ({ suffix }) => hostname === suffix || hostname.endsWith(`.${suffix}`),
    }),
  );

const default_port = (protocol: string) =>
  Match.value(protocol).pipe(
    Match.when("https:", () => "443"),
    Match.when("http:", () => "80"),
    Match.orElse(() => ""),
  );

const port_matches = (pattern: PortPattern, url: URL) =>
  Match.value(pattern).pipe(
    Match.tagsExhaustive({
      DefaultPort: () => url.port === "",
      AnyPort: () => true,
      Port: ({ port }) => url.port === port || (url.port === "" && default_port(url.protocol) === port),
    }),
  );

const always_allowed = (url: URL) => url.href === "about:blank" || url.href === "about:srcdoc";

export const allows = (patterns: ReadonlyArray<OriginPattern>, target: string): boolean =>
  Option.match(parse_url(target), {
    onNone: () => false,
    onSome: (url) =>
      always_allowed(url) ||
      patterns.some(
        (pattern) => scheme_matches(pattern, url) && host_matches(pattern.host, url.hostname) && port_matches(pattern.port, url),
      ),
  });

export const origin_of = (target: string): string =>
  Option.match(parse_url(target), {
    onNone: () => target,
    onSome: (url) => (url.origin === "null" ? `${url.protocol}` : url.origin),
  });
