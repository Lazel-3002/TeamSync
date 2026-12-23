# TeamSync — Rust rewrite

The Electron/JavaScript app is being rewritten in Rust on branch `rust-rewrite`.

## Architecture

| Old (JavaScript)                         | New (Rust)                                   |
|------------------------------------------|----------------------------------------------|
| Electron main process (`main.js`, `electron/*`, `diagnostics.js`) | `crates/app` — Tauri 2 native shell (`teamsync.exe`) |
| Renderer (`renderer.js`, `js/**`, `preload.js`) | `crates/ui` — compiled to WebAssembly, drives the same DOM via `web-sys` |
| Pure logic (`server-state.js`, `activity-parsers.js`, profanity filter, CryptoJS AES, MQTT codec, account codes) | `crates/core` — shared by both, unit-tested natively |
| RNNoise AudioWorklet (`vendor/rnnoise`, `@sapphi-red/web-noise-suppressor`) | `crates/rnnoise` — `nnnoiseless` compiled to a standalone wasm module |
| npm scripts, i18n tools, e2e harness (`test/e2e`) | `crates/xtask` — `cargo xtask <cmd>` |
| `tools/net/diagnose.js` | `teamsync.exe --diagnose-net` (`crates/app/src/netdiag.rs`) |

The look and DOM structure are kept: `web/index.html` (markup only, no scripts)
and the stylesheets are loaded unchanged, so the CSS keeps working. WebRTC,
getUserMedia, AudioContext and canvas run in WebView2 (Chromium), which keeps
the app wire-compatible with existing Electron clients (same MQTT topics,
message formats and encryption).

Electron APIs → Rust replacements:

