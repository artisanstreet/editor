import { createServer, type Server } from "node:http";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { Effect, Either } from "effect";
import { chromium, type BrowserContext, type Page } from "playwright-core";
import { WebSocketServer, type RawData, type WebSocket } from "ws";
import { afterAll, beforeAll, expect, test } from "vitest";
import { Pair, Unpair } from "../../src/connection/messages.ts";
import {
  type Bytes,
  Device,
  Session,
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
  open,
  seal,
  sign,
  text_bytes,
  transcript,
  verify,
} from "../../src/connection/keys.ts";

const extension_dir = fileURLToPath(new URL("../../dist", import.meta.url));
const chrome_binary = chromium.executablePath();
const within_ms = 60_000;

type Frame = Record<string, unknown>;

const run = <A, E>(effect: Effect.Effect<A, E>) => Effect.runPromise(effect);

const bytes = (text: unknown) => Either.getOrThrow(decode(String(text), "fixture"));

const as_bytes = (data: RawData): Bytes => new Uint8Array(Buffer.isBuffer(data) ? data : Buffer.concat(data as Array<Buffer>));

type Pending = { readonly browser: string; readonly greeting: Bytes; readonly share: Awaited<ReturnType<typeof run<import("../../src/connection/keys.ts").Share, never>>>; readonly browser_share: Bytes };

class FakeForge {
  readonly server: WebSocketServer;
  readonly origins: Array<string> = [];
  socket: WebSocket | undefined;
  impostor = false;
  refuse = false;
  outdated = false;
  drop_pairs = false;
  private identity: Device | undefined;
  private stranger: Device | undefined;
  private readonly devices = new Map<string, Bytes>();
  private session: Session | undefined;
  private pending: Pending | undefined;
  private incoming: Promise<void> = Promise.resolve();
  private outgoing: Promise<void> = Promise.resolve();
  private frames: Array<Frame> = [];
  readonly broken: Array<string> = [];
  private waiters: Array<() => void> = [];
  private next_id = 1;

  constructor() {
    this.server = new WebSocketServer({ port: 0, host: "127.0.0.1" });
    this.server.on("connection", (socket, request) => {
      this.origins.push(request.headers.origin ?? "");
      this.socket = socket;
      this.session = undefined;
      this.pending = undefined;
      socket.on("message", (data, binary) => {
        this.incoming = this.incoming
          .then(() => this.receive(socket, data, binary))
          .catch((error: unknown) => {
            this.broken.push(String(error));
          });
      });
    });
  }

  private async keys() {
    this.identity ??= await run(new_device);
    this.stranger ??= await run(new_device);
    return { identity: this.identity, stranger: this.stranger };
  }

  private async receive(socket: WebSocket, data: RawData, binary: boolean) {
    if (socket !== this.socket) return;
    const text = binary && this.session ? await run(open(this.session, as_bytes(data))) : String(data);
    const frame = JSON.parse(text) as Frame;
    if (frame["type"] === "ping") this.send({ type: "pong" });
    if ((frame["type"] === "hello" || frame["type"] === "pair") && this.outdated) {
      this.send_clear({ type: "refused", reason: "outdated", message: "Update Artisan Editor for Browsers." });
    }
    if (frame["type"] === "pair" && this.drop_pairs) socket.close();
    if (frame["type"] === "hello" && this.refuse && !this.outdated) {
      this.send_clear({ type: "refused", reason: "unpaired", message: "Who are you?" });
    }
    if (frame["type"] === "hello" && !this.refuse && !this.outdated) await this.challenge(frame);
    if (frame["type"] === "prove") await this.check_proof(frame);
    this.frames.push(frame);
    this.waiters.splice(0).forEach((wake) => wake());
  }

  private async challenge(frame: Frame) {
    const { identity, stranger } = await this.keys();
    const browser = String(frame["browser"]);
    const browser_share = bytes(frame["share"]);
    const share = await run(new_share);
    const greeting = await run(
      transcript("artisan-browser/2 hello", [text_bytes(browser), this.devices.get(browser) ?? new Uint8Array(), browser_share, identity.identity, share.public_key]),
    );
    const signature = await run(sign(this.impostor ? stranger : identity, concat([forge_signs, greeting])));
    this.pending = { browser, greeting, share, browser_share };
    this.send_clear({ type: "challenge", share: encode(share.public_key), signature });
  }

