import { Either, Option } from "effect";
import { describe, expect, test } from "vitest";
import {
  AgentTab,
  Badge,
  adopt_popup,
  add,
  badge_of,
  begin_call,
  claim,
  empty_registry,
  end_call,
  idle_after_ms,
  idle_tabs,
  lend,
  remove,
  resolve,
  set_waiting,
  visible_to,
} from "../../src/tabs/registry.ts";

const agent = (tab: number, thread: string, extra: Partial<AgentTab> = {}) =>
  AgentTab.make({
    tab,
    thread,
    title: "Fix the login page",
    name: Option.none(),
    allowed_origins: Option.none(),
    read_only: false,
    keep_open: false,
    last_used: 0,
    ...extra,
  });

const kind_of = (result: Either.Either<unknown, { readonly kind: string }>) =>
  Option.map(Either.getLeft(result), (error) => error.kind);

describe("tab ownership", () => {
  const registry = lend(add(add(empty_registry, agent(1, "a", { name: Option.some("docs") })), agent(2, "b")), 3, 0);

  test("a thread reaches its own tabs by handle or name, and lent tabs", () => {
    expect(Either.map(resolve(registry, "a", "t1"), (entry) => entry.tab)).toEqual(Either.right(1));
    expect(Either.map(resolve(registry, "a", "docs"), (entry) => entry.tab)).toEqual(Either.right(1));
    expect(Either.map(resolve(registry, "b", "t3"), (entry) => entry.tab)).toEqual(Either.right(3));
  });

  test("other threads' tabs are not_yours and names are per thread", () => {
    expect(kind_of(resolve(registry, "b", "t1"))).toEqual(Option.some("not_yours"));
    expect(kind_of(resolve(registry, "b", "docs"))).toEqual(Option.some("no_tab"));
    expect(kind_of(resolve(registry, "a", "t99"))).toEqual(Option.some("no_tab"));
    expect(kind_of(resolve(remove(registry, 1), "a", "t1"))).toEqual(Option.some("no_tab"));
  });

  test("tabs lists the thread's tabs and every lent tab no thread has used yet", () => {
    expect(visible_to(registry, "a").map((entry) => entry.tab)).toEqual([1, 3]);
    expect(visible_to(registry, "b").map((entry) => entry.tab)).toEqual([2, 3]);
  });

  test("a lent tab belongs to the first thread that uses it until it's lent again", () => {
    const used = claim(registry, 3, "a");
    expect(Either.map(resolve(used, "a", "t3"), (entry) => entry.tab)).toEqual(Either.right(3));
    expect(kind_of(resolve(used, "b", "t3"))).toEqual(Option.some("not_yours"));
    expect(visible_to(used, "b").map((entry) => entry.tab)).toEqual([2]);
    expect(kind_of(resolve(claim(used, 3, "b"), "b", "t3"))).toEqual(Option.some("not_yours"));
    expect(Either.map(resolve(lend(remove(used, 3), 3, 0), "b", "t3"), (entry) => entry.tab)).toEqual(Either.right(3));
  });

  test("popups of agent tabs join the opener's thread with its guardrails but not its name", () => {
    const guarded = add(empty_registry, agent(1, "a", { name: Option.some("shop"), read_only: true }));
    const popup = adopt_popup(guarded, 1, 7, 50);
    expect(popup).toEqual(Option.some(agent(7, "a", { read_only: true, last_used: 50 })));
    expect(adopt_popup(lend(empty_registry, 3, 0), 3, 8, 0)).toEqual(Option.none());
  });
});

describe("idle cleanup", () => {
  const later = idle_after_ms;

  test("only agent tabs untouched for the idle period close", () => {
    const registry = add(add(lend(empty_registry, 3, 0), agent(1, "a")), agent(2, "a", { last_used: 5 }));
    expect(idle_tabs(registry, later, [])).toEqual([1]);
    expect(idle_tabs(registry, later + 5, [])).toEqual(expect.arrayContaining([1, 2]));
  });

  test("running calls, waiting handoffs and keep_open hold a tab open", () => {
    const base = add(add(add(empty_registry, agent(1, "a")), agent(2, "a")), agent(3, "a", { keep_open: true }));
    const running = begin_call(base, 1, 0);
    const waiting = set_waiting(running, 2, true);
    expect(idle_tabs(waiting, later, [])).toEqual([]);
    const finished = set_waiting(end_call(waiting, 1, 0), 2, false);
    expect([...idle_tabs(finished, later, [])].sort()).toEqual([1, 2]);
  });

  test("a tab the user is looking at never closes", () => {
    const registry = add(empty_registry, agent(1, "a"));
    expect(idle_tabs(registry, later, [1])).toEqual([]);
  });

  test("ending a call counts as use", () => {
    const registry = end_call(begin_call(add(empty_registry, agent(1, "a")), 1, 0), 1, later);
    expect(idle_tabs(registry, later + 1, [])).toEqual([]);
    expect(idle_tabs(registry, later * 2, [])).toEqual([1]);
  });
});

describe("badges", () => {
  test("lent tabs show ON, calls show RUN and handoffs WAIT", () => {
    const lent = lend(add(empty_registry, agent(1, "a")), 3, 0);
    expect(badge_of(lent, 3)).toEqual(Badge.On());
    expect(badge_of(lent, 1)).toEqual(Badge.Clear());
    expect(badge_of(begin_call(lent, 1, 0), 1)).toEqual(Badge.Run());
    expect(badge_of(set_waiting(begin_call(lent, 3, 0), 3, true), 3)).toEqual(Badge.Wait());
    expect(badge_of(end_call(begin_call(lent, 3, 0), 3, 0), 3)).toEqual(Badge.On());
    expect(badge_of(remove(lent, 3), 3)).toEqual(Badge.Clear());
  });
});
