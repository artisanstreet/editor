import { Either, Option } from "effect";
import { describe, expect, test } from "vitest";
import { allows, parse_patterns } from "../../src/origins/allowlist.ts";

const allowed = (patterns: ReadonlyArray<string>, url: string) => allows(Either.getOrThrow(parse_patterns(patterns)), url);

describe("allowed_origins", () => {
  test("a full origin matches only that scheme, host and port", () => {
    expect(allowed(["https://example.com"], "https://example.com/login?next=1")).toBe(true);
    expect(allowed(["https://example.com"], "https://example.com:443/")).toBe(true);
    expect(allowed(["https://example.com"], "http://example.com/")).toBe(false);
    expect(allowed(["https://example.com"], "https://example.com:8443/")).toBe(false);
    expect(allowed(["https://example.com"], "https://evil-example.com/")).toBe(false);
    expect(allowed(["https://example.com"], "https://example.com.evil.net/")).toBe(false);
  });

  test("an explicit default port matches the same origin written without it", () => {
    expect(allowed(["https://example.com:443"], "https://example.com/")).toBe(true);
    expect(allowed(["http://example.com:80"], "http://example.com/")).toBe(true);
    expect(allowed(["https://example.com:80"], "https://example.com/")).toBe(false);
  });

  test("a bare host allows http and https on default ports", () => {
    expect(allowed(["Example.COM"], "http://example.com/")).toBe(true);
    expect(allowed(["example.com"], "https://example.com/")).toBe(true);
    expect(allowed(["example.com"], "https://www.example.com/")).toBe(false);
    expect(allowed(["example.com"], "ftp://example.com/")).toBe(false);
  });

  test("a wildcard covers the domain and its subdomains", () => {
    expect(allowed(["*.example.com"], "https://example.com/")).toBe(true);
    expect(allowed(["*.example.com"], "https://a.b.example.com/")).toBe(true);
    expect(allowed(["*.example.com"], "https://notexample.com/")).toBe(false);
  });

  test("ports are explicit or wildcarded", () => {
    expect(allowed(["http://127.0.0.1:8080"], "http://127.0.0.1:8080/x")).toBe(true);
    expect(allowed(["http://127.0.0.1:8080"], "http://127.0.0.1:8081/x")).toBe(false);
    expect(allowed(["localhost:*"], "http://localhost:3000/")).toBe(true);
    expect(allowed(["localhost"], "http://localhost:3000/")).toBe(false);
  });

  test("blank documents stay reachable, other opaque urls do not", () => {
    expect(allowed(["example.com"], "about:blank")).toBe(true);
    expect(allowed(["example.com"], "data:text/html,hi")).toBe(false);
    expect(allowed(["example.com"], "javascript:alert(1)")).toBe(false);
    expect(allowed(["example.com"], "not a url")).toBe(false);
  });

  test("malformed entries are refused as invalid arguments", () => {
    const refused = parse_patterns(["https://example.com", "*"]);
    expect(Either.isLeft(refused)).toBe(true);
    expect(Option.map(Either.getLeft(refused), (error) => error.kind)).toEqual(Option.some("invalid"));
    expect(Either.isLeft(parse_patterns(["exa mple.com"]))).toBe(true);
  });
});
