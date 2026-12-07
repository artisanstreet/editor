export const world_name = "artisan_handoff";
export const binding_name = "artisan_handoff_continue";

type CardOptions = {
  readonly message: string;
  readonly binding: string;
  readonly token: string;
};

type CardWorld = typeof globalThis & {
  artisan_card_remove?: () => void;
} & Record<string, unknown>;

const card_styles = `
:host { all: initial; }
.card {
  box-sizing: border-box;
  width: 320px;
  padding: 14px 16px 14px;
  border-radius: 12px;
  background: #fbfaf8;
  color: #1c1b1f;
  border: 1px solid rgba(28, 27, 31, 0.1);
  box-shadow: 0 12px 32px rgba(0, 0, 0, 0.18), 0 2px 6px rgba(0, 0, 0, 0.08);
  font: 13px/1.45 system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
  text-align: left;
}
.head { display: flex; align-items: center; gap: 8px; }
.dot { width: 8px; height: 8px; border-radius: 50%; background: #c7781f; flex: none; }
.title { font-weight: 600; font-size: 13px; }
.brand { margin-left: auto; font-size: 11px; letter-spacing: 0.04em; text-transform: uppercase; opacity: 0.55; }
.message { margin: 8px 0 6px; white-space: pre-wrap; overflow-wrap: anywhere; max-height: 40vh; overflow: auto; }
.origin { font-size: 12px; opacity: 0.6; overflow-wrap: anywhere; }
.actions { display: flex; justify-content: flex-end; margin-top: 12px; }
button {
  font: inherit;
  font-weight: 600;
  min-width: 96px;
  height: 30px;
  padding: 0 14px;
  border-radius: 8px;
  border: 0;
  background: #2d6cdf;
  color: #ffffff;
  cursor: pointer;
}
button:hover { background: #2a62c9; }
button:focus-visible { outline: 2px solid #9bbcf5; outline-offset: 2px; }
button:disabled { opacity: 0.6; cursor: default; }
@media (prefers-color-scheme: dark) {
  .card { background: #1f1e22; color: #ece8e1; border-color: rgba(236, 232, 225, 0.12); }
  button { background: #4a82ea; }
  button:hover { background: #5a8ff0; }
}
`;

const host_style = [
  "all: initial",
  "position: fixed",
  "inset: auto 16px 16px auto",
  "margin: 0",
  "padding: 0",
  "border: 0",
  "background: transparent",
  "width: 320px",
  "height: auto",
  "overflow: visible",
  "z-index: 2147483647",
  "display: block",
  "color-scheme: light dark",
]
  .map((rule) => `${rule} !important`)
  .join("; ");

const settles_per_frame = 8;

