import { Clock, Data, Deferred, Duration, Effect, Either, FiberId, FiberMap, Match, Option, Queue, Ref, pipe } from "effect";
import { run_command } from "../commands/dispatch.ts";
import { call_error } from "../protocol/call-error.ts";
import { decode_command } from "../protocol/command.ts";
import {
  Call,
  Hello,
  Inbound,
  Pair,
  Prove,
  RefusalReason,
  call_id_of,
  decode_inbound,
  protocol_version,
  encode_outbound,
  Ping,
  result_frame,
} from "../protocol/frames.ts";
import { PairRequest } from "./messages.ts";
import { code_key, code_proof, fresh_nonce, paired_proof, proof } from "./proof.ts";
import { release_every_tab } from "../tabs/lifecycle.ts";
import {
  Pairing,
  Settings,
  drop_pending_pair,
  hold_pending_pair,
  load_settings,
  product,
  read_pending_pair,
  save_pairing,
  socket_url,
} from "./settings.ts";
import { Socket, SocketEvent, open_socket } from "./socket.ts";
import { Connected, Connecting, Offline, Refused, Unpaired, publish_status, read_status } from "./status.ts";

const ping_every = Duration.seconds(20);
const answer_within = Duration.seconds(10);
const pongs_missed_at_most = 2;

type RoundEnd = Data.TaggedEnum<{
  Kicked: {};
  Rejected: { readonly reason: RefusalReason; readonly message: string };
  Lost: { readonly connected: boolean; readonly problem: string };
  Impostor: { readonly address: string };
}>;
const RoundEnd = Data.taggedEnum<RoundEnd>();

type Intent = Data.TaggedEnum<{
  Pairing: { readonly address: string; readonly request: PairRequest; readonly replaces: Option.Option<string> };
  Returning: { readonly address: string; readonly pairing: Pairing };
}>;
const Intent = Data.taggedEnum<Intent>();

const wake = Ref.unsafeMake(Deferred.unsafeMake<void>(FiberId.none));

export const kick = Effect.gen(function* () {
  const fresh = yield* Deferred.make<void>();
  const previous = yield* Ref.getAndSet(wake, fresh);
  yield* Deferred.succeed(previous, undefined);
});

export const request_pairing = (request: PairRequest) =>
  Effect.zipRight(hold_pending_pair(request), kick);

const refused_retry_ms = 30_000;
const pair_tries_at_most = 3;
const pair_tries = Ref.unsafeMake<{ readonly code: string; readonly tries: number }>({ code: "", tries: 0 });

const count_pair_try = (code: string) =>
  Ref.modify(pair_tries, (held) => {
    const tries = held.code === code ? held.tries + 1 : 1;
    return [tries, { code, tries }];
  });

export const backoff_ms = (attempt: number) => Math.min(1000 * 2 ** attempt, 30_000);

const intent_of = (settings: Settings, pair: Option.Option<PairRequest>): Option.Option<Intent> =>
  Option.match(pair, {
    onSome: (request) =>
      Option.some(
        Intent.Pairing({
          address: request.address,
          request,
          replaces: Option.map(settings.pairing, (pairing) => pairing.browser),
        }),
      ),
    onNone: () => Option.map(settings.pairing, (pairing) => Intent.Returning({ address: settings.address, pairing })),
  });

const handle_call = (socket: Socket, call: Call) =>
  pipe(
    Either.match(decode_command(call.command), {
      onLeft: (problem) => Effect.succeed(Either.left(call_error("invalid", problem))),
      onRight: (command) => Effect.either(run_command(call.id, call.thread, command)),
    }),
    Effect.catchAllDefect((defect) =>
      Effect.zipRight(
        Effect.logError(`call ${call.id} crashed`, defect),
        Effect.succeed(Either.left(call_error("browser", `the extension failed: ${String(defect)}`))),
      ),
    ),
    Effect.tap((outcome) =>
      Effect.logInfo(
        `call ${call.id} thread ${call.thread.id}: ${Either.match(outcome, { onLeft: (error) => `error ${error.kind}`, onRight: () => "ok" })}`,
      ),
    ),
    Effect.flatMap((outcome) => socket.send(encode_outbound(result_frame(call.id, outcome)))),
  );