  private async check_proof(frame: Frame) {
    const pending = this.pending;
    const device = pending && this.devices.get(pending.browser);
    if (!pending || !device) return;
    const genuine = await run(verify(device, concat([browser_signs, pending.greeting]), bytes(frame["signature"])));
    if (!genuine) return;
    this.session = await run(agree(pending.share, pending.browser_share, pending.greeting, "forge"));
    this.send({ type: "welcome", forge_version: "9.9.9" });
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
      if (left <= 0) throw new Error(`Forge never heard the expected frame; heard ${JSON.stringify(this.frames)}; broken ${JSON.stringify(this.broken)}`);
      await new Promise<void>((wake) => {
        const timer = setTimeout(wake, left);
        this.waiters.push(() => {
          clearTimeout(timer);
          wake();
        });
      });
    }
  }

  async answer_pair(pair: Frame, code: string, browser: string, honest: boolean) {
    const { identity } = await this.keys();
    const key = await run(code_key(code));
    const share = bytes(pair["share"]);
    const device = bytes(pair["identity"]);
    const offered = await run(transcript("artisan-browser/2 pair", [share, device]));
    expect(pair["code_proof"]).toBe(await run(mac(key, offered)));
    const ours = await run(new_share);
    const settled = await run(
      transcript("artisan-browser/2 paired", [share, device, text_bytes(browser), identity.identity, ours.public_key]),
    );
    const proof = honest ? await run(mac(key, settled)) : encode(new Uint8Array(32));
    this.send_clear({ type: "paired", browser, forge: encode(identity.identity), share: encode(ours.public_key), proof });
    if (!honest) return;
    this.devices.set(browser, device);
    this.session = await run(agree(ours, share, settled, "forge"));
    this.send({ type: "welcome", forge_version: "9.9.9" });
  }

  heard(predicate: (frame: Frame) => boolean) {
    return this.frames.some(predicate);
  }

  private send_clear(frame: Frame) {
    const socket = this.socket;
    this.outgoing = this.outgoing.then(() => socket?.send(JSON.stringify(frame)));
  }

  send(frame: Frame) {
    const socket = this.socket;
    const session = this.session;
    this.outgoing = this.outgoing.then(async () => {
      if (!session) return socket?.send(JSON.stringify(frame));
      socket?.send(await run(seal(session, JSON.stringify(frame))));
    });
  }

  async call(command: Frame): Promise<Frame> {
    return this.result(this.start(command));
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
  await options.evaluate(() => {
    const seen: Array<string> = [];
    Object.assign(window, { seen });
    chrome.storage.session.onChanged.addListener((changes) => {
      const status = changes["status"]?.newValue;
      if (status !== undefined) seen.push(JSON.stringify(status));
    });
  });
});

const wait_for_status = (text: string) =>
  options.waitForFunction(
    (text) => document.getElementById("status-text")?.textContent === text,
    text,
    { timeout: within_ms, polling: 100 },
  );

const saw_status = (text: string) =>
  options.waitForFunction(
    (text) => ((window as unknown as { seen: Array<string> }).seen ?? []).some((status) => status.includes(text)),
    text,
    { timeout: within_ms, polling: 100 },
  );

afterAll(async () => {
  await context?.close();
  forge?.server.close();
  pages?.close();
  other?.close();
  rmSync(profile, { recursive: true, force: true });
});

test("a closed passkey return stays readable at phone scale", async () => {
  const page = await context.newPage();
  const device = await context.newCDPSession(page);
  await device.send("Emulation.setDeviceMetricsOverride", { width: 320, height: 550, deviceScaleFactor: 2, mobile: true });
  const crates = new URL("../../../crates/", import.meta.url);
  await page.route("https://editor.test/passkey/return", (route) =>
    route.fulfill({ path: fileURLToPath(new URL("artisan-account/src/browser/return.html", crates)) }));
  await page.route("https://editor.test/passkey/return.ts", (route) =>
    route.fulfill({ path: fileURLToPath(new URL("editor-web/src/passkeys/return.ts", crates)), contentType: "text/javascript" }));
  await page.goto("https://editor.test/passkey/return");
  await page.getByRole("status").filter({ hasText: "closed" }).waitFor({ timeout: within_ms });
  expect(await page.evaluate(() => window.visualViewport?.scale)).toBe(1);
  await page.close();
});

