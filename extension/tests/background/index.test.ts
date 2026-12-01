import { createHash, pbkdf2Sync } from "node:crypto";
import { createServer, type Server } from "node:http";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium, type BrowserContext, type Page } from "playwright-core";
import { WebSocketServer, type WebSocket } from "ws";
import { afterAll, beforeAll, expect, test } from "vitest";

const extension_dir = fileURLToPath(new URL("../../dist", import.meta.url));
const chrome_binary = chromium.executablePath();
const within_ms = 60_000;

type Frame = Record<string, unknown>;

const sha256_hex = (text: string) => createHash("sha256").update(text).digest("hex");

const normalised = (code: string) => code.replace(/[^0-9a-z]/gi, "").toUpperCase();

const code_key_of = (code: string) => pbkdf2Sync(normalised(code), "artisan-browser/pair", 200_000, 32, "sha256").toString("hex");

const paired_proof_of = (code: string, nonce: string, key: string) =>
  sha256_hex(`artisan-browser/paired\n${code_key_of(code)}\n${nonce}\n${key}`);

const code_proof_of = (code: string, nonce: string) => sha256_hex(`artisan-browser/pair\n${code_key_of(code)}\n${nonce}`);

const proof_of = (role: "forge" | "browser", key: string, browser_nonce: string, forge_nonce: string) =>
  sha256_hex(`artisan-browser/${role}\n${sha256_hex(key)}\n${browser_nonce}\n${forge_nonce}`);

class FakeForge {
  readonly server: WebSocketServer;
  readonly origins: Array<string> = [];
  socket: WebSocket | undefined;
  key = "";
  impostor = false;
  refuse = false;
  private browser_nonce = "";
  private readonly forge_nonce = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
  private frames: Array<Frame> = [];
  private waiters: Array<() => void> = [];
  private next_id = 1;

  constructor() {
    this.server = new WebSocketServer({ port: 0, host: "127.0.0.1" });
    this.server.on("connection", (socket, request) => {
      this.origins.push(request.headers.origin ?? "");
      this.socket = socket;
      socket.on("message", (data) => {
        const frame = JSON.parse(String(data)) as Frame;
        if (frame["type"] === "ping") {
          socket.send(JSON.stringify({ type: "pong" }));
          return;
        }
        if (frame["type"] === "hello" && this.refuse) {
          socket.send(JSON.stringify({ type: "refused", reason: "unpaired", message: "Who are you?" }));
        }
        if (frame["type"] === "hello" && !this.refuse) {
          this.browser_nonce = String(frame["nonce"]);
          const proof = this.impostor ? "0".repeat(64) : proof_of("forge", this.key, this.browser_nonce, this.forge_nonce);
          socket.send(JSON.stringify({ type: "challenge", nonce: this.forge_nonce, proof }));
        }
        if (frame["type"] === "prove" && frame["proof"] === proof_of("browser", this.key, this.browser_nonce, this.forge_nonce)) {
          socket.send(JSON.stringify({ type: "welcome", forge_version: "9.9.9" }));
        }
        this.frames.push(frame);
        this.waiters.splice(0).forEach((wake) => wake());
      });
    });
  }

  get port() {
    const address = this.server.address();
    return typeof address === "object" && address !== null ? address.port : 0;
  }

  async next(predicate: (frame: Frame) => boolean): Promise<Frame> {
    const deadline = Date.now() + within_ms;
    for (;;) {
      const index = this.frames.findIndex(predicate);
      if (index >= 0) return this.frames.splice(index, 1)[0] as Frame;
      const left = deadline - Date.now();
      if (left <= 0) throw new Error(`Forge never heard the expected frame; heard ${JSON.stringify(this.frames)}`);
      await new Promise<void>((wake) => {
        const timer = setTimeout(wake, left);
        this.waiters.push(() => {
          clearTimeout(timer);
          wake();
        });
      });
    }
  }

  answer_pair(pair: Frame, code: string, browser: string, key: string, honest: boolean) {
    expect(pair["code_proof"]).toBe(code_proof_of(code, String(pair["nonce"])));
    const proof = honest ? paired_proof_of(code, String(pair["nonce"]), key) : "0".repeat(64);
    this.send({ type: "paired", browser, key, forge_version: "9.9.9", proof });
  }

  heard(predicate: (frame: Frame) => boolean) {
    return this.frames.some(predicate);
  }

  send(frame: Frame) {
    this.socket?.send(JSON.stringify(frame));
  }

  async call(command: Frame): Promise<Frame> {
    const id = String(this.next_id++);
    this.send({ type: "call", id, thread: { id: "thread-1", title: "Book the dentist" }, command });
    return this.next((frame) => frame["type"] === "result" && frame["id"] === id);
  }

