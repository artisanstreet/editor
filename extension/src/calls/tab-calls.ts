import { Data, Deferred, Effect, Option, Schema, Scope, pipe } from "effect";
import { CallError } from "../protocol/call-error.ts";
import { RefState, empty_refs } from "../snapshot/refs.ts";

export const Outcome = Schema.Literal("continued", "closed", "taken_back", "timeout");
export type Outcome = typeof Outcome.Type;

export class PendingHandoff extends Data.Class<{
  readonly call: string;
  readonly outcome: Deferred.Deferred<Outcome>;
  readonly cleaned: Deferred.Deferred<void>;
}> {}

const locks = new Map<number, Effect.Semaphore>();
const aborts = new Map<number, Map<string, Deferred.Deferred<never, CallError>>>();
const handoffs = new Map<number, PendingHandoff>();

type Snapshot = Data.TaggedEnum<{
  Saved: { readonly state: RefState };
  Unsaved: { readonly state: RefState };
}>;
const Snapshot = Data.taggedEnum<Snapshot>();
const refs = new Map<number, Snapshot>();

export const lock_for = (tab: number) =>
  Effect.sync(() =>
    pipe(Option.fromNullable(locks.get(tab)), Option.getOrElse(() => {
      const created = Effect.unsafeMakeSemaphore(1);
      locks.set(tab, created);
      return created;
    })),
  );

export const abort_signal = (tab: number, call: string): Effect.Effect<Deferred.Deferred<never, CallError>, never, Scope.Scope> =>
  Effect.acquireRelease(
    Effect.tap(Deferred.make<never, CallError>(), (signal) =>
      Effect.sync(() => {
        const calls = aborts.get(tab) ?? new Map<string, Deferred.Deferred<never, CallError>>();
        calls.set(call, signal);
        aborts.set(tab, calls);
      }),
    ),
    () =>
      Effect.sync(() => {
        const calls = aborts.get(tab);
        calls?.delete(call);
        calls?.size === 0 && aborts.delete(tab);
      }),
  );

export const abort_tab = (tab: number, error: CallError, spare: ReadonlyArray<string>) =>
  Effect.forEach(
    [...(aborts.get(tab)?.entries() ?? [])].filter(([call]) => !spare.includes(call)),
    ([, signal]) => Deferred.fail(signal, error),
    { discard: true },
  );

export const pending_handoff = (tab: number, call: string): Effect.Effect<PendingHandoff, never, Scope.Scope> =>
  Effect.acquireRelease(
    Effect.gen(function* () {
      const pending = new PendingHandoff({
        call,
        outcome: yield* Deferred.make<Outcome>(),
        cleaned: yield* Deferred.make<void>(),
      });
      handoffs.set(tab, pending);
      return pending;
    }),
    (pending) => Effect.sync(() => handoffs.get(tab) === pending && handoffs.delete(tab)),
  );

export const finish_handoff = (tab: number, outcome: Outcome): Effect.Effect<Option.Option<PendingHandoff>> =>
  pipe(
    Option.fromNullable(handoffs.get(tab)),
    Option.match({
      onNone: () => Effect.succeed(Option.none<PendingHandoff>()),
      onSome: (pending) => Effect.as(Deferred.succeed(pending.outcome, outcome), Option.some(pending)),
    }),
  );

export const spared_call = (pending: Option.Option<PendingHandoff>): ReadonlyArray<string> =>
  Option.toArray(Option.map(pending, (found) => found.call));

export const await_cleanup = (pending: Option.Option<PendingHandoff>) =>
  Option.match(pending, {
    onNone: () => Effect.void,
    onSome: (found) => Effect.asVoid(Effect.timeoutOption(Deferred.await(found.cleaned), "3 seconds")),
  });

export const is_waiting = (tab: number) => handoffs.has(tab);

const next_ref_key = (tab: number) => `next_ref_t${tab}`;

const NextRef = Schema.Number.pipe(Schema.int(), Schema.positive());

const restored_refs = (tab: number) =>
  Effect.tryPromise(() => chrome.storage.session.get(next_ref_key(tab))).pipe(
    Effect.map((stored) =>
      Option.match(Schema.decodeUnknownOption(NextRef)(stored[next_ref_key(tab)]), {
        onNone: () => empty_refs,
        onSome: (next) => new RefState({ ...empty_refs, next }),
      }),
    ),
    Effect.orElseSucceed(() => empty_refs),
  );

export const refs_of = (tab: number) =>
  Option.match(Option.fromNullable(refs.get(tab)), {
    onSome: (snapshot) => Effect.succeed(snapshot.state),
    onNone: () => restored_refs(tab),
  });

export const set_refs = (tab: number, state: RefState) =>
  Effect.suspend(() => {
    const previous = refs.get(tab);
    const saved = Snapshot.Saved({ state });
    const unchanged =
      previous !== undefined &&
      Snapshot.$is("Saved")(previous) &&
      previous.state.next === state.next;
    const snapshot = unchanged ? saved : Snapshot.Unsaved({ state });
    refs.set(tab, snapshot);
    return unchanged
      ? Effect.void
      : Effect.tryPromise(() =>
          chrome.storage.session.set({ [next_ref_key(tab)]: state.next }),
        ).pipe(
          Effect.tap(() =>
            Effect.sync(() => (refs.get(tab) === snapshot ? void refs.set(tab, saved) : undefined)),
          ),
          Effect.catchAll((error) =>
            Effect.logWarning(`remember the next ref for t${tab}: ${String(error)}`),
          ),
        );
  });

export const forget_tab = (tab: number) =>
  Effect.sync(() => {
    refs.delete(tab);
  });

export const retire_tab = (tab: number) =>
  Effect.zipRight(
    Effect.sync(() => {
      refs.delete(tab);
      aborts.has(tab) || locks.delete(tab);
    }),
    Effect.tryPromise(() => chrome.storage.session.remove(next_ref_key(tab))).pipe(
      Effect.catchAll((error) => Effect.logWarning(`forget the next ref for closed t${tab}: ${String(error)}`)),
    ),
  );

export const handed_off_by = (tab: number): Option.Option<string> =>
  Option.map(Option.fromNullable(handoffs.get(tab)), (pending) => pending.call);