- `BrowserWindow`, tray, custom notification/tray/cursor windows → Tauri windows + `crates/ui` pages
- `safeStorage` → same file format (`v10`, key in `Local State` protected by Windows DPAPI), so 1.x can still read the files
- `robotjs` → `enigo`; `uiohook-napi` / `globalShortcut` → Win32 low-level hooks
- `electron-updater` → GitHub Releases check + silent NSIS install
- `@ghostery/adblocker-electron` → `adblock` (Brave's adblock-rust)
- `desktopCapturer` → WebView2's `getDisplayMedia` picker
- `supabase-js` / `mqtt.js` / `crypto-js` → hand-written Rust clients in `crates/ui` / `crates/core`

## Build

```
cargo xtask build      # wasm UI + frontend bundle + native shell (debug)
cargo xtask run        # build and start
cargo xtask dist       # release build + NSIS installer (needs `cargo install tauri-cli`)
cargo test --workspace --exclude teamsync-ui   # unit tests
cargo xtask e2e        # end-to-end tests over CDP (`--list`, or name tests to run)
cargo xtask i18n-audit # locale catalogues complete + every UI key resolves
cargo xtask net-diagnose [-- --turn turn:host:3478 --user U --pass P]
```

The version lives only in the root `Cargo.toml` (`[workspace.package]`); a push
to `main` with a new version publishes a release (`.github/workflows/release.yml`).

## Migration from 1.x (Electron)

- Profile: same folder (`%APPDATA%\TeamSync`); secret files keep Electron's v10
  format. Settings, friends and messages (localStorage, IndexedDB) are copied into
  the new profile before the first start (`app/src/migrate.rs`, `ui/src/migration.rs`);
  the originals are only read. Log: `<profile>/migration.log`.
- Updates: releases carry `latest.yml`, so the Electron app's electron-updater
  installs 2.x like any update (`--updated /S --force-run`).
- Installer: `crates/app/windows/hooks.nsh` silently removes the Electron install
  (`%LOCALAPPDATA%\Programs\teamsync`, "Uninstall TeamSync.exe" or, since 1.0.20,
  "Uninstall SkyBuddi.exe") before installing to `%LOCALAPPDATA%\Kankord`, and starts the app afterwards on `--force-run`.
  Not yet tried against a real 1.x install.

## Progress

See the checklist at the bottom of this file (kept up to date during the port).

### Checklist

Infrastructure
- [x] Workspace, xtask (wasm build + bindgen + bundle + native), toolchain
- [x] core: CryptoJS-compatible AES (MQTT E2EE), account derivation/codes, activity parsers (+ tests vs Node/CryptoJS vectors)
- [x] app: paths/multi-instance lock, settings.json, DPAPI + Electron safeStorage (v10) migration, device identity,
      windows (main/tray/notification/cursor), WebView2 permissions/app-region/YouTube headers, tray, power/idle/lock events,
      LAN discovery, global hooks (PTT, kill switch, takeover), remote input (enigo), activity detector, updater,
      deep links (registry + named pipe), downloads, diagnostics, all IPC commands
- [x] ui: js/dom/storage/bridge helpers, helper pages (tray/notification/cursor), i18n (data extracted to JSON)
- [x] app: shared-browser child webview + adblock-rust (app::browser)
- [x] app: net diagnosis CLI (app::netdiag, `--diagnose-net`)

renderer.js → crates/ui  (line ranges refer to the original renderer.js)
- [x] filter (core::filter, parity vectors vs JS), util helpers, MQTT (core::mqtt codec + ui::mqtt multi-broker), room signaling (ui::signaling, L386-760)
- [x] ICE/TURN/DoH/WARP/NAT (ui::ice, L786-850, L2582-2955), WebRTC peers (ui::rtc, L4872-5973 incl. watchdog/jitter/screen-audio)
- [x] Supabase client (ui::supabase), accounts/login/profile save (ui::accounts, L983-1215, L3015-3970)
- [x] modals (ui::modals), friends list/join requests/invites (ui::friends, L1264-1702, L4029-4140), nicknames/volumes (ui::volume, L1702-2075)
- [x] presence + friend-request mailbox + global MQTT (ui::presence, L2076-2580)
- [x] room lifecycle startApp/join/create/disconnect (L2957-3013, L4140-4336, L12439-12570) → ui::room, startup (L3015-3160) → ui::startup
- [x] sounds + local audio/RNNoise/VU/devices (L4333-4872) → ui::sounds, ui::audio (Rust RNNoise in crates/rnnoise; settings helpers L8106-8180 + L10241-10340 in ui::settings)
- [x] handleDataMessage (L5972-6591) → ui::messages; speaking detection (L6591-6694) → ui::speaking
- [x] moderation (L6694-6866) → ui::moderation; user list/context menu (L6867-7250) → ui::users
- [x] focus layout + video cards (L7250-7790) → ui::focus, ui::video; chat (L7789-8106) → ui::chat
- [x] settings/themes/palettes/audio/account settings (L8106-8180, L9507-10886) → ui::settings, ui::theme
- [x] bindUI (L10886-11457) → ui::bind; PTT/mic (L11457-11515) → ui::mic; screen/recording (L11515-11690) → ui::screen; remote control (L11689-12218) → ui::control
- [x] invites (L12260-12320) → ui::invites; file transfer/preview (L12542-12966) → ui::files
- [x] DMs (L12966-13622) → ui::dm; lobbies (L13622-13886) → ui::lobbies; lightbox (L13886-14260) → ui::lightbox; shortcuts (L14260-15157) → ui::shortcuts

js/** → crates/ui
- [x] ts-ui, status, activity, profile, shell-core, shell-friends, shell-dm, call-tiles
- [x] emoji, typing, dm-extras, dm-resize, color-picker, media-library, media-collect
- [x] space: crypto, store, groups, server-state (core + tests), servers; views: group, server, server dialogs
- [x] teams: call-log, direct-call, calendar, calls, shell-teams
- [x] activities: whiteboard, watch-together, shared-browser, uno, vampire-villager, lucky-wheel, name-city, poll

Wrap-up
- [x] e2e harness in Rust (xtask::e2e, CDP) — `cargo xtask e2e --list`: shell, servers, voice (+ RNNoise
      worklet, audio energy), friends-dm, server-join, screen-share, activities (poll + whiteboard sync),
      presence (online / DND / offline), join-request, groups (+ group call), sfw-browser, shared-browser,
      games (lucky wheel + Uno), vampire (+ fake-Ollama bots), panels (shortcuts, media library, focus layout)
- [x] i18n audit (xtask::i18n) — 13/13 catalogues complete, 0 unknown UI keys
- [x] shared browser SFW thumbnail scan (nsfwjs, like 1.x; lazy-loaded thumbnails are now scanned too)
- [x] installer migration hooks, tested against a fake 1.x install (`cargo xtask installer-hooks`)
- [x] remove the JavaScript sources, package.json, node tooling; README; release workflow

Bugs the e2e suite found and fixed
- `dom::data` read camelCase keys literally — 83 call sites (server menu, settings panels, theme
  presets, calendar, profile…) silently did nothing
- `Array::from(undefined)` panic on server events without `added`
- shared browser: creating its child webview in a sync command deadlocked all IPC, and the main window
  with two webviews made every `WebviewWindow` command and `get_webview_window("main")` fail
  (native events stopped) — commands now take `Webview`, lookups use `get_window`/`get_webview`
- from 1.x: 13 strings untranslated in every catalogue; Vampire-Villager guests never got the role
  reveal (roles were sent before the "started" state) and lobby joiners were not counted before start

Not verified
- remote control handoff / cursor: drives the real mouse and keyboard, not run unattended
- the real electron-updater → 2.x update and electron-builder's own uninstaller (the hook logic is
  tested with stand-ins; a real 1.x install was not touched on this machine)