const answer_unreadable = (socket: Socket, text: string, problem: string) =>
  Option.match(call_id_of(text), {
    onNone: () => Effect.logWarning(`ignored an unreadable frame: ${problem}`),
    onSome: (id) =>
      socket.send(encode_outbound(result_frame(id, Either.left(call_error("invalid", `unreadable call: ${problem}`))))),
  });

const heartbeat = (socket: Socket, last_pong: Ref.Ref<number>) =>
  Effect.gen(function* () {
    yield* Effect.sleep(ping_every);
    const now = yield* Clock.currentTimeMillis;
    const quiet_ms = now - (yield* Ref.get(last_pong));
    yield* socket.send(encode_outbound(Ping.make({})));
    return quiet_ms > pongs_missed_at_most * Duration.toMillis(ping_every)
      ? Option.some(RoundEnd.Lost({ connected: true, problem: `Forge stopped answering pings for ${Math.round(quiet_ms / 1000)} s` }))
      : Option.none<RoundEnd>();
  }).pipe(
    Effect.repeat({ until: Option.isSome }),
    Effect.map(Option.getOrElse(() => RoundEnd.Lost({ connected: true, problem: "Forge stopped answering pings" }))),
  );

const serve = (socket: Socket) =>
  Effect.gen(function* () {
    const calls = yield* FiberMap.make<string>();
    const last_pong = yield* Ref.make(yield* Clock.currentTimeMillis);
    const handle_event = (event: SocketEvent): Effect.Effect<Option.Option<RoundEnd>> =>
      SocketEvent.$match(event, {
        Closed: ({ code }) => Effect.succeed(Option.some(RoundEnd.Lost({ connected: true, problem: `Forge closed the connection (${code})` }))),
        Message: ({ text }) =>
          Either.match(decode_inbound(text), {
            onLeft: (problem) => Effect.as(answer_unreadable(socket, text, problem), Option.none()),
            onRight: (frame) =>
              Effect.as(
                Match.value(frame).pipe(
                  Match.tag("call", (call) => FiberMap.run(calls, call.id, handle_call(socket, call)).pipe(Effect.asVoid)),
                  Match.tag("cancel", ({ id }) => FiberMap.remove(calls, id)),
                  Match.tag("pong", () => Effect.flatMap(Clock.currentTimeMillis, (now) => Ref.set(last_pong, now))),
                  Match.orElse(() => Effect.void),
                ),
                Option.none(),
              ),
          }),
      });
    const listen = Queue.take(socket.events).pipe(
      Effect.flatMap(handle_event),
      Effect.repeat({ until: Option.isSome }),
      Effect.map(Option.getOrElse(() => RoundEnd.Lost({ connected: true, problem: "connection ended" }))),
    );
    return yield* Effect.raceFirst(listen, heartbeat(socket, last_pong));
  });

const first_reply = (socket: Socket) =>
  Queue.take(socket.events).pipe(
    Effect.map(
      SocketEvent.$match({
        Closed: ({ code }) => Either.left(`Forge closed the connection (${code})`),
        Message: ({ text }) => decode_inbound(text),
      }),
    ),
    Effect.timeoutTo({
      duration: answer_within,
      onTimeout: (): Either.Either<Inbound, string> => Either.left("Forge did not answer"),
      onSuccess: (reply) => reply,
    }),
  );

const answered = (request: PairRequest) =>
  drop_pending_pair(request.code).pipe(Effect.catchAll((error) => Effect.logError(`${error.step}: ${error.message}`)));

const lost = (problem: string) => RoundEnd.Lost({ connected: false, problem });

const refused = (frame: Inbound) =>
  Match.value(frame).pipe(
    Match.tag("refused", (refusal) => RoundEnd.Rejected({ reason: refusal.reason, message: refusal.message })),
    Match.orElse(() => lost("Forge answered out of order")),
  );

const reply_or_end = (socket: Socket) =>
  Effect.flatMap(
    first_reply(socket),
    Either.match({ onLeft: (problem) => Effect.fail(lost(problem)), onRight: Effect.succeed }),
  );

