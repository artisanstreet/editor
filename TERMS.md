# Terms for forks and official services

The source code in this repository is licensed under [BSD-3-Clause](LICENSE.md).
That licence governs what you may do with the code. It grants no right to use
the services Artisan Street operates. These terms govern those services and
apply in addition to the licence and the [trademark policy](TRADEMARKS.md).

## Definitions

- "Official Services" means every service operated by or for Artisan Street,
  including the account, sign-in, relay, sync, pairing, update, release feed,
  telemetry and download services and any API under `artisan.st` or its
  subdomains, whatever the domain or address they are reached at.
- "Official Build" means a build of the Artisan Editor, Forge, `ae`, the
  installer or the browser extension that Artisan Street publishes, and an
  unmodified build of an official release tag of this repository for your own
  use.
- "Fork" means any other build, modified or not, including any software that
  reuses code from this repository.

## Forks may not use Official Services

Unless Artisan Street has authorised it in writing, a Fork must not connect to,
authenticate against, or otherwise interact with the Official Services, whether
directly, through a proxy, or by presenting itself as an Official Build. Before
distributing a Fork you must remove or redirect every endpoint, credential,
signing key reference and identifier that points at the Official Services.

A Fork is expected to run without the Official Services, for example with a
local account that keeps sign-in and data on your own machines. Artisan Street
may block, rate-limit or revoke any access by a Fork, and any account used to
give a Fork access, without notice.

## Research is welcome, harm is not

You may inspect, study, run, debug, instrument, decompile, disassemble and
reverse engineer any code or build Artisan Street publishes, including Official
Builds, for any purpose, and publish what you learn, subject to the
[security policy](SECURITY.md) for vulnerabilities.

You must not attack, disrupt or harm any Artisan Street product, Official
Service, user or user data, or attempt to. This includes:

1. exploiting a vulnerability beyond what is needed to demonstrate it, or
   against any account or data that is not your own;
2. denial-of-service, load or stress testing, flooding, scraping or automated
   abuse of the Official Services;
3. accessing, modifying, deleting or exfiltrating data that is not yours,
   impersonating other users or Artisan Street, or escalating privileges;
4. tampering with the update, release or signing path, or distributing
   modified builds presented as Official Builds;
5. social engineering, phishing or physical attacks against Artisan Street,
   its staff or its users.

Good-faith security research that follows the [security policy](SECURITY.md)
and stays within these limits is authorised, and Artisan Street will not
pursue legal action against it.

## General

Artisan Street may update these terms at any time; the version in this
repository is the current one. A breach of these terms ends any authorisation
you hold to use the Official Services. Nothing in these terms limits the rights
the licence grants you in the code itself.