  start(command: Frame): string {
    const id = String(this.next_id++);
    this.send({ type: "call", id, thread: { id: "thread-1", title: "Book the dentist" }, command });
    return id;
  }

  result(id: string) {
    return this.next((frame) => frame["type"] === "result" && frame["id"] === id);
  }
}

const page_html: Record<string, string> = {
  "/form.html": `<!doctype html><title>Sign in</title>
    <main><h1>Clinic</h1>
    <label>Email <input id="email" type="email"></label>
    <button id="go" onclick="document.getElementById('out').textContent = 'Hello ' + document.getElementById('email').value">Continue</button>
    <p id="out"></p>
    <a id="away" href="AWAY">Elsewhere</a></main>`,
  "/sizes.html": `<!doctype html><title>Sizes</title>
    <main><label>Size <select id="size"><option>S</option><option disabled>XL</option></select></label>
    <fieldset disabled><label>Colour <select id="colour"><option>Red</option><option>Blue</option></select></label></fieldset></main>`,
  "/modal.html": `<!doctype html><title>Modal</title>
    <main><button id="buy" onclick="document.title = 'bought'">Buy</button></main>
    <div id="cookie-wall" aria-label="Accept cookies first" style="position:fixed;inset:0;background:rgba(0,0,0,.5)"></div>`,
};

const serve_pages = (away: string) =>
  new Promise<Server>((ready) => {
    const server = createServer((request, response) => {
      const body = page_html[new URL(request.url ?? "/", "http://pages").pathname] ?? "<!doctype html><title>Away</title><p>other origin</p>";
      response.writeHead(200, { "content-type": "text/html" });
      response.end(body.replace("AWAY", away));
    });
    server.listen(0, "127.0.0.1", () => ready(server));
  });

const port_of = (server: Server) => {
  const address = server.address();
  return typeof address === "object" && address !== null ? address.port : 0;
};

let forge: FakeForge;
let pages: Server;
let other: Server;
let context: BrowserContext;
let profile: string;
let options: Page;

beforeAll(async () => {
  forge = new FakeForge();
  other = await serve_pages("");
  pages = await serve_pages(`http://127.0.0.1:${port_of(other)}/away.html`);
  profile = mkdtempSync(join(tmpdir(), "artisan-extension-"));
  context = await chromium.launchPersistentContext(profile, {
    executablePath: chrome_binary,
    headless: true,
    args: [`--disable-extensions-except=${extension_dir}`, `--load-extension=${extension_dir}`, "--headless=new"],
  });
  const worker = context.serviceWorkers()[0] ?? (await context.waitForEvent("serviceworker"));
  const extension_id = new URL(worker.url()).host;
  options = await context.newPage();
  await options.goto(`chrome-extension://${extension_id}/src/options/options.html`);
});

afterAll(async () => {
  await context?.close();
  forge?.server.close();
  pages?.close();
  other?.close();
  rmSync(profile, { recursive: true, force: true });
});

