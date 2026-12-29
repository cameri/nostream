# [nostream](https://github.com/cameri/nostream)

> [!IMPORTANT]
> **v3 development ends on 31 December 2026.**
> From **1 January 2027**, new features ship only in **v4**, the Rust rewrite under `rewrite/main`.
> v3 receives security and bug fixes until **30 June 2027**.
> Relay operators on v3 should plan the move to v4 before that date.

<p align="center">
  <img alt="nostream logo" height="256px" width="256px" src=".github/assets/logo.jpg" />
</p>

<p align="center">
  <a href="https://github.com/cameri/nostream/releases">
    <img alt="GitHub release" src="https://img.shields.io/github/v/release/Cameri/nostream">
  </a>
  <a href="https://github.com/cameri/nostream/issues">
    <img alt="GitHub issues" src="https://img.shields.io/github/issues/Cameri/nostream" />
  </a>
  <a href="https://github.com/cameri/nostream/stargazers">
    <img alt="GitHub stars" src="https://img.shields.io/github/stars/Cameri/nostream" />
  </a>
  <img alt="GitHub top language" src="https://img.shields.io/github/languages/top/Cameri/nostream">
  <a href="https://github.com/cameri/nostream/network">
    <img alt="GitHub forks" src="https://img.shields.io/github/forks/Cameri/nostream" />
  </a>
  <a href="https://github.com/cameri/nostream/blob/main/LICENSE">
    <img alt="GitHub license" src="https://img.shields.io/github/license/Cameri/nostream" />
  </a>
  <a href='https://coveralls.io/github/cameri/nostream?branch=main'>
    <img alt='Coverage Status' src='https://coveralls.io/repos/github/cameri/nostream/badge.svg?branch=main' />
  </a>
  <a href='https://github.com/cameri/nostream/actions'>
    <img alt='Build status' src='https://github.com/cameri/nostream/actions/workflows/checks.yml/badge.svg?branch=main&event=push' />
  </a>
  <a href="https://www.greptile.com/?utm_source=oss_badge&utm_medium=readme&utm_campaign=greptile_for_open_source">
    <img alt="Greptile: The War on Bugs" src="https://www.greptile.com/badge.svg" />
  </a>
</p>

