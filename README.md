# RLive

Lightweight TikTok LIVE controller for Windows. Rust + Tauri 2 + React + TypeScript.
All data stays on your computer: no account, no cloud, no database.

**Status: Phase 5 (overlays).** Configuration, event engine, simulator, live feed, TikTok connection lifecycle,
Interaction Center, soundboard, speech queue and the OBS overlay server are implemented. **Not tested against a real
TikTok LIVE, a real audio device or OBS itself, and no speech engine ships yet.** The tracker/leaderboard and OBS
WebSocket control are not implemented.

## Requirements (Windows)

- Rust 1.77+ (stable) with the MSVC toolchain and "Desktop development with C++" build tools
- Node.js 22+
- WebView2 runtime (included with Windows 11; the installer bootstraps it on Windows 10)

## Commands

```
npm install
npm run tauri dev        # run the desktop app with hot reload
npm run typecheck        # TypeScript
npm run build            # typecheck + frontend production build
cd src-tauri && cargo check --tests && cargo test
npm run tauri build      # release build + NSIS installer (Phase 7 verifies this)
```

## Testing without building the desktop app

The Tauri shell is a cargo feature (`desktop`, on by default). Without it only the core (events, engine,
connector, storage) is compiled, which is much faster and needs no WebView2 or frontend build:

```
cd src-tauri
cargo test --no-default-features                                       # all backend tests
cargo run --example live_probe --no-default-features -- <username> 60  # real TikTok LIVE, prints events
```

`live_probe` uses the same connector, supervisor and engine as the app (Ctrl+C to stop; the optional number is
seconds; set `RLIVE_SIGN_API_KEY` first if you have a key; exit code 0 if it connected at least once).
`npm run dev` alone does not work on purpose: the UI needs the backend, and there is no fake backend.

## Layout

```
src/                     React UI (app shell, pages, components, zustand store, typed backend API)
src-tauri/vendor/tiktoklive/   locally patched copy of the unofficial tiktoklive crate (see RLIVE_PATCHES.md)
src-tauri/src/
  core/                  LiveEvent model, event engine (bounded queue, dedup, history, fan-out), simulator input
  connector/             LiveConnector trait, supervisor (reconnect/backoff), tiktok/ adapter + normaliser
  bridge.rs              batches engine events (100 ms) and pushes connection state to the dashboard
  storage/               App data paths, safe JSON store (atomic write, backups, recovery, migration)
  commands/              Tauri commands (thin adapters)
  interaction/           rule model + validation + matching (rule.rs), asynchronous executor (executor.rs)
  audio/                 sound import/validation (library.rs), playback thread (player.rs, rodio)
  tts/                   TtsProvider trait + speech queue (rules, blacklist, duplicates, bounded)
  overlay/               overlay settings, hub, local HTTP/WebSocket server (axum), event -> overlay router
  obs/                   reserved, empty until Phase 6
  state.rs               AppState: paths + loaded config
public/overlays/         the overlay pages (chat/, alerts/), embedded into the app at build time
```

## Local data

Stored under the Tauri app data directory (`%APPDATA%\com.rlive.desktop` on Windows):

```
config/settings.json  interaction_rules.json  overlay.json  sounds.json  obs.json
config/backups/<file>/    last 10 automatic backups (at most one per 5 minutes while editing)
config/corrupt/           unreadable files, kept for inspection (last 20)
assets/{sounds,images,fonts}/   logs/
```

Every file carries a `schema_version`. A file that is damaged, too large, or written by a newer
version is moved to `config/corrupt/`, the newest valid backup is restored (or defaults are used),
and the Settings page shows what happened. User files are never deleted silently.

`interaction_rules.json`, `overlay.json` and `sounds.json` currently only reserve their file and
top-level lists; their contents are preserved as-is until the owning phase defines them.
The OBS password is deliberately not stored yet (decided in Phase 6).

## Event pipeline

```
simulator / connector -> EventEngine::submit -> bounded queue (1024) -> dedup -> history ring -> broadcast -> dashboard bridge
```

- Full queue: Low/Normal events are dropped and counted; High (gifts, room status) wait up to 250 ms.
- Duplicates are detected only via a source-provided key (never by message content).
- A slow subscriber lags and is told to resync; it cannot slow the engine.
- Shutdown drains queued events, then stops. History lives in RAM only (size from Settings).
- The simulator builds events with the same validation (`LiveEvent::new`) and submits through the same entry point.

## Keeping Rust and TypeScript in sync

`src/lib/events.ts` and `src/lib/config.ts` are hand-written mirrors of the Rust types. A Rust unit
test pins the event JSON shape; update both sides together.

## Roadmap

1. Foundation: done
2. Event engine, simulator, event feed: done
3. TikTok connector: implemented, untested on a real LIVE
4. Interaction Center, sound, TTS provider interface: done; no speech engine, untested on a real audio device
5. Overlay server and OBS browser sources: done (this phase); not tested inside OBS
6. Tracker and OBS WebSocket
7. Profiling, stress tests, installer

## Interaction Center

A rule is **activity -> conditions -> actions**. Activities: chat, gift, follow, like, share, user joined, manual
(run on demand). Conditions (all must hold): username, gift id, gift name, gift count, like count, diamond value,
message contains, whole-word keywords (any/all), exact message. Actions run in order: play sound, speak text
(`{username} {nickname} {message} {gift} {count}`), show alert, send WebSocket message, update counter, wait.