const paired_frame = (frame: Inbound) =>
  Match.value(frame).pipe(
    Match.tag("paired", (paired) => Effect.succeed(paired)),
    Match.orElse((other) => Effect.fail(refused(other))),
  );

const challenge_frame = (frame: Inbound) =>
  Match.value(frame).pipe(
    Match.tag("challenge", (challenge) => Effect.succeed(challenge)),
    Match.orElse((other) => Effect.fail(refused(other))),
  );

const welcome_frame = (frame: Inbound) =>
  Match.value(frame).pipe(
    Match.tag("welcome", (welcome) => Effect.succeed(welcome)),
    Match.orElse((other) => Effect.fail(refused(other))),
  );

const pair_with = (socket: Socket, address: string, request: PairRequest, replaces: Option.Option<string>) =>
  Effect.gen(function* () {
    const tries = yield* count_pair_try(request.code);
    yield* Effect.when(
      Effect.zipRight(
        answered(request),
        Effect.fail(
          RoundEnd.Rejected({
            reason: "expired_code",
            message: `Pairing didn't go through after ${pair_tries_at_most} tries. Make a new code in the Artisan Editor.`,
          }),
        ),
      ),
      () => tries > pair_tries_at_most,
    );
    const nonce = yield* fresh_nonce;
    const key_of_code = yield* code_key(request.code);
    const sent_proof = yield* code_proof(key_of_code, nonce);
    yield* socket.send(
      encode_outbound(
        Pair.make({
          protocol: protocol_version,
          nonce,
          code_proof: sent_proof,
          name: request.name,
          product: product(),
          ...Option.match(replaces, { onNone: () => ({}), onSome: (browser) => ({ replaces: browser }) }),
        }),
      ),
    );
    const reply = yield* reply_or_end(socket);
    const paired = yield* paired_frame(reply).pipe(Effect.tapError(() => answered(request)));
    yield* Effect.filterOrFail(
      paired_proof(key_of_code, nonce, paired.key),
      (expected) => expected === paired.proof,
      () => RoundEnd.Impostor({ address }),
    );
    yield* answered(request);
    yield* release_every_tab.pipe(
      Effect.mapError((error) => lost(`the extension couldn't take back the tabs of its previous pairing (${error.message})`)),
    );
    yield* save_pairing(new Pairing({ browser: paired.browser, key: paired.key }), request.name, address).pipe(
      Effect.mapError((error) =>
        lost(
          `Forge paired this browser but the extension couldn't save its key (${error.message}); remove it in the Artisan Editor and pair again`,
        ),
      ),
    );
    yield* publish_status(Connected.make({ address, forge_version: paired.forge_version }));
    return yield* serve(socket);
  }).pipe(Effect.merge);

const return_to = (socket: Socket, address: string, pairing: Pairing) =>
  Effect.gen(function* () {
    const browser_nonce = yield* fresh_nonce;
    yield* socket.send(encode_outbound(Hello.make({ protocol: protocol_version, browser: pairing.browser, nonce: browser_nonce, product: product() })));
    const challenge = yield* Effect.flatMap(reply_or_end(socket), challenge_frame);
    yield* Effect.filterOrFail(
      proof("forge", pairing.key, browser_nonce, challenge.nonce),
      (expected) => expected === challenge.proof,
      () => RoundEnd.Impostor({ address }),
    );
    const answer = yield* proof("browser", pairing.key, browser_nonce, challenge.nonce);
    yield* socket.send(encode_outbound(Prove.make({ proof: answer })));
    const welcome = yield* Effect.flatMap(reply_or_end(socket), welcome_frame);
    yield* publish_status(Connected.make({ address, forge_version: welcome.forge_version }));
    return yield* serve(socket);
  }).pipe(Effect.merge);

const session = (url: string, intent: Intent) =>
  Effect.scoped(
    Effect.gen(function* () {
      return yield* open_socket(url).pipe(
        Effect.matchEffect({
          onFailure: (error) => Effect.succeed(lost(`can't reach Forge at ${intent.address}: ${error.message}`)),
          onSuccess: (socket) =>
            Intent.$match(intent, {
              Pairing: ({ address, request, replaces }) => pair_with(socket, address, request, replaces),
              Returning: ({ address, pairing }) => return_to(socket, address, pairing),
            }),
        }),
      );
    }),
  );

