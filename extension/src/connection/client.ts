import { Clock, Data, Deferred, Duration, Effect, Either, FiberId, FiberMap, Match, Option, Ref, pipe } from "effect";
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
import {
  Bytes,
  agree,
  browser_signs,
  code_key,
  concat,
  decode,
  encode,
  forge_signs,
  mac,
  new_device,
  new_share,
  sign,
  text_bytes,
  transcript,
  verify,
} from "./keys.ts";
import { keep_device, read_device } from "./vault.ts";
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
    const act_on = (frame: Inbound) =>
      Match.value(frame).pipe(
        Match.tag("call", (call) => FiberMap.run(calls, call.id, handle_call(socket, call)).pipe(Effect.as(Option.none<RoundEnd>()))),
        Match.tag("cancel", ({ id }) => FiberMap.remove(calls, id).pipe(Effect.as(Option.none<RoundEnd>()))),
        Match.tag("pong", () =>
          Effect.flatMap(Clock.currentTimeMillis, (now) => Ref.set(last_pong, now)).pipe(Effect.as(Option.none<RoundEnd>())),
        ),
        Match.tag("refused", (refusal) =>
          Effect.succeed(Option.some(RoundEnd.Rejected({ reason: refusal.reason, message: refusal.message }))),
        ),
        Match.orElse(() => Effect.succeed(Option.none<RoundEnd>())),
      );
    const handle_event = (event: SocketEvent): Effect.Effect<Option.Option<RoundEnd>> =>
      SocketEvent.$match(event, {
        Closed: ({ code }) => Effect.succeed(Option.some(RoundEnd.Lost({ connected: true, problem: `Forge closed the connection (${code})` }))),
        Broken: ({ problem }) => Effect.succeed(Option.some(RoundEnd.Lost({ connected: true, problem }))),
        Message: ({ text, sealed }) =>
          sealed
            ? Either.match(decode_inbound(text), {
                onLeft: (problem) => Effect.as(answer_unreadable(socket, text, problem), Option.none<RoundEnd>()),
                onRight: act_on,
              })
            : Effect.succeed(Option.some(RoundEnd.Lost({ connected: true, problem: "Forge sent an unsealed frame after the handshake" }))),
      });
    const listen = socket.take.pipe(
      Effect.flatMap(handle_event),
      Effect.repeat({ until: Option.isSome }),
      Effect.map(Option.getOrElse(() => RoundEnd.Lost({ connected: true, problem: "connection ended" }))),
    );
    return yield* Effect.raceFirst(listen, heartbeat(socket, last_pong));
  });

class Reply extends Data.Class<{ readonly frame: Inbound; readonly sealed: boolean }> {}