- Every matching rule runs in its own task; a long wait or a stuck sound never blocks other rules or the event feed.
- At most 16 rules run at once (extra runs are recorded as "skipped"); optional per-rule cooldown; a failing action
  does not stop the later ones and the run is reported as failed with the reason.
- **Test** runs a rule now with sample values, even if it is disabled. Duplicated rules start disabled.
- Rules are validated on save (conditions must fit the activity, the chosen sound must exist, delays are capped at
  60 s per wait and 120 s per rule) and stored in `config/interaction_rules.json`. Counters and the run log live in RAM.
- Overlay actions: *Show alert* (alerts overlay) and *Send WebSocket message* (custom overlays). OBS actions arrive
  in Phase 6.

## Overlays (OBS browser sources)

Overlay Studio shows the URLs to paste into an OBS *Browser source* (alerts and chat are separate sources; the
background is transparent). Default port 8765, changeable; if the port is taken the reason is shown and the app
keeps running.

- `/overlay/chat?token=...`: chat messages (avatar, name, text).
- `/overlay/alerts?token=...`: built-in gift / follow / share / like alerts (text templates, minimum likes) and
  every *Show alert* action. Gift and follow alerts are on by default, share and like are off.
- `ws://127.0.0.1:PORT/ws/custom?token=...`: for overlays you write yourself; receives *Send WebSocket message*
  actions as `{"type":"message","text":"..."}`.
- Settings per overlay: font (must be installed on the PC running OBS), size, text colour, background colour and
  opacity, position, animation (fade/slide/pop/none), display time, maximum items at once. Changes apply to open
  overlays immediately. Test buttons and an in-app preview work without going LIVE.
- Alert sounds: use a *Play sound* action next to *Show alert*; overlays themselves are silent, so the sound comes from
  RLive's own player (capture it with OBS "Desktop audio").
- Not included: custom images/fonts/animation files, the leaderboard overlay (Phase 6 tracker).

**Security**: the server listens on 127.0.0.1 only. Every page and socket needs the secret token from `overlay.json`
(random, 128 bit; "New secret" replaces it and disconnects old pages); the `Host` header must be the loopback address
(DNS rebinding) and a browser `Origin`, if any, must be the server itself, so a website you visit cannot connect even
if it knew the token. At most 20 connections. Text is sanitised by the server and drawn with `textContent`
(a test forbids `innerHTML` and friends in the pages). The token is never sent to the pages.

Verified: auth, host/origin checks, channel separation, token replacement, connection cap and port handling with real
HTTP and WebSocket clients (unit tests); the pages render and update in headless Chromium
(`cargo run --example overlay_demo --no-default-features -- 8799 60`). Not verified inside OBS itself.

## Soundboard and speech

- Import WAV, MP3, OGG or FLAC (up to 25 MB). The file must really decode; it is copied into `assets/sounds/` under a
  generated, sanitised name and only that name is stored. Sounds stream from disk; nothing stays in memory.
- The audio device is opened on first use and closed after 30 s idle; at most 16 sounds play at once.
- **Text-to-speech:** the queue (on/off, volume, maximum length, blacklist, duplicate window, one at a time, bounded)
  and the `TtsProvider` interface are done. **No speech engine is included**: rules that speak report
  "No speech engine is installed in this build". A Windows engine only has to implement `TtsProvider`.

## TikTok connector

Flow: `ConnectorSupervisor` (lifecycle) -> `LiveConnector::run` (one connection) -> `ConnectorLink` -> bounded
queue -> `EventEngine::submit`. A connector only opens a connection and pushes normalised events; stopping it is
done by dropping its future, so every connector must be cancel-safe.

Reconnect policy: waits 2, 4, 8, 16, 32, 60 s (+-20 %); a user who is not live waits at least 30 s; a connection
that stayed up 30 s resets the counter; after 5 consecutive failures it stops and shows "Connection failed"
(retrying a rate-limited signing service would only make it worse). Not found / age restricted is never retried.
Events resent after a reconnect are dropped by the engine's dedup (TikTok message id).

**What is not guaranteed**
- TikTok has no official API for LIVE events. The `tiktoklive` crate is unofficial and reverse engineered; it
  can break whenever TikTok changes its protocol. It was last released in March 2025.
- Connecting needs a signature from the third-party **EulerStream** service. Free use is heavily rate limited.
  If you have an API key, set the `RLIVE_SIGN_API_KEY` environment variable before starting RLive. It is never
  stored, shown or logged. The sign request is whatever the crate implements and **was not verified against the
  current service**.
- Not tested against a real LIVE. Verified: the websocket/protobuf path with real protobuf frames against a
  local server, normalisation, lifecycle and cancellation (unit tests).
- Follow vs share is told apart by the display key TikTok attaches to the "social" message; unknown ones are
  counted as "skipped", not guessed. Streak gifts are reported once, when the streak ends. Subscriptions,
  viewer counts and TikTok's own timestamps are not used yet.
- Why the crate is vendored: upstream could not be stopped, spun a CPU loop when the socket closed, and panicked
  on malformed data. See `src-tauri/vendor/tiktoklive/RLIVE_PATCHES.md`.
