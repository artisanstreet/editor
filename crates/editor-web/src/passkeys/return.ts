const response = location.hash.slice(1);
history.replaceState(null, "", location.pathname);
const failed = () => {
  const status = document.querySelector("p");
  if (status) status.textContent = "This request has closed. Try again from the original Editor tab.";
};
Promise.resolve().then(() => {
  if (response.length > 131072) return failed();
  const bytes = atob(response.replaceAll("-", "+").replaceAll("_", "/"));
  const { state } = JSON.parse(bytes);
  if (typeof state !== "string" || !/^[a-zA-Z0-9_-]{43}$/.test(state)) return failed();
  const channel = new BroadcastChannel("artisan-passkey-" + state);
  const deadline = setTimeout(() => {
    channel.close();
    failed();
  }, 5000);
  channel.onmessage = (event) => {
    if (event.data !== true) return;
    clearTimeout(deadline);
    channel.close();
    location.replace("https://artisan.st/auth/desktop/passkey?done");
  };
  channel.postMessage(response);
}).catch(failed);