const install_card = (
  options: CardOptions & { readonly styles: string; readonly host_style: string; readonly settles_per_frame: number },
) => {
  const world = globalThis as CardWorld;
  world.artisan_card_remove?.();
  const host = document.createElement("artisan-handoff");
  const root = host.attachShadow({ mode: "closed" });
  const style = document.createElement("style");
  style.textContent = options.styles;
  const card = document.createElement("div");
  card.className = "card";
  card.setAttribute("role", "dialog");
  card.setAttribute("aria-label", "Your turn");
  const head = document.createElement("div");
  head.className = "head";
  const dot = document.createElement("span");
  dot.className = "dot";
  const title = document.createElement("span");
  title.className = "title";
  title.textContent = "Your turn";
  const brand = document.createElement("span");
  brand.className = "brand";
  brand.textContent = "Artisan";
  head.append(dot, title, brand);
  const message = document.createElement("div");
  message.className = "message";
  message.textContent = options.message;
  const origin = document.createElement("div");
  origin.className = "origin";
  origin.textContent = location.origin === "null" ? location.href : location.host;
  const actions = document.createElement("div");
  actions.className = "actions";
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = "Continue";
  button.addEventListener("click", (event) => {
    const notify = world[options.binding];
    if (!event.isTrusted || typeof notify !== "function" || button.disabled) return;
    button.disabled = true;
    button.textContent = "Continuing…";
    notify(options.token);
  });
  actions.append(button);
  card.append(head, message, origin, actions);
  root.append(style, card);
  const state = {
    live: true,
    queued: false,
    deferred: false,
    raise: false,
    dialogs_moved: false,
    spent: 0,
    frame: 0,
    modals: [] as Array<Element>,
    watched: document as Node,
  };
  const is_modal = (node: Element) => node.isConnected && node.matches("dialog:modal");
  const own_modals = () => state.modals.filter(is_modal);
  const modals_along_focus = (scope: Document | ShadowRoot): Array<Element> => {
    const active = scope.activeElement;
    if (active === null) return [];
    const modal = active.closest("dialog:modal");
    return [...(modal === null ? [] : [modal]), ...(active.shadowRoot === null ? [] : modals_along_focus(active.shadowRoot))];
  };
  const track_modals = () => {
    const open = own_modals();
    const found = [...Array.from(document.querySelectorAll("dialog:modal")), ...modals_along_focus(document)];
    return [...open, ...found.filter((node, index) => !open.includes(node) && found.indexOf(node) === index)];
  };
  const target_parent = () => own_modals().at(-1) ?? document.documentElement;
  const attributes_intact = () =>
    host.attributes.length === 2 &&
    host.getAttribute("style") === options.host_style &&
    host.getAttribute("popover") === "manual";
  const intact = () => {
    const parent = target_parent();
    return parent === null || (host.parentNode === parent && attributes_intact() && host.matches(":popover-open"));
  };
  const restore = (raise: boolean) => {
    const parent = target_parent();
    if (parent === null) return;
    if (host.parentNode !== parent) parent.append(host);
    const scope = parent.getRootNode();
    if (scope !== state.watched) watch(scope);
    if (!attributes_intact()) {
      Array.from(host.attributes)
        .filter((attribute) => attribute.name !== "style" && attribute.name !== "popover")
        .forEach((attribute) => host.removeAttribute(attribute.name));
      host.setAttribute("style", options.host_style);
      host.setAttribute("popover", "manual");
    }
    if (raise && host.matches(":popover-open")) host.hidePopover();
    if (!host.matches(":popover-open")) host.showPopover();
  };
  const settle = () => {
    state.queued = false;
    const raise = state.raise;
    state.raise = false;
    if (!state.live) return;
    state.modals = state.dialogs_moved ? track_modals() : own_modals();
    state.dialogs_moved = false;
    if (!raise && intact()) return;
    state.spent += 1;
    if (state.frame === 0) state.frame = requestAnimationFrame(next_frame);
    restore(raise);
  };
  const next_frame = () => {
    state.frame = 0;
    state.spent = 0;
    if (!state.deferred) return;
    state.deferred = false;
    settle();
  };
  const request = (raise: boolean) => {
    state.raise = state.raise || raise;
    if (state.queued || state.deferred || !state.live) return;
    if (state.spent < options.settles_per_frame) {
      state.queued = true;
      queueMicrotask(settle);
      return;
    }
    state.deferred = true;
    if (state.frame === 0) state.frame = requestAnimationFrame(next_frame);
  };
  const keeper = new MutationObserver((records) => {
    state.dialogs_moved = state.dialogs_moved || records.some((record) => record.attributeName === "open");
    request(false);
  });
  const watch = (scope: Node) => {
    const tree = { childList: true, subtree: true, attributeFilter: ["open"] };
    keeper.disconnect();
    keeper.observe(document, tree);
    keeper.observe(host, { attributes: true });
    if (scope instanceof ShadowRoot) keeper.observe(scope, tree);
    state.watched = scope;
  };
  const on_toggle = (event: Event) => {
    const target = event.target;
    if (target === host) event.stopImmediatePropagation();
    state.dialogs_moved = state.dialogs_moved || (target instanceof Element && target.localName === "dialog");
    request(target !== host && (event as ToggleEvent).newState === "open");
  };
  const on_focus = () => {
    state.dialogs_moved = true;
    request(false);
  };
  watch(document);
  window.addEventListener("beforetoggle", on_toggle, true);
  window.addEventListener("toggle", on_toggle, true);
  window.addEventListener("focusin", on_focus, true);
  state.modals = track_modals();
  request(false);
  world.artisan_card_remove = () => {
    state.live = false;
    keeper.disconnect();
    window.removeEventListener("beforetoggle", on_toggle, true);
    window.removeEventListener("toggle", on_toggle, true);
    window.removeEventListener("focusin", on_focus, true);
    cancelAnimationFrame(state.frame);
    host.remove();
    world.artisan_card_remove = undefined;
  };
};

export const card_source = (options: CardOptions) =>
  `window === window.top && (${install_card.toString()})(${JSON.stringify({ ...options, styles: card_styles, host_style, settles_per_frame })});`;

export const remove_source = "globalThis.artisan_card_remove?.();";