**nostream is a [Nostr](https://github.com/nostr-protocol/nostr) relay you run yourself.** Public, paid, or private: same software, no fork. One command and you're running; Tor, I2P, or nginx with certbot. Your posts stay yours and copy out any time.

It implements 27 NIPs relay-side (the list is below), plus Marmot MIPs 00 to 03 for encrypted groups, charges admission over Lightning, keeps spam out with rate limits and optional adaptive proof-of-work, and tells you when it's misconfigured instead of failing silently. There's a built-in operator console: no SSH, no SQL, no guessing at 3am.

Full docs, features, and guides live on **[nostream.dev](https://nostream.dev)**.

Run it for the open network, as a paid service, or for yourself and your community on your own box.

[![Deploy on Railway](https://railway.app/button.svg)](https://railway.app/new/template/Xfk5F7?referralCode=Kfv2ly)

## Documentation

Start with the guide for what you want to do; the README stays short on purpose.

| Guide | Covers |
| --- | --- |
| [Production setup](docs/SETUP.md) | Host preparation, Docker Compose, TLS reverse proxy, verification |
| [Deployment runbook](docs/DEPLOY-RUNBOOK.md) | Releasing images, zero-downtime updates, health checks |
| [Configuration](CONFIGURATION.md) | Every environment variable and setting |
| [CLI](CLI.md) | `nostream` commands, exit codes, config commands, development helpers |
| [Payments](docs/PAYMENTS.md) | Charging an admission fee with ZEBEDEE, Nodeless, OpenNode, LNbits, LNURL or NWC |
| [Operations](docs/OPERATIONS.md) | Backups, maintenance, query benchmarking, systemd, troubleshooting |
| [Peering](docs/PEERING.md) | Configuring peers, authenticating, syncing their events |
| [Redis](docs/REDIS.md) | Why the relay needs Redis, and how to configure it |
| [Contributing](CONTRIBUTING.md) | Setup, tests, changesets, and how pull requests from outside contributors are merged |
| [Security policy](SECURITY.md) | Reporting a vulnerability |
| [Changelog](CHANGELOG.md) | Released changes |

## Features

### Run it your way

Public, paid, or private: the same relay, no fork. Admission fees settle over Lightning ([ZEBEDEE, Nodeless, OpenNode, LNbits, LNURL or NWC](docs/PAYMENTS.md)), invite-only groups run on NIP-43 invite codes, and the relay can be reached as a Tor or I2P hidden service by adding a flag to `nostream start`.

### It defends itself

Rate limits (EWMA or sliding window) on events, messages and admission checks, adaptive proof-of-work, and limits on event size and `created_at`. Spam is stopped at the relay's door. See [Configuration](CONFIGURATION.md) for every limit.

### It tells you when it's wrong

Network health probes (NIP-66, off by default; set `nip66.enabled: true` to turn them on) check DNS, TLS, WebSocket response time and the NIP-11 document from the relay host, so you notice drift in your own setup. They cannot see a firewall that only blocks outside clients. The settings editor in the admin console validates a change and keeps a backup it can restore.

### Peering

Relays advertise peering terms in their NIP-11 document, authenticate each other with NIP-42, and sync with NIP-77 and a live feed, so a community relay can hold its own scope and fetch the rest from peers instead of ingesting everything. On-demand requests, owner-attested peering and paid peering with Lightning settlement and budgeted auto-pay are covered in [Peering](docs/PEERING.md).

### Operator console

A login-protected web console at `/admin` shows live metrics, network health and peering status, and has a validated settings editor with a restore button and operator notifications with a delivery history. No SSH needed.

It is off by default. To turn it on, set `admin.enabled: true` in `.nostr/settings.yaml` and put a login password in `.env` as `ADMIN_PASSWORD` (or set `admin.passwordHash` in the settings), then restart the relay and open `/admin`. See [Configuration](CONFIGURATION.md) for the other `admin.*` settings.

### Protocol support

NIPs and MIPs with a relay-specific implementation are listed here.

- [x] NIP-01: Basic protocol flow description
- [x] NIP-02: Contact list and petnames
- [x] NIP-03: OpenTimestamps Attestations for Events
- [x] NIP-04: Encrypted Direct Message
- [x] NIP-05: Mapping Nostr keys to DNS-based internet identifiers
- [x] NIP-09: Event deletion
- [x] NIP-11: Relay information document
- [x] NIP-12: Generic tag queries
- [x] NIP-13: Proof of Work
- [x] NIP-14: Subject tag in text events
- [x] NIP-15: End of Stored Events Notice
- [x] NIP-16: Event Treatment
- [x] NIP-20: Command Results
- [x] NIP-22: Event `created_at` Limits
- [x] NIP-25: Reactions
- [ ] NIP-26: Delegated Event Signing (removed upstream; not implemented)
- [x] NIP-28: Public Chat
- [x] NIP-33: Parameterized Replaceable Events
- [x] NIP-40: Expiration Timestamp
- [x] NIP-42: Authentication of clients to relays
- [x] NIP-43: Invite codes
- [x] NIP-44: Encrypted Payloads (Versioned)
- [x] NIP-45: Event Counts
- [x] NIP-50: Search capability
- [x] NIP-62: Request to Vanish
- [x] NIP-65: Relay List Metadata
- [x] NIP-77: Negentropy Synchronization
- [x] NIP-86: Relay Management API

- [x] Marmot Protocol [MIPs 00–03](https://github.com/marmot-protocol/marmot): E2EE group messaging over Nostr — kinds 443, 444, 445, 10051 and 30443, with `supported_mips` advertised in the NIP-11 relay information document

## Requirements

### Standalone setup
- PostgreSQL 14.0
- Redis
- Node v24
- TypeScript

### Docker setups
- Docker v20.10
- Docker Compose v2.10

### Local Docker setup
- Docker Desktop v4.2.0 or newer
- [mkcert](https://github.com/FiloSottile/mkcert)

WARNING: Docker distributions from Snap, Brew or Debian repositories are NOT SUPPORTED and will result in errors.
Install Docker from their [official guide](https://docs.docker.com/engine/install/) ONLY.

## Quick Start (Docker Compose)

For full command reference and interactive mode documentation, see [CLI.md](CLI.md).
Non-interactive CLI usage conventions:
- exit `0` on success
- exit `1` on runtime/validation errors
- exit `2` on usage errors (invalid command/options)

Optional global installation from a source checkout:
```
pnpm add -g .
nostream --help
```

Install Docker following the [official guide](https://docs.docker.com/engine/install/).
You may have to uninstall Docker if you installed it using a different guide.

Clone repository and enter directory:
```
git clone git@github.com:Cameri/nostream.git
cd nostream
```

Generate a secret with: `openssl rand -hex 128`
Copy the output and paste it into an `.env` file:

```
SECRET=aaabbbccc...dddeeefff
# Secret shortened for brevity
```

Start:
```
nostream start
```
  or
```
nostream start --tor
```
  or
```
nostream start --i2p
```
  or
```
RELAY_DOMAIN=relay.example.com CERTBOT_EMAIL=you@example.com nostream start --nginx
```

Stop the server with:
```
nostream stop
```

Print the Tor hostname:
```
nostream info --tor-hostname
```

Print I2P hostname(s):
```
nostream info --i2p-hostname
```

The old shell wrapper scripts are no longer shipped in `scripts/`. [CLI.md](CLI.md)
lists the `nostream` command each one became.

### Importing events

Import `.jsonl`, `.json` and compressed backups with `nostream import`. The
full reference, including batch sizes and progress output, is in
[Operations](docs/OPERATIONS.md#importing-events).

### NIP-43 invite codes

Mint a code with `nostream invite create`, or let users request one by setting
`nip43.allowInviteRequests`. See [CLI.md](CLI.md#nip-43-invite-codes) and
[Configuration](CONFIGURATION.md).

### Running from source instead

The standalone path needs PostgreSQL 14, Redis and Node 24. For the full
walkthrough, see the development quick start in
[CONTRIBUTING.md](CONTRIBUTING.md#development-quick-start-standalone).

## Configuration

You can change the default folder by setting the `NOSTR_CONFIG_DIR` environment variable to a different path.
The `nostream` CLI mounts that folder into the relay container, so `nostream start` runs with the settings in it.

Run nostream using one of the quick-start guides at least once and `nostream/.nostr/settings.yaml` will be created.
Any changes made to the settings file will be read on the next start.

Default settings can be found under `resources/default-settings.yaml`. Feel free to copy it to `nostream/.nostr/settings.yaml` if you would like to have a settings file before running the relay first.

See [CONFIGURATION.md](CONFIGURATION.md) for a detailed explanation of each environment variable and setting.

## Community

Running a relay, deploying nostream, or working on it: the
[Nostream development group](https://t.me/nostream_dev) is where operators and contributors
ask questions and work through problems together.

Protocol questions — NIPs, event kinds, client behaviour, what the spec intends — belong in
[nostr-protocol/nostr](https://github.com/nostr-protocol/nostr). There is no official Nostr
protocol group on Telegram, and the nostream group above is about this relay, not the protocol.

Planning your first contribution? Read [CONTRIBUTING.md](CONTRIBUTING.md) first. It covers the
environment, the tests, the changeset rule and, most often needed, how a pull request from
someone outside the project gets merged.

# Author

I'm Cameri on most social networks. You can find me on Nostr by npub1qqqqqqyz0la2jjl752yv8h7wgs3v098mh9nztd4nr6gynaef6uqqt0n47m.

# Contributors (A-Z)

- Abhay
- Abhinav Rathee
- André Neves
- Anshuman
- Anton Livaja
- archief2910
- Chetan Reddy Kodidela
- Divyanshu Kumar
- Juan Angel
- Kanishka
- Kartik
- Kevin Smith
- Khadar Vali
- Khushal
- Kushagra Kinra
- Mahmoud Khedr
- Mohit Davar
- Priyanshu Bharti
- Radosvet Petrov
- Sagar
- Saniddhya Dubey
- Saransh Sharma
- Semisol
- swissrouting
- Tharupahan Jayawardana
- Vikash Siwach
- XD22
- Yash Agarwal

## License

This project is MIT licensed.

## Star History

<a href="https://www.star-history.com/?repos=cameri%2Fnostream&type=date&logscale=&releases=&legend=bottom-right">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=cameri/nostream&type=date&theme=dark&legend=bottom-right" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=cameri/nostream&type=date&legend=bottom-right" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=cameri/nostream&type=date&legend=bottom-right" />
 </picture>
</a>