test("a long pairing code can be read and edited one character at a time in a narrow window", async () => {
  const page = await context.newPage();
  await page.setViewportSize({ width: 320, height: 550 });
  await page.goto(options.url());
  const code = page.getByLabel("Pairing code");
  await code.fill("5LJ3-QKQ2-ABCD");
  await page.evaluate(() => document.fonts.ready);
  const cells = page.locator("#otp .well");
  expect(await cells.count()).toBe(12);
  const enclosed = await cells.evaluateAll((spans) => spans.every((span) => {
    const range = document.createRange();
    range.selectNodeContents(span);
    const glyph = range.getBoundingClientRect();
    const box = span.getBoundingClientRect();
    const rim = getComputedStyle(span, "::after");
    const inset = Number.parseFloat(rim.left) + Number.parseFloat(rim.borderLeftWidth);
    return glyph.width > 0 && box.left + inset <= glyph.left && box.right - inset >= glyph.right;
  }));
  expect(enclosed).toBe(true);
  await cells.nth(9).click({ force: true });
  await page.keyboard.type("K");
  expect(await code.inputValue()).toBe("5LJ3QKQ2AKCD");
  await page.setViewportSize({ width: 844, height: 390 });
  const pair = await page.locator("#pair-form button").boundingBox();
  expect(pair!.y + pair!.height).toBeLessThan(390);
  await page.close();
});