test("an agent pairs, browses, acts, is held to its guardrails and hands a step to the user", async () => {
  await options.click("summary");
  await options.fill("#address", `127.0.0.1:${forge.port}`);
  await options.click("#address-form button");
  await options.fill("#code", "abcd-efgh");
  await options.fill("#name", "Test Chromium");
  await options.click("#pair-form button");

  const tricked = await forge.next((frame) => frame["type"] === "pair");
  expect(tricked).toMatchObject({ name: "Test Chromium", protocol: 1 });
  expect(tricked["code"]).toBeUndefined();
  expect(tricked["replaces"]).toBeUndefined();
  expect(forge.origins.at(-1)).toMatch(/^chrome-extension:\/\//);
  forge.answer_pair(tricked, "abcd-efgh", "brw_impostor", "stolen-key", false);
  await options.waitForFunction(() => document.getElementById("status-detail")?.textContent?.includes("trusted it with nothing"), null, {
    timeout: within_ms,
  });
  expect(await options.evaluate(async () => (await chrome.storage.local.get("key"))["key"])).toBeUndefined();

  const pair = await forge.next((frame) => frame["type"] === "pair");
  forge.key = "secret-key";
  forge.answer_pair(pair, "abcd-efgh", "brw_test", forge.key, true);
  await options.waitForFunction(() => document.getElementById("status-text")?.textContent === "Connected", null, {
    timeout: within_ms,
  });

  const site = `http://127.0.0.1:${port_of(pages)}`;
  const opened = await forge.call({
    op: "navigate",
    url: `${site}/form.html`,
    name: "clinic",
    allowed_origins: [site],
    read_only: false,
    keep_open: false,
  });
  expect(opened["ok"]).toMatchObject({ title: "Sign in", url: `${site}/form.html` });
  const tab = (opened["ok"] as Frame)["tab"] as string;
  expect(tab).toMatch(/^t\d+$/);
  expect(await options.evaluate(() => document.visibilityState)).toBe("visible");

  const again = await forge.call({ op: "navigate", url: `${site}/form.html`, name: "clinic", read_only: false, keep_open: false });
  expect((again["ok"] as Frame)["tab"]).toBe(tab);

  const groups = await options.evaluate(() => chrome.tabGroups.query({ title: "Book the dentist" }));
  expect(groups).toHaveLength(1);
  expect(groups[0]?.collapsed).toBe(true);

  const snapshot = await forge.call({ op: "snapshot", tab, max_items: 400 });
  const outline = (snapshot["ok"] as Frame)["outline"] as string;
  expect(outline).toContain('heading "Clinic"');
  const email = /textbox "Email" \[ref=(e\d+)\]/.exec(outline)?.[1];
  const button = /button "Continue" \[ref=(e\d+)\]/.exec(outline)?.[1];
  const away = /link "Elsewhere" \[ref=(e\d+)\]/.exec(outline)?.[1];
  expect(email && button && away).toBeTruthy();

  expect((await forge.call({ op: "fill", tab, ref: email, text: "ada@example.com", submit: false }))["ok"]).toBeTruthy();
  expect((await forge.call({ op: "click", tab, ref: button, button: "left", count: 1 }))["ok"]).toBeTruthy();
  const waited = await forge.call({ op: "wait_for", tab, text: "Hello ada@example.com", gone: false, timeout_ms: 5000 });
  expect(waited["ok"]).toMatchObject({ found: true });
  const vanished = await forge.call({ op: "wait_for", tab, text: "Not on this page", gone: true, timeout_ms: 5000 });
  expect(vanished["ok"]).toMatchObject({ found: false });

  const stale = await forge.call({ op: "click", tab, ref: "e999", button: "left", count: 1 });
  expect((stale["error"] as Frame)["kind"]).toBe("no_ref");

  const shot = await forge.call({ op: "screenshot", tab, full_page: false });
  const png = (shot["ok"] as Frame)["png"] as string;
  expect(Buffer.from(png, "base64").subarray(1, 4).toString()).toBe("PNG");
  expect((shot["ok"] as Frame)["width"]).toBeGreaterThan(0);

  const blocked = await forge.call({ op: "click", tab, ref: away, button: "left", count: 1 });
  expect((blocked["error"] as Frame)["kind"]).toBe("blocked_origin");

  const readonly = await forge.call({
    op: "navigate",
    url: `${site}/form.html?peek`,
    name: "peek",
    read_only: true,
    keep_open: false,
  });
  const peek = (readonly["ok"] as Frame)["tab"] as string;
  const peek_document = (await forge.call({ op: "locate", tab: peek }))["ok"] as Frame;
  const refused = await forge.call({ op: "eval", tab: peek, expression: "1 + 1", document: peek_document["document"] });
  expect((refused["error"] as Frame)["kind"]).toBe("read_only");
  const located = (await forge.call({ op: "locate", tab }))["ok"] as Frame;
  expect(located["url"]).toBe(`${site}/form.html`);
  const counted = await forge.call({
    op: "eval",
    tab,
    expression: "document.querySelectorAll('input').length",
    document: located["document"],
  });
  expect((counted["ok"] as Frame)["value"]).toBe(1);
  await forge.call({ op: "history", tab, action: "reload" });
  const moved = await forge.call({ op: "eval", tab, expression: "1 + 1", document: located["document"] });
  expect((moved["error"] as Frame)["kind"]).toBe("navigated");

  const sizes = (await forge.call({ op: "navigate", url: `${site}/sizes.html`, name: "sizes", read_only: false, keep_open: false }))[
    "ok"
  ] as Frame;
  const sizes_tab = sizes["tab"] as string;
  const sizes_outline = ((await forge.call({ op: "snapshot", tab: sizes_tab, max_items: 100 }))["ok"] as Frame)["outline"] as string;
  const size = /combobox "Size"[^\n]*\[ref=(e\d+)\]/.exec(sizes_outline)?.[1];
  const colour = /combobox "Colour"[^\n]*\[ref=(e\d+)\]/.exec(sizes_outline)?.[1];
  expect(size && colour).toBeTruthy();
  const unavailable = await forge.call({ op: "select", tab: sizes_tab, ref: size, values: ["XL"] });
  expect((unavailable["error"] as Frame)["kind"]).toBe("invalid");
  const fenced = await forge.call({ op: "select", tab: sizes_tab, ref: colour, values: ["Blue"] });
  expect((fenced["error"] as Frame)["kind"]).toBe("invalid");
  expect((await forge.call({ op: "select", tab: sizes_tab, ref: size, values: ["S"] }))["ok"]).toBeTruthy();
  await forge.call({ op: "close", tab: sizes_tab });

  const walled = await forge.call({ op: "navigate", url: `${site}/modal.html`, name: "shop", read_only: false, keep_open: false });
  const shop = (walled["ok"] as Frame)["tab"] as string;
  const shop_outline = ((await forge.call({ op: "snapshot", tab: shop, max_items: 100 }))["ok"] as Frame)["outline"] as string;
  const buy = /button "Buy" \[ref=(e\d+)\]/.exec(shop_outline)?.[1];
  expect(buy).toBeTruthy();
  const covered = await forge.call({ op: "click", tab: shop, ref: buy, button: "left", count: 1 });
  expect((covered["error"] as Frame)["kind"]).toBe("obstructed");
  expect((covered["error"] as Frame)["message"]).toContain("cookie-wall");
  const shop_document = ((await forge.call({ op: "locate", tab: shop }))["ok"] as Frame)["document"];
  const title = await forge.call({ op: "eval", tab: shop, expression: "document.title", document: shop_document });
  expect((title["ok"] as Frame)["value"]).toBe("Modal");
  await forge.call({ op: "close", tab: shop });

  const other_thread = await (async () => {
    const id = "x1";
    forge.send({ type: "call", id, thread: { id: "thread-2", title: "Other" }, command: { op: "snapshot", tab, max_items: 10 } });
    return forge.next((frame) => frame["type"] === "result" && frame["id"] === id);
  })();
  expect((other_thread["error"] as Frame)["kind"]).toBe("not_yours");

  const handing = forge.start({ op: "handoff", tab: peek, message: "Sign in with your passkey.", timeout_ms: 20000 });
  const target = context.pages().find((page) => page.url() === `${site}/form.html?peek`);
  expect(target).toBeTruthy();
  const card = target!.locator("artisan-handoff");
  await card.waitFor({ state: "visible", timeout: within_ms });
  await target!.bringToFront();
  const box = await card.boundingBox();
  expect(box).toBeTruthy();
  await target!.mouse.click(box!.x + box!.width - 16 - 40, box!.y + box!.height - 14 - 15);
  const handed = await forge.result(handing);
  expect((handed["ok"] as Frame)["outcome"]).toBe("continued");
  await expect.poll(() => card.count(), { timeout: within_ms }).toBe(0);

  const waiting = forge.start({ op: "wait_for", tab, text: "never appears", gone: false, timeout_ms: 60000 });
  forge.send({ type: "cancel", id: waiting });
  const listed = await forge.call({ op: "tabs" });
  expect(((listed["ok"] as Frame)["tabs"] as Array<Frame>).map((entry) => entry["tab"]).sort()).toEqual([peek, tab].sort());

  const closed = await forge.call({ op: "close", tab });
  expect((closed["ok"] as Frame)["closed"]).toBe(tab);
  const gone = await forge.call({ op: "snapshot", tab, max_items: 10 });
  expect((gone["error"] as Frame)["kind"]).toBe("no_tab");

  forge.impostor = true;
  forge.socket?.close();
  await forge.next((frame) => frame["type"] === "hello");
  await forge.next((frame) => frame["type"] === "hello");
  expect(forge.heard((frame) => frame["type"] === "prove")).toBe(false);
  forge.impostor = false;
  await forge.next((frame) => frame["type"] === "prove");
  await options.waitForFunction(() => document.getElementById("status-text")?.textContent === "Connected", null, {
    timeout: within_ms,
  });

  forge.refuse = true;
  forge.socket?.close();
  await forge.next((frame) => frame["type"] === "hello");
  await options.waitForFunction(() => document.getElementById("status-text")?.textContent === "Not connected", null, {
    timeout: within_ms,
  });
  expect(await options.evaluate(async () => (await chrome.storage.local.get("key"))["key"])).toBe("secret-key");
  forge.refuse = false;
  await options.click("#address-form button");
  await forge.next((frame) => frame["type"] === "prove");
  await options.waitForFunction(() => document.getElementById("status-text")?.textContent === "Connected", null, {
    timeout: within_ms,
  });

  const address = `127.0.0.1:${forge.port}`;
  await options.evaluate(
    (address) => chrome.runtime.sendMessage({ _tag: "Pair", code: "wxyz-2345", name: "Test Chromium", address }),
    address,
  );
  const repair = await forge.next((frame) => frame["type"] === "pair");
  expect(repair["replaces"]).toBe("brw_test");
  forge.key = "fresh-key";
  forge.answer_pair(repair, "WXYZ2345", "brw_fresh", forge.key, true);
  await expect
    .poll(async () => options.evaluate(async () => (await chrome.storage.local.get("browser"))["browser"]), { timeout: within_ms })
    .toBe("brw_fresh");
  const after_repair = await forge.call({ op: "tabs" });
  expect((after_repair["ok"] as Frame)["tabs"]).toEqual([]);
  expect(context.pages().some((page) => page.url() === `${site}/form.html?peek`)).toBe(true);
}, 300_000);