const first_reply = (socket: Socket) =>
  socket.take.pipe(
    Effect.map(
      SocketEvent.$match({
        Closed: ({ code }): Either.Either<Reply, string> => Either.left(`Forge closed the connection (${code})`),
        Broken: ({ problem }) => Either.left(problem),
        Message: ({ text, sealed }) => Either.map(decode_inbound(text), (frame) => new Reply({ frame, sealed })),
      }),
    ),
    Effect.timeoutTo({
      duration: answer_within,
      onTimeout: (): Either.Either<Reply, string> => Either.left("Forge did not answer"),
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

const paired_frame = (reply: Reply) =>
  Match.value(reply.frame).pipe(
    Match.tag("paired", (paired) => Effect.succeed(paired)),
    Match.orElse((other) => Effect.fail(refused(other))),
  );

const challenge_frame = (reply: Reply) =>
  Match.value(reply.frame).pipe(
    Match.tag("challenge", (challenge) => Effect.succeed(challenge)),
    Match.orElse((other) => Effect.fail(refused(other))),
  );

const welcome_frame = (reply: Reply) =>
  Match.value(reply.frame).pipe(
    Match.tag("welcome", (welcome) => (reply.sealed ? Effect.succeed(welcome) : Effect.fail(lost("Forge welcomed this browser without sealing it")))),
    Match.orElse((other) => Effect.fail(refused(other))),
  );

const decoded = (text: string, what: string, address: string) =>
  Either.match(decode(text, what), {
    onLeft: () => Effect.fail(RoundEnd.Impostor({ address })),
    onRight: (bytes) => Effect.succeed(bytes),
  });

const crypto_lost = (error: { readonly step: string; readonly message: string }) => lost(`${error.step}: ${error.message}`);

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
    const device = yield* Effect.mapError(new_device, crypto_lost);
    const share = yield* Effect.mapError(new_share, crypto_lost);
    const key_of_code = yield* Effect.mapError(code_key(request.code), crypto_lost);
    const offered = yield* Effect.mapError(transcript("artisan-browser/2 pair", [share.public_key, device.identity]), crypto_lost);
    const code_proof = yield* Effect.mapError(mac(key_of_code, offered), crypto_lost);
    yield* socket.send(
      encode_outbound(
        Pair.make({
          protocol: protocol_version,
          share: encode(share.public_key),
          identity: encode(device.identity),
          code_proof,
          product: product(),
          ...Option.match(replaces, { onNone: () => ({}), onSome: (browser) => ({ replaces: browser }) }),
        }),
      ),
    );
    const reply = yield* reply_or_end(socket);
    const paired = yield* paired_frame(reply).pipe(Effect.tapError(() => answered(request)));
    const forge: Bytes = yield* decoded(paired.forge, "identity", address);
    const forge_share: Bytes = yield* decoded(paired.share, "key share", address);
    const settled = yield* Effect.mapError(
      transcript("artisan-browser/2 paired", [share.public_key, device.identity, text_bytes(paired.browser), forge, forge_share]),
      crypto_lost,
    );
    const expected = yield* Effect.mapError(mac(key_of_code, settled), crypto_lost);
    yield* Effect.when(Effect.fail(RoundEnd.Impostor({ address })), () => expected !== paired.proof);
    const keys = yield* Effect.mapError(agree(share, forge_share, settled, "browser"), crypto_lost);
    yield* socket.secure(keys);
    const welcome = yield* Effect.flatMap(reply_or_end(socket), welcome_frame);
    yield* answered(request);
    yield* release_every_tab.pipe(
      Effect.mapError((error) => lost(`the extension couldn't take back the tabs of its previous pairing (${error.message})`)),
    );
    yield* keep_device(paired.browser, device).pipe(
      Effect.zipRight(save_pairing(new Pairing({ browser: paired.browser, forge: paired.forge }), address)),
      Effect.mapError((error) =>
        lost(
          `Forge paired this browser but the extension couldn't save its key (${error.message}); remove it in the Artisan Editor and pair again`,
        ),
      ),
    );
    yield* publish_status(Connected.make({ address, forge_version: welcome.forge_version }));
    return yield* serve(socket);
  }).pipe(Effect.merge);

const missing_key = RoundEnd.Rejected({
  reason: "bad_key",
  message: "The extension lost this browser's key. Remove the browser in the Artisan Editor and pair it again.",
});

const return_to = (socket: Socket, address: string, pairing: Pairing) =>
  Effect.gen(function* () {
    const held = yield* read_device(pairing.browser).pipe(Effect.mapError((error) => lost(`${error.step}: ${error.message}`)));
    const device = yield* Option.match(held, { onNone: () => Effect.fail(missing_key), onSome: Effect.succeed });
    const forge: Bytes = yield* Either.match(decode(pairing.forge, "identity"), {
      onLeft: () => Effect.fail(missing_key),
      onRight: (bytes) => Effect.succeed(bytes),
    });
    const share = yield* Effect.mapError(new_share, crypto_lost);
    yield* socket.send(
      encode_outbound(Hello.make({ protocol: protocol_version, browser: pairing.browser, share: encode(share.public_key), product: product() })),
    );
    const challenge = yield* Effect.flatMap(reply_or_end(socket), challenge_frame);
    const forge_share: Bytes = yield* decoded(challenge.share, "key share", address);
    const forge_signature: Bytes = yield* decoded(challenge.signature, "signature", address);
    const greeting = yield* Effect.mapError(
      transcript("artisan-browser/2 hello", [text_bytes(pairing.browser), device.identity, share.public_key, forge, forge_share]),
      crypto_lost,
    );
    const genuine = yield* Effect.mapError(verify(forge, concat([forge_signs, greeting]), forge_signature), crypto_lost);
    yield* Effect.when(Effect.fail(RoundEnd.Impostor({ address })), () => !genuine);
    const signature = yield* Effect.mapError(sign(device, concat([browser_signs, greeting])), crypto_lost);
    const keys = yield* Effect.mapError(agree(share, forge_share, greeting, "browser"), crypto_lost);
    yield* socket.send(encode_outbound(Prove.make({ signature })));
    yield* socket.secure(keys);
    const welcome = yield* Effect.flatMap(reply_or_end(socket), welcome_frame);
    yield* publish_status(Connected.make({ address, forge_version: welcome.forge_version }));
    return yield* serve(socket);
  }).pipe(Effect.merge);

const session = (url: string, intent: Intent) =>
  Effect.scoped(
    Effect.gen(function* () {
      return yield* open_socket(url).pipe(
        Effect.matchEffect({
          onFailure: (error) =>
            Effect.as(
              Effect.logDebug(`connect to Forge: ${error.message}`),
              lost(`Check that Artisan is running and that the Forge address is ${intent.address}`),
            ),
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
    Match.when("replaced", () => message || "Another browser profile took over this pairing. Pair this profile on its own in the Artisan Editor."),
    Match.orElse(() => "Pair again from the Artisan Editor."),
  );

const waits_for_the_user = (reason: RefusalReason) => reason === "replaced" || reason === "outdated";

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
                    yield* waits_for_the_user(reason)
                      ? Deferred.await(signal)
                      : Effect.asVoid(Effect.timeoutOption(Deferred.await(signal), refused_retry_ms));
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