test("an agent pairs, browses, acts, is held to its guardrails and hands a step to the user", async () => {
  const suffix = [15, 10, 5, 0].map((shift) => "ABCDEFGHJKLMNPQRSTUVWXYZ23456789"[(forge.port >> shift) & 31]).join("");
  await options.evaluate(() => chrome.storage.local.set({ name: "Old custom name" }));
  await options.fill("#code", "abcd-efg0");
  expect(await options.isDisabled("#connect")).toBe(true);
  await options.press("#code", "Backspace");
  expect(await options.inputValue("#code")).toBe("ABCDEFG");
  expect(await options.isDisabled("#connect")).toBe(true);
  await options.press("#code", "x");
  await options.press("#code", "ArrowLeft");
  await options.press("#code", "H");
  expect(await options.inputValue("#code")).toBe("ABCDEFGH");
  await options.fill("#code", "ZZ");
  await options.evaluate((suffix) => {
    const clipboard_data = new DataTransfer();
    clipboard_data.setData("text/plain", `abcd-efgh-${suffix}`);
    document.querySelector("#code")?.dispatchEvent(new ClipboardEvent("paste", { clipboardData: clipboard_data, cancelable: true }));
  }, suffix);
  expect(await options.inputValue("#code")).toBe(`ABCDEFGH${suffix}`);
  await options.click("#pair-form button");

  const tricked = await forge.next((frame) => frame["type"] === "pair");
  expect(tricked).toMatchObject({ name: "", protocol: 2 });
  expect(tricked["code"]).toBeUndefined();
  expect(tricked["replaces"]).toBeUndefined();
  expect(forge.origins.at(-1)).toMatch(/^chrome-extension:\/\//);
  await forge.answer_pair(tricked, "abcd-efgh", "brw_impostor", false);
  await saw_status("Couldn’t verify Artisan Editor");
  expect(await options.evaluate(async () => (await chrome.storage.local.get("browser"))["browser"])).toBeUndefined();

  const pair = await forge.next((frame) => frame["type"] === "pair");
  await forge.answer_pair(pair, "abcd-efgh", "brw_test", true);
  await wait_for_status("Connected");

  expect(await options.evaluate(() => chrome.storage.local.get("name"))).toEqual({});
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
  await target!.evaluate(() => {
    document.querySelector("artisan-handoff")?.remove();
    const cover = document.createElement("div");
    cover.id = "cover";
    cover.setAttribute("popover", "manual");
    cover.style.cssText = "position: fixed; inset: 0; width: 100vw; height: 100vh; margin: 0";
    const wall = document.createElement("dialog");
    wall.id = "wall";
    wall.style.cssText = "width: 100vw; height: 100vh; max-width: none; max-height: none; margin: 0";
    document.body.append(cover, wall);
    cover.showPopover();
    wall.showModal();
  });
  const topmost = () =>
    target!.evaluate(() => {
      const host = document.querySelector("artisan-handoff");
      const rect = host?.getBoundingClientRect();
      return rect !== undefined && document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2) === host;
    });
  await expect.poll(topmost, { timeout: within_ms }).toBe(true);
  const box = await card.boundingBox();
  expect(box).toBeTruthy();
  await target!.mouse.click(box!.x + box!.width - 16 - 40, box!.y + box!.height - 14 - 15);
  const handed = await forge.result(handing);
  expect((handed["ok"] as Frame)["outcome"]).toBe("continued");
  await expect.poll(() => card.count(), { timeout: within_ms }).toBe(0);
  await target!.evaluate(() => {
    document.querySelector<HTMLDialogElement>("#wall")?.close();
    document.querySelector<HTMLElement>("#cover")?.hidePopover();
  });

  const shadowed = forge.start({ op: "handoff", tab: peek, message: "Confirm the order.", timeout_ms: 20000 });
  await card.waitFor({ state: "visible", timeout: within_ms });
  await target!.evaluate(() => {
    const widget = document.createElement("shop-checkout");
    widget.id = "widget";
    const root = widget.attachShadow({ mode: "open" });
    const wall = document.createElement("dialog");
    wall.style.cssText = "width: 100vw; height: 100vh; max-width: none; max-height: none; margin: 0";
    const field = document.createElement("input");
    wall.append(field);
    root.append(wall);
    document.body.append(widget);
    wall.showModal();
  });
  const topmost_in_shadow = () =>
    target!.evaluate(() => {
      const root = document.querySelector("#widget")?.shadowRoot;
      const host = root?.querySelector("artisan-handoff");
      const rect = host?.getBoundingClientRect();
      return root !== undefined && root !== null && rect !== undefined && root.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2) === host;
    });
  await expect.poll(topmost_in_shadow, { timeout: within_ms }).toBe(true);
  const shadow_box = await card.boundingBox();
  expect(shadow_box).toBeTruthy();
  await target!.mouse.click(shadow_box!.x + shadow_box!.width - 16 - 40, shadow_box!.y + shadow_box!.height - 14 - 15);
  const confirmed = await forge.result(shadowed);
  expect((confirmed["ok"] as Frame)["outcome"]).toBe("continued");
  await target!.evaluate(() => document.querySelector("#widget")?.remove());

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
  await wait_for_status("Connected");

  forge.refuse = true;
  forge.socket?.close();
  await forge.next((frame) => frame["type"] === "hello");
  await wait_for_status("Not connected");
  expect(await options.evaluate(async () => (await chrome.storage.local.get("browser"))["browser"])).toBe("brw_test");
  forge.refuse = false;
  await options.click("#retry");
  await forge.next((frame) => frame["type"] === "prove");
  await wait_for_status("Connected");

  await options.evaluate(
    (request) => chrome.runtime.sendMessage(request),
    { ...Pair.make({ code: `wxyz-2345-${suffix}` }), name: "Test Chromium" },
  );
  const repair = await forge.next((frame) => frame["type"] === "pair");
  expect(repair).toMatchObject({ replaces: "brw_test", name: "" });
  await forge.answer_pair(repair, "WXYZ2345", "brw_fresh", true);
  await expect
    .poll(async () => options.evaluate(async () => (await chrome.storage.local.get("browser"))["browser"]), { timeout: within_ms })
    .toBe("brw_fresh");
  const after_repair = await forge.call({ op: "tabs" });
  expect((after_repair["ok"] as Frame)["tabs"]).toEqual([]);
  expect(context.pages().some((page) => page.url() === `${site}/form.html?peek`)).toBe(true);

  forge.drop_pairs = true;
  await options.evaluate((request) => chrome.runtime.sendMessage(request), Pair.make({ code: `kmnp-qrst-${suffix}` }));
  await forge.next((frame) => frame["type"] === "pair");
  await forge.next((frame) => frame["type"] === "pair");
  await forge.next((frame) => frame["type"] === "pair");
  await saw_status("after 3 tries");
  expect(forge.heard((frame) => frame["type"] === "pair")).toBe(false);
  forge.drop_pairs = false;

  forge.outdated = true;
  forge.socket?.close();
  await forge.next((frame) => frame["type"] === "hello");
  await saw_status("Update Artisan Editor for Browsers.");
  forge.outdated = false;
  await options.click("#retry");
  await forge.next((frame) => frame["type"] === "prove");
  await wait_for_status("Connected");

  const worker = context.serviceWorkers()[0];
  expect(worker).toBeTruthy();
  await worker!.evaluate(() => {
    const refusing = {
      open: () => {
        const request: { error: DOMException; onerror?: () => void } = { error: new DOMException("the disk is full") };
        setTimeout(() => request.onerror?.());
        return request;
      },
    };
    Object.defineProperty(globalThis, "indexedDB", { value: refusing, configurable: true });
  });
  const live = forge.socket!;
  const kicked = new Promise<void>((done) => live.once("close", () => done()));
  const unpaired = await options.evaluate((request) => chrome.runtime.sendMessage(request), Unpair.make({}));
  expect(unpaired["_tag"]).toBe("Rejected");
  await kicked;
  expect(await options.evaluate(async () => (await chrome.storage.local.get("browser"))["browser"])).toBeUndefined();
}, 300_000);
