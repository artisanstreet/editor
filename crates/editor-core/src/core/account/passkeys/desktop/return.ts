const response = location.hash.slice(1);
history.replaceState(null, "", location.pathname);
const failed = () => {
  document.querySelector("p").textContent = "This passkey request has closed. Start again in Artisan Editor.";
};
fetch("/passkey/finish", {
  method: "POST",
  credentials: "omit",
  mode: "same-origin",
  cache: "no-store",
  body: response,
}).then((result) => {
  if (result.ok) location.replace("https://artisan.st/auth/desktop/passkey?done");
  else failed();
}, failed);
