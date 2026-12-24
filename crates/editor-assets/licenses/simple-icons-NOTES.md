# Simple Icons marks — license attestation

Scope: `crates/editor-assets/svg/simple-icons/*` (bitbucket, codeberg, gitea,
sourcehut, meituan, xiaomi, apple, linux, windows11).

Evidence for the first four: each legacy source component
(`modules/frontend/src/lib/vcs/marks/<host>.svelte`) carries the doc comment
"vendored from Simple Icons (CC0); fills follow `currentColor`". The four files
are path-only currentColor marks extracted verbatim from those components.

The vendored artwork originates from the Simple Icons project
(https://simpleicons.org), which dedicates its icon paths under CC0 1.0
(Universal). The full dedication text is checked in as
`licenses/simple-icons-CC0.txt` (verbatim legalcode). CC0 explicitly does not
waive trademark rights (section 4a); host names remain the trademarks of their
owners and are used here to identify the corresponding repository hosts, exactly
as in the legacy frontend.

`meituan.svg` and `xiaomi.svg` (2026-10-20) come from the `simple-icons` npm package (CC0),
with their `<title>` dropped and `fill="currentColor"` added; they identify the
labs of models in the model menu.

`apple.svg`, `linux.svg` and `windows11.svg` (2026-12-20) come from the `simple-icons` npm
package 16.41.0 (CC0), prepared the same way; they mark the operating system a computer runs
in the computer pickers.
