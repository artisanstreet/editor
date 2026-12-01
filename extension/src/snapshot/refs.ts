import { Data, Either, HashMap, Option, pipe } from "effect";
import { CallError, call_error } from "../protocol/call-error.ts";

export class RefState extends Data.Class<{
  readonly next: number;
  readonly by_backend: HashMap.HashMap<number, number>;
  readonly current: HashMap.HashMap<number, number>;
}> {}

export const empty_refs = new RefState({ next: 1, by_backend: HashMap.empty(), current: HashMap.empty() });

export const begin_snapshot = (state: RefState) => new RefState({ ...state, current: HashMap.empty() });

export const assign = (state: RefState, backend: number): readonly [string, RefState] =>
  Option.match(HashMap.get(state.by_backend, backend), {
    onSome: (number) => [`e${number}`, new RefState({ ...state, current: HashMap.set(state.current, number, backend) })] as const,
    onNone: () =>
      [
        `e${state.next}`,
        new RefState({
          next: state.next + 1,
          by_backend: HashMap.set(state.by_backend, backend, state.next),
          current: HashMap.set(state.current, state.next, backend),
        }),
      ] as const,
  });

export const lookup = (state: RefState, ref: string): Either.Either<number, CallError> =>
  pipe(
    Option.fromNullable(/^e(\d+)$/.exec(ref.trim())?.[1]),
    Option.map(Number),
    Option.match({
      onNone: () => Either.left(call_error("no_ref", `${ref} is not a ref; refs look like e12 and come from snapshot`)),
      onSome: (number) =>
        pipe(
          HashMap.get(state.current, number),
          Either.fromOption(() =>
            number < state.next
              ? call_error("stale_ref", `${ref} is from an older snapshot; take a new snapshot`)
              : call_error("no_ref", `${ref} does not exist; take a snapshot first`),
          ),
        ),
    }),
  );
