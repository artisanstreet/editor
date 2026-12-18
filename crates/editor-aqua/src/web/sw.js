const SHELL = "artisan-editor-shell";
const BUILDS = "artisan-editor-builds";

const servedBuild = async () => {
  const response = await fetch("/channels.json", { cache: "no-cache" });
  if (!response.ok) throw new Error(`channels.json answered ${response.status}`);
  const channels = await response.json();
  return channels.stable ?? channels.nightly;
};

const keepOnly = async (cache, prefix) => {
  for (const request of await cache.keys()) {
    if (!new URL(request.url).pathname.startsWith(prefix)) await cache.delete(request);
  }
};

const prefetch = async () => {
  const build = await servedBuild();
  if (!build) return;
  const prefix = `/b/${build}/`;
  const builds = await caches.open(BUILDS);
  const manifest = await fetch(`${prefix}editor-web.json`).then(response => response.json());
  for (const file of manifest.files) {
    if (file.name === "index.html" || file.name === "sw.js") continue;
    const url = `${prefix}${file.name}`;
    if (!(await builds.match(url))) await builds.add(url);
  }
  const page = await fetch("/", { cache: "no-cache" });
  if (page.ok) await (await caches.open(SHELL)).put("/", page);
  await keepOnly(builds, prefix);
};

const fromBuildCache = async request => {
  const builds = await caches.open(BUILDS);
  const cached = await builds.match(request);
  if (cached) return cached;
  const response = await fetch(request);
  if (response.ok) await builds.put(request, response.clone());
  return response;
};

const fromNetworkFirst = async request => {
  try {
    const response = await fetch(request, { cache: "no-cache" });
    if (response.ok) await (await caches.open(SHELL)).put("/", response.clone());
    return response;
  } catch (error) {
    const cached = await (await caches.open(SHELL)).match("/");
    if (cached) return cached;
    throw error;
  }
};

self.addEventListener("install", event => {
  self.skipWaiting();
  event.waitUntil(prefetch().catch(error => console.warn("prefetch the Editor build", error)));
});

self.addEventListener("activate", event => {
  event.waitUntil(self.clients.claim());
});

self.addEventListener("notificationclick", event => {
  const { tag } = event.notification;
  event.notification.close();
  const open = async () => {
    const [page] = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
    if (!page) return self.clients.openWindow(`/?thread=${tag.replace("|", "/")}`);
    page.postMessage({ activatedNotification: tag });
    return page.focus();
  };
  event.waitUntil(open());
});

self.addEventListener("fetch", event => {
  const request = event.request;
  const url = new URL(request.url);
  if (request.method !== "GET" || url.origin !== self.location.origin) return;
  if (url.pathname.startsWith("/b/")) {
    event.respondWith(fromBuildCache(request));
  } else if (request.mode === "navigate" && url.pathname === "/") {
    event.respondWith(fromNetworkFirst(request));
    event.waitUntil(prefetch().catch(error => console.warn("prefetch the Editor build", error)));
  }
});