const refusal_text = (reason: RefusalReason, message: string) =>
  Match.value(reason).pipe(
    Match.when("bad_code", () => message || "That pairing code is not right. Check it in the Artisan Editor."),
    Match.when("expired_code", () => message || "That pairing code expired. Make a new one in the Artisan Editor."),
    Match.when("malformed", () => message || "Forge did not understand this extension."),
    Match.when("outdated", () =>
      message || "This extension is older or newer than your Forge. Rebuild the extension from the same Artisan version and reload it.",
    ),
    Match.orElse(() => "Pair again from the Artisan Editor."),
  );

const after_refusal = (reason: RefusalReason, message: string) =>
  publish_status(Refused.make({ reason, message: refusal_text(reason, message) }));

const idle_until_kicked = (signal: Deferred.Deferred<void>) =>
  Effect.gen(function* () {
    const status = yield* read_status;
    yield* Option.exists(status, (current) => current._tag === "Refused") ? Effect.void : publish_status(Unpaired.make({}));
    yield* Deferred.await(signal);
    return 0;
  });

const round = (attempt: number) =>
  Effect.gen(function* () {
    const signal = yield* Ref.get(wake);
    return yield* load_settings.pipe(
      Effect.matchEffect({
        onFailure: (error) => unreadable_settings(signal, attempt, error.message),
        onSuccess: (settings) => connect_with(signal, attempt, settings),
      }),
    );
  });

const unreadable_settings = (signal: Deferred.Deferred<void>, attempt: number, problem: string) =>
  Effect.gen(function* () {
    const delay = backoff_ms(attempt);
    yield* publish_status(
      Offline.make({ address: "", problem: `the extension couldn't read its settings: ${problem}`, retry_at: Date.now() + delay }),
    );
    yield* Effect.timeoutOption(Deferred.await(signal), delay);
    return attempt + 1;
  });

const connect_with = (signal: Deferred.Deferred<void>, attempt: number, settings: Settings) =>
  Effect.gen(function* () {
    const pair = yield* read_pending_pair.pipe(Effect.orElseSucceed(() => Option.none<PairRequest>()));
    return yield* Option.match(intent_of(settings, pair), {
      onNone: () => idle_until_kicked(signal),
      onSome: (intent) =>
        Either.match(socket_url(intent.address), {
          onLeft: (problem) =>
            Effect.gen(function* () {
              yield* publish_status(Offline.make({ address: intent.address, problem, retry_at: 0 }));
              yield* Deferred.await(signal);
              return 0;
            }),
          onRight: (url) =>
            Effect.gen(function* () {
              yield* publish_status(Connecting.make({ address: intent.address }));
              const end = yield* Effect.raceFirst(session(url, intent), Effect.as(Deferred.await(signal), RoundEnd.Kicked()));
              return yield* RoundEnd.$match(end, {
                Kicked: () => Effect.succeed(0),
                Impostor: ({ address }) =>
                  Effect.gen(function* () {
                    const delay = backoff_ms(attempt);
                    yield* publish_status(
                      Offline.make({
                        address,
                        problem: `something other than your Forge answered at ${address}; the extension trusted it with nothing`,
                        retry_at: Date.now() + delay,
                      }),
                    );
                    yield* Effect.timeoutOption(Deferred.await(signal), delay);
                    return attempt + 1;
                  }),
                Rejected: ({ reason, message }) =>
                  Effect.gen(function* () {
                    yield* after_refusal(reason, message);
                    yield* Effect.timeoutOption(Deferred.await(signal), refused_retry_ms);
                    return attempt + 1;
                  }),
                Lost: ({ connected, problem }) =>
                  Effect.gen(function* () {
                    const next = connected ? 0 : attempt;
                    const delay = backoff_ms(next);
                    yield* Effect.logInfo(`forge connection: ${problem}; retrying in ${delay} ms`);
                    yield* publish_status(Offline.make({ address: intent.address, problem, retry_at: Date.now() + delay }));
                    yield* Effect.timeoutOption(Deferred.await(signal), delay);
                    return next + 1;
                  }),
              });
            }),
        }),
    });
  });

export const connection_loop = Effect.iterate(0, { while: () => true, body: round });
