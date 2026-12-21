import { Data, Effect, Match, Option, Schema } from "effect";
import { decode, destination, thread, watching } from "./push.ts";

declare const self: ServiceWorkerGlobalScope;
const shell = "artisan-editor-shell";
const builds = "artisan-editor-builds";

class WorkerError extends Data.TaggedError("WorkerError")<{
  readonly step: string;
  readonly cause: unknown;
}> {}

const run = <A>(step: string, task: () => Promise<A>) =>
  Effect.tryPromise({ try: task, catch: (cause) => new WorkerError({ step, cause }) });

const finish = <A, E>(work: Effect.Effect<A, E>) =>
  Effect.runPromise(
    work.pipe(
      Effect.tapError((error) =>
        Effect.logWarning(
          error instanceof WorkerError ? error.step : "invalid Editor worker event",
        ),
      ),
    ),
  );

const channels = Schema.Struct({
  stable: Schema.optional(Schema.NullOr(Schema.String)),
  nightly: Schema.optional(Schema.NullOr(Schema.String)),
});
const manifest = Schema.Struct({ files: Schema.Array(Schema.Struct({ name: Schema.String })) });

const read = (url: string) =>
  run("read build metadata", async () => {
    const response = await fetch(url, { cache: "no-cache" });
    if (!response.ok) throw new Error(`Editor build metadata returned ${response.status}`);
    return response.json() as Promise<unknown>;
  });

const refresh_shell = run("cache the Editor page", async () => {
  const page = await fetch("/", { cache: "no-cache" });
  if (page.ok) await (await caches.open(shell)).put("/", page);
});

const prefetch = Effect.gen(function* () {
  const versions = yield* Schema.decodeUnknown(channels)(yield* read("/channels.json"));
  const build = versions.stable ?? versions.nightly;
  if (!build) return;
  const prefix = `/b/${build}/`;
  const { files } = yield* Schema.decodeUnknown(manifest)(yield* read(`${prefix}editor-web.json`));
  const cache = yield* run("open Editor builds", () => caches.open(builds));
  for (const file of files) {
    if (file.name === "index.html" || file.name === "sw.js") continue;
    const url = prefix + file.name;
    yield* run("cache an Editor asset", async () => {
      if (!(await cache.match(url))) await cache.add(url);
    });
  }
  yield* refresh_shell;
  yield* run("remove obsolete Editor builds", async () => {
    for (const request of await cache.keys()) {
      if (!new URL(request.url).pathname.startsWith(prefix)) await cache.delete(request);
    }
  });
}).pipe(Effect.catchAll(() => Effect.logWarning("could not prefetch the Editor build")));

const asset = (request: Request) =>
  run("read an Editor asset", async () => {
    const cache = await caches.open(builds);
    const cached = await cache.match(request);
    if (cached) return cached;
    const response = await fetch(request);
    if (response.ok) await cache.put(request, response.clone());
    return response;
  });

const page = (request: Request) =>
  run("fetch the Editor page", async () => {
    const response = await fetch(request, { cache: "no-cache" });
    if (response.ok) await (await caches.open(shell)).put("/", response.clone());
    return response;
  }).pipe(
    Effect.catchAll((error) =>
      run("use the cached Editor page", async () => {
        const cached = await (await caches.open(shell)).match("/");
        if (!cached) throw error;
        return cached;
      }),
    ),
  );

const pages = run("find open Editors", () =>
  self.clients.matchAll({ type: "window", includeUncontrolled: true }),
);

const current_page = (client: WindowClient) =>
  Effect.gen(function* () {
    const channel = new MessageChannel();
    const read = run(
      "ask the Editor which thread is open",
      () =>
        new Promise<string | null>((resolve) => {
          channel.port1.onmessage = ({ data }) => resolve(typeof data === "string" ? data : null);
          client.postMessage({ currentThread: true }, [channel.port2]);
        }),
    );
    const path = yield* read.pipe(
      Effect.timeout("250 millis"),
      Effect.catchAll(() => Effect.succeed(null)),
      Effect.ensuring(Effect.sync(() => channel.port1.close())),
    );
    return { client, path, visibilityState: client.visibilityState };
  });

const open_pages = Effect.flatMap(pages, (clients) =>
  Effect.forEach(clients, current_page, { concurrency: "unbounded" }),
);

const deliver = (text: string) =>
  Effect.gen(function* () {
    const message = yield* Effect.option(decode(text));
    if (Option.isNone(message)) {
      yield* Effect.logWarning("ignored an invalid notification");
      return;
    }
    const { title, body, tag } = message.value;
    const visible = yield* Effect.flatMap(pages, (clients) =>
      Effect.forEach(
        clients.filter((client) => client.visibilityState === "visible"),
        current_page,
        { concurrency: "unbounded" },
      ),
    );
    if (watching(visible, tag)) return;
    yield* run("show an Editor notification", () =>
      self.registration.showNotification(title, { body, tag, icon: "/favicon.ico" }),
    );
  });

const activate = (tag: string) =>
  Effect.gen(function* () {
    const path = thread(tag);
    if (Option.isNone(path)) return;
    const target = destination(yield* open_pages, path.value)?.client;
    if (!target) {
      yield* run("open the notified thread", () =>
        self.clients.openWindow(`/?thread=${path.value}`),
      );
      return;
    }
    yield* run("focus the notified thread", () => {
      target.postMessage({ activatedNotification: tag });
      return target.focus();
    });
  });

self.addEventListener("install", (event) => {
  event.waitUntil(
    finish(Effect.all([run("activate the new Editor", () => self.skipWaiting()), prefetch])),
  );
});

self.addEventListener("activate", (event) => {
  event.waitUntil(self.clients.claim());
});

self.addEventListener("push", (event) => {
  if (event.data) event.waitUntil(finish(deliver(event.data.text())));
});

self.addEventListener("pushsubscriptionchange", (event: ExtendableEvent) => {
  event.waitUntil(
    finish(
      Effect.map(pages, (open) => {
        for (const client of open) client.postMessage({ refreshPush: true });
      }),
    ),
  );
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(finish(activate(event.notification.tag)));
});

self.addEventListener("fetch", (event) => {
  const { request } = event;
  const url = new URL(request.url);
  if (request.method !== "GET" || url.origin !== self.location.origin) return;
  Match.value(url.pathname).pipe(
    Match.when(
      (path) => path.startsWith("/b/"),
      () => event.respondWith(finish(asset(request))),
    ),
    Match.when("/", () => {
      if (request.mode !== "navigate") return;
      event.respondWith(finish(page(request)));
      event.waitUntil(finish(prefetch));
    }),
    Match.orElse(() => undefined),
  );
});
