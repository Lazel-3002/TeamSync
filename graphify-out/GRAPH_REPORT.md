# Graph Report - TeamSync  (2026-12-04)

## Corpus Check
- 179 files · ~776,914 words
- Verdict: corpus is large enough that graph structure adds value.

## Summary
- 2934 nodes · 7044 edges · 131 communities (115 shown, 16 thin omitted)
- Extraction: 96% EXTRACTED · 4% INFERRED · 0% AMBIGUOUS · INFERRED: 285 edges (avg confidence: 0.65)
- Token cost: 0 input · 0 output

## Graph Freshness
- Built from commit: `f6bb2ba9`
- Run `git rev-parse HEAD` and compare to check if the graph is stale.
- Run `graphify update .` after code changes (no API cost).

## Community Hubs (Navigation)
- UNO Card Game
- App Shell & Pokedex Data
- Chat & Renderer Utilities
- Electron Main Process
- Pokemon Assets & Landing Docs
- Audio Bitrate & Mic Controls
- User List & Avatars
- Electron Builder Config
- Sidebar UI Components
- WebRTC ICE & TURN
- E2E Test: MQTT/First Run
- E2E Test Harness
- E2E Test: Scroll/Download
- Native Dependencies
- Shared Browser Feature
- Focus Mode UI
- E2E Test: RNNoise Toggle
- Pokemon Data Fetch Tool
- Build Tooling Dependencies
- Chat Messaging & Invites
- Diagnostics Tool
- applyUserTheme
- Yapay Denetleyici Tool
- censorProfaneText
- NPM Scripts
- RNNoise Noise Suppression
- Smeargle Sprite Generator
- Package Metadata
- dm-e2ee.js
- E2E Test: Quick Poll
- initCustomThemeEditor
- E2E Test: Friend List
- appendChat
- diagnose.js
- Pokemon Sprite Assets
- Watch Together Feature
- README Documentation
- E2E Test: Pokemon Moves
- HTML Patch Tool v1
- color-picker.js
- shell-dm.js
- connectGlobalBroker
- E2E Test Runner
- harness.js
- ts-ui.js
- call-tiles.js
- shell-friends.js
- activity.js
- focus-minimize-responsive.test.js
- rnnoise-audio.test.js
- Whiteboard Feature
- Modal Patch
- groups.js
- net-settings.js
- profile-media-p2p.test.js
- group-view.js
- store.js
- server-dialogs.js
- App Icon & Logo Assets
- harness.js
- Notification Window
- Cursor Overlay Preload
- Notification Preload
- Tray Preload
- Tray Menu
- handlePeerDiscovered
- Echo/Mic Threshold Toggles
- Lucky Wheel Feature
- Poke Feature Init
- Supabase Client Dependency
- Preload Script
- Manual Sound Tester
- Readme Tooling Docs
- Fez SVG Asset
- deep-link.js
- App Entry Point
- color-picker.js
- seed_machine_draft.py
- settings-language.test.js
- TeamSync localization terminology
- showToast
- enterFocus
- emoji.js
- shell-teams.js
- setRemoteControlEnabled
- seed_machine_draft.py
- TeamSync redesign — handoff prompt for Claude Code
- createWindow
- i18n-coverage.test.js
- TeamSync localization terminology
- renderVirtualCursor
- dm-e2ee.test.js
- lucky-wheel-redesign.test.js
- direct-call.js
- media-collect-resize.test.js
- calls.js
- createPeerConnection
- quick-poll-redesign.test.js
- shell-navigation.test.js
- account-code-ui.test.js
- media-library.test.js
- startPttHook
- getBroadcastAddresses
- quick-poll-redesign.test.js
- media-collect-resize.test.js
- electronLanguages
- package.json
- MainActivity.java
- TeamSync Mobil (Android)
- ExampleInstrumentedTest.java
- vite.config.js
- ExampleUnitTest.java
- gradlew
- i
- rnnoise-noise-suppression.js
- mute-deafen.test.js
- room-qr.js
- focus-minimize-responsive.test.js
- friend-list-responsive.test.js

## God Nodes (most connected - your core abstractions)
1. `evalJS()` - 96 edges
2. `t()` - 82 edges
3. `handleDataMessage()` - 54 edges
4. `waitFor()` - 54 edges
5. `spawnPeer()` - 54 edges
6. `cleanupPeer()` - 48 edges
7. `bindUI()` - 46 edges
8. `showToast()` - 44 edges
9. `render()` - 37 edges
10. `bindUI()` - 30 edges

## Surprising Connections (you probably didn't know these)
- `K()` --indirect_call--> `n()`  [INFERRED]
  test/e2e/server-state.test.js → docs/app/assets/index-xwvY0nsP.js
- `assertNoLeak()` --indirect_call--> `s()`  [INFERRED]
  test/e2e/message-backup.test.js → docs/app/assets/index-xwvY0nsP.js
- `updateProfile()` --semantically_similar_to--> `Shared Browser Card (#sb-card, webview)`  [INFERRED] [semantically similar]
  electron/cursor-overlay.html → index.html
- `_ts()` --indirect_call--> `n()`  [INFERRED]
  diagnostics.js → docs/app/assets/index-xwvY0nsP.js
- `libraryPathsFromVdf()` --indirect_call--> `n()`  [INFERRED]
  electron/activity-parsers.js → docs/app/assets/index-xwvY0nsP.js

## Import Cycles
- None detected.

## Hyperedges (group relationships)
- **Legacy Vanilla vs React App Entry Points** — src_index_entry [INFERRED 0.80]
- **Room Activity Cards (Whiteboard, YouTube Watch-Together, Shared Browser, UNO) share the #grid focus-layout mechanism** — index_grid_cards_area, index_whiteboard_card, index_youtube_watch_together_card, index_shared_browser_card, index_uno_card [EXTRACTED 0.90]
- **Create-Room premium options (RNNoise, SFW AI, Game Mode, Relay, Bitrate) configured together at room creation** — index_step_create_form, index_rnnoise_toggle_option, index_sfw_toggle_option, index_game_mode_toggle_option, index_relay_toggle_option, index_bitrate_select [EXTRACTED 0.90]
- **TeamSync release pipeline: version bump in index/docs marketing pages triggers GitHub Actions build published to GitHub Releases** — github_workflows_release_release_workflow, docs_index_github_releases_link, index_teamsync_login_flow [INFERRED 0.65]

## Communities (131 total, 16 thin omitted)

### Community 0 - "UNO Card Game"
Cohesion: 0.11
Nodes (59): handleUnoMessage(), initUno(), UNO_COLORS, UNO_GLYPH, unoActorEl(), unoAddBot(), unoBecomeHost(), unoBlockEffect() (+51 more)

### Community 1 - "App Shell & Pokedex Data"
Cohesion: 0.08
Nodes (39): App(), Chat(), Dashboard(), accountItemStyle, cardStyle, containerStyle, deleteBtnStyle, inputStyle (+31 more)

### Community 2 - "Chat & Renderer Utilities"
Cohesion: 0.02
Nodes (118): ACTIVITY_CARD_IDS, ACTIVITY_COVER_LOCALES, appendFileMsg(), AUDIO_CHANNEL_FIELDS, badWordsList, broadcastFounderClaim(), BUILT_IN_THEME_PRESETS, censorProfaneText() (+110 more)

### Community 3 - "Electron Main Process"
Cohesion: 0.04
Nodes (34): accountIdentityFile, { app, BrowserWindow, ipcMain, desktopCapturer, globalShortcut, Menu, Notification, powerMonitor, powerSaveBlocker, screen, shell, Tray, nativeImage, safeStorage }, backupKeysFile, baseUserData, boundedString(), codeRotationFile, deepLink, deviceIdentityFile (+26 more)

### Community 4 - "Pokemon Assets & Landing Docs"
Cohesion: 0.07
Nodes (32): Download CTA Section, Features Section (P2P, Device ID, Screen Share, SFW, Activities, RNNoise), GitHub Releases Link (Lazel-3002/TeamSync), Hero Section (Sıfır Sunucu. Sıfır Sınır.), TeamSync Marketing Landing Page, Zero-Server / No-Account Positioning Rationale, Active Profile Badge Element, Cursor Overlay #cursor Element (+24 more)

### Community 5 - "Audio Bitrate & Mic Controls"
Cohesion: 0.15
Nodes (25): apply(), basePerms(), canManageRole(), channelName(), channelPerms(), checkMessage(), cleanOverrides(), createState() (+17 more)

### Community 6 - "User List & Avatars"
Cohesion: 0.15
Nodes (10): catalogDir, EXPECTED_LOCALES, fs, path, renderer, report, requiredLegacy, requiredStructured (+2 more)

### Community 7 - "Electron Builder Config"
Cohesion: 0.08
Nodes (54): applyPttMode(), applyPttShortcut(), beginShortcutRebind(), cancelShortcutRebind(), copySettingsText(), formatUserDateTime(), getNickname(), getPttAccelerator() (+46 more)

### Community 8 - "Sidebar UI Components"
Cohesion: 0.10
Nodes (19): actionSectionStyle, avatarStyle, badgeStyle, baseActionBtn, btnCreateStyle, btnJoinStyle, emptyTextStyle, friendAvatarPlaceholder (+11 more)

### Community 9 - "WebRTC ICE & TURN"
Cohesion: 0.06
Nodes (90): mark(), APP_THEMES, applyCustomThemeColors(), applyMicrophoneVolume(), applyMotionFx(), applyPaletteToEditor(), applyRoomNoiseSuppression(), applySimpleUi() (+82 more)

### Community 10 - "E2E Test: MQTT/First Run"
Cohesion: 0.12
Nodes (30): allPlayersVoted(), apply(), bindCloseButton(), calculateRoundScores(), challengeEntries(), closeAllCards(), closeNameCity(), createMultiBrokerClient() (+22 more)

### Community 11 - "E2E Test Harness"
Cohesion: 0.07
Nodes (38): assert, audioState(), setPersonalToggle(), {
  spawnPeer,
  cleanupPeer,
  createRoom,
  joinRoom,
  waitForPeerConnected,
  evalJS,
  waitFor,
}, assert, { spawnPeer, cleanupPeer, evalJS, waitFor, waitForShell, makeFriends, waitForPeerConnected }, { spawnPeer, cleanupPeer, waitFor, evalJS, createRoom }, clickWhenReady() (+30 more)

### Community 12 - "E2E Test: Scroll/Download"
Cohesion: 0.13
Nodes (18): fs, { launch, getPageTarget, cdp, evalJS, waitFor }, os, path, assert, fs, inspectButton(), { launch, getPageTarget, cdp, evalJS, waitFor } (+10 more)

### Community 13 - "Native Dependencies"
Cohesion: 0.18
Nodes (11): cross-fetch, electron-updater, @ghostery/adblocker-electron, @jitsi/robotjs, dependencies, cross-fetch, electron-updater, @ghostery/adblocker-electron (+3 more)

### Community 14 - "Shared Browser Feature"
Cohesion: 0.29
Nodes (16): handleSBMessage(), initSharedBrowser(), sbApplyRemoteNav(), sbBroadcastAuth(), sbCanInteract(), sbConsumeRemoteEcho(), sbCurrentUrl(), sbHandleHostLeft() (+8 more)

### Community 15 - "Focus Mode UI"
Cohesion: 0.17
Nodes (21): _inject(), isSettingsOpen(), refreshState(), renderSettings(), sanitize(), setCurrent(), sourceLabel(), bind() (+13 more)

### Community 16 - "E2E Test: RNNoise Toggle"
Cohesion: 0.07
Nodes (59): actionButtons(), activityHtml(), answer(), bannerStyle(), bindCardActions(), cardHtml(), durationMenu(), editorDirty() (+51 more)

### Community 17 - "Pokemon Data Fetch Tool"
Cohesion: 0.10
Nodes (38): checkSession(), checkUsernameSoon(), deleteDeviceAccount(), deviceLogin(), ensureUsernameThenLogin(), fetchMyUsername(), findSlotForSession(), getActiveSlot() (+30 more)

### Community 18 - "Build Tooling Dependencies"
Cohesion: 0.08
Nodes (25): acorn, concurrently, cross-env, crypto-js, electron, electron-builder, devDependencies, acorn (+17 more)

### Community 19 - "Chat Messaging & Invites"
Cohesion: 0.08
Nodes (45): s(), u(), adoptScreenAudioTransceiver(), applyAudioSdpParams(), applyIceEscalationPolicy(), applyScreenAudioQuality(), applySharedTurn(), applySpeakerTo() (+37 more)

### Community 20 - "Diagnostics Tool"
Cohesion: 0.35
Nodes (11): _analyzeCssText(), _append(), appendCapture(), appendRenderer(), crypto, _extractRule(), fs, init() (+3 more)

### Community 21 - "applyUserTheme"
Cohesion: 0.29
Nodes (6): catalogs, dir, fs, output, path, root

### Community 22 - "Yapay Denetleyici Tool"
Cohesion: 0.09
Nodes (21): A(), addListener(), addWindowListener(), clearAllCookies(), clearCookies(), G(), ge(), hide() (+13 more)

### Community 23 - "censorProfaneText"
Cohesion: 0.05
Nodes (35): ActivityDetector, findExes(), fs, initActivityDetector(), P, path, readJson(), regQuery() (+27 more)

### Community 24 - "NPM Scripts"
Cohesion: 0.36
Nodes (8): AMBERS, assert, check(), contrast(), dist(), lum(), parse(), { spawnPeer, cleanupPeer, evalJS, waitFor, waitForShell }

### Community 25 - "RNNoise Noise Suppression"
Cohesion: 0.43
Nodes (6): canCompileWasm(), createNoiseFilter(), isSupported(), loadArrayBuffer(), loadWasmBinary(), supportsWasmSimd()

### Community 26 - "Smeargle Sprite Generator"
Cohesion: 0.16
Nodes (23): buildPresence(), customActive(), effective(), endOfToday(), ensureLoaded(), expire(), idleMinutes(), ingestPresence() (+15 more)

### Community 27 - "Package Metadata"
Cohesion: 0.17
Nodes (12): scripts, build, build-full, build:react, dev:react, diag, diag:net, i18n:audit (+4 more)

### Community 28 - "dm-e2ee.js"
Cohesion: 0.07
Nodes (52): askKeys(), attach(), canEncryptTo(), dirKey(), enqueue(), hold(), kid(), legacyAllowed() (+44 more)

### Community 29 - "E2E Test: Quick Poll"
Cohesion: 0.25
Nodes (5): assert, fs, os, path, { spawnPeer, cleanupPeer, createRoom, evalJS, waitFor }

### Community 30 - "initCustomThemeEditor"
Cohesion: 0.16
Nodes (8): assert, fs, path, { spawnPeer, cleanupPeer, evalJS, waitFor }, fs, outDir, path, { spawnPeer, cleanupPeer, evalJS, waitForShell, createRoom }

### Community 31 - "E2E Test: Friend List"
Cohesion: 0.06
Nodes (91): activate(), adopt(), boxFor(), canView(), createInvite(), createServer(), deliverPrivate(), discover() (+83 more)

### Community 32 - "appendChat"
Cohesion: 0.19
Nodes (25): applyPrejoinPrefs(), bind(), closeQuickCall(), enter(), exit(), init(), observe(), onCallEnd() (+17 more)

### Community 33 - "diagnose.js"
Cohesion: 0.13
Nodes (17): RFC-5389, ATTR, buildMsg(), crypto, dgram, errText(), https, RFC-6598 (+9 more)

### Community 35 - "Watch Together Feature"
Cohesion: 0.60
Nodes (5): handleWTMessage(), initWatchTogether(), loadWTVideo(), onWTStateChange(), parseYouTubeId()

### Community 36 - "README Documentation"
Cohesion: 0.40
Nodes (5): Build & Portable Distribution, P2P Serverless Architecture, Project Structure Layout, RNNoise Noise Suppression, TeamSync Application

### Community 37 - "E2E Test: Pokemon Moves"
Cohesion: 0.12
Nodes (17): build, appId, directories, npmRebuild, nsis, productName, protocols, publish (+9 more)

### Community 38 - "HTML Patch Tool v1"
Cohesion: 0.22
Nodes (6): assert, fs, inspectFocusLayout(), os, path, {
  spawnPeer,
  cleanupPeer,
  createRoom,
  evalJS,
}

### Community 39 - "color-picker.js"
Cohesion: 0.09
Nodes (44): acceptPeerKey(), aesKey(), announceIdentity(), b64(), buildIds(), canonical(), decrypt(), deviceOnly() (+36 more)

### Community 40 - "shell-dm.js"
Cohesion: 0.12
Nodes (16): AudioDeviceInfo, AudioManager, CapacitorPlugin, IBinder, Intent, CallService, Override, WakeLock (+8 more)

### Community 41 - "connectGlobalBroker"
Cohesion: 0.18
Nodes (19): applyPeerLimiter(), applyPeerVolume(), AUDIO_CHANNELS, buildCardVolumeBox(), buildMenuVolumeBlock(), channelFields(), ensurePeerBoostChain(), getUserVolume() (+11 more)

### Community 42 - "E2E Test Runner"
Cohesion: 0.32
Nodes (7): fs, killStaleTestElectrons(), main(), path, runIsolatedTest(), { spawn }, TEST_TIMEOUT_MS

### Community 43 - "harness.js"
Cohesion: 0.20
Nodes (5): assert, fs, os, path, { spawnPeer, cleanupPeer, evalJS, waitFor, waitForShell, makeFriends }

### Community 44 - "ts-ui.js"
Cohesion: 0.10
Nodes (47): applyBlock(), bind(), blockedList(), blockRecord(), blockSet(), confirmBlock(), dropOutgoing(), emitBlock() (+39 more)

### Community 45 - "call-tiles.js"
Cohesion: 0.13
Nodes (30): add(), clear(), ensureInviteTile(), grid(), peerInfo(), remove(), render(), safeId() (+22 more)

### Community 46 - "shell-friends.js"
Cohesion: 0.14
Nodes (31): bind(), callFriend(), callTarget(), clearUnread(), currentDmView(), dayLabel(), e2eBadge(), ensureLoaded() (+23 more)

### Community 47 - "activity.js"
Cohesion: 0.08
Nodes (59): adoptFriendAvatar(), applyOwnAvatar(), armTimer(), db(), decode(), drawCover(), encodeCanvas(), ensure() (+51 more)

### Community 48 - "focus-minimize-responsive.test.js"
Cohesion: 0.21
Nodes (18): K(), patch(), q(), expiryText(), fileToIcon(), flushPendingLink(), handleLink(), iconPicker() (+10 more)

### Community 49 - "rnnoise-audio.test.js"
Cohesion: 0.10
Nodes (51): label(), bind(), buildModel(), canManageAnything(), cooldownLeft(), findEvent(), fmtTime(), hydrateAll() (+43 more)

### Community 50 - "Whiteboard Feature"
Cohesion: 0.12
Nodes (57): addDetailTags(), addFiles(), advanceDetail(), bindContextMenu(), bindDetailModal(), bindDropzone(), bindFilterGroup(), cleanTag() (+49 more)

### Community 53 - "groups.js"
Cohesion: 0.07
Nodes (79): activate(), activeCall(), adopt(), announceMyCall(), applyEffects(), applyRekey(), applyRekeys(), askOwnEpochs() (+71 more)

### Community 54 - "net-settings.js"
Cohesion: 0.13
Nodes (37): l(), askOwnDevices(), bindGoAccount(), buildChecks(), buildPeersInfo(), channelKey(), gather(), goAccountButton() (+29 more)

### Community 55 - "profile-media-p2p.test.js"
Cohesion: 0.13
Nodes (11): assert, chunk(), crc32(), CRC_TABLE, crypto, fs, {
  launch, getPageTarget, cdp, spawnPeer, cleanupPeer, evalJS, waitFor,
  createRoom, joinRoom, waitForPeerConnected, waitForShell, makeFriends,
}, os (+3 more)

### Community 56 - "group-view.js"
Cohesion: 0.36
Nodes (8): assert, audioStillFlowing(), expectPicture(), rtp(), sampleScreen(), shareViaUi(), sleep(), { spawnPeer, cleanupPeer, createRoom, joinRoom, waitForPeerConnected, evalJS, waitFor }

### Community 57 - "store.js"
Cohesion: 0.21
Nodes (13): addControl(), addEvents(), allSpaces(), channelEvents(), controlOf(), countOf(), eventsOf(), getEvent() (+5 more)

### Community 58 - "server-dialogs.js"
Cohesion: 0.15
Nodes (30): audioCtx(), bellBurst(), bind(), changed(), choice(), customBuffer(), db(), decode() (+22 more)

### Community 60 - "harness.js"
Cohesion: 0.17
Nodes (9): assert, assertNoLeak(), becomeAccount(), clearToasts(), fs, path, settled(), {
  spawnPeer, cleanupPeer, evalJS, waitFor, waitStableIdentity,
} (+1 more)

### Community 66 - "handlePeerDiscovered"
Cohesion: 0.21
Nodes (18): lbApply(), lbClamp(), lbClose(), lbComputeFitScale(), lbCopyImage(), lbEnsure(), lbFit(), lbKeyHandler() (+10 more)

### Community 68 - "Lucky Wheel Feature"
Cohesion: 0.06
Nodes (87): addBot(), addBotMemory(), addLobbyChatMessage(), addressedMessageFor(), afterNight(), analyzeChatClaim(), applyBotReward(), applyBotRole() (+79 more)

### Community 69 - "Poke Feature Init"
Cohesion: 0.05
Nodes (44): assert, fs, openPage(), path, scrollTo(), shot(), {
  spawnPeer, cleanupPeer, evalJS, waitFor, createRoom, joinRoom, waitForPeerConnected, waitStableIdentity,
}, assert (+36 more)

### Community 70 - "Supabase Client Dependency"
Cohesion: 0.12
Nodes (17): files, **/*, !diagnostics, !dist, !docs, !.env, !.github, !graphify-out (+9 more)

### Community 75 - "deep-link.js"
Cohesion: 0.25
Nodes (9): forwardToPrimary(), fs, linkFromArgv(), listen(), net, normalize(), os, path (+1 more)

### Community 79 - "color-picker.js"
Cohesion: 0.24
Nodes (20): build(), close(), commitValue(), dragify(), ensureStyles(), hexToRgb(), loadRecents(), makeSwatch() (+12 more)

### Community 80 - "seed_machine_draft.py"
Cohesion: 0.10
Nodes (51): addGroupEvents(), afterKey(), askKeyLoop(), assertBodySafe(), assertPlainSafe(), boot(), cleanRec(), clearSent() (+43 more)

### Community 81 - "settings-language.test.js"
Cohesion: 0.07
Nodes (20): { spawnPeer, cleanupPeer, waitFor }, assert, {
  spawnPeer,
  cleanupPeer,
  evalJS,
  waitFor,
}, assert, { spawnPeer, cleanupPeer, evalJS }, cleanupPeer(), assert, fs (+12 more)

### Community 82 - "TeamSync localization terminology"
Cohesion: 0.25
Nodes (7): author, description, license, main, name, releaseName, version

### Community 84 - "showToast"
Cohesion: 0.07
Nodes (74): acceptFounderClaim(), addUser(), addVideoCard(), applyAudioBitrateToPeers(), applyFounder(), applyFounderSettingsSnapshot(), applyMicState(), bindUI() (+66 more)

### Community 85 - "enterFocus"
Cohesion: 0.06
Nodes (36): esc(), extractRoomId(), handleHash(), left(), offerRoom(), peerEvent(), render(), runUpdateCheck() (+28 more)

### Community 86 - "emoji.js"
Cohesion: 0.30
Nodes (9): getCookies(), n(), attach(), choose(), closePopup(), openPicker(), renderPopup(), search() (+1 more)

### Community 87 - "shell-teams.js"
Cohesion: 0.23
Nodes (19): activeFid(), bind(), buildCallToolbar(), clearFind(), closeFind(), inCall(), joinById(), meetNow() (+11 more)

### Community 88 - "setRemoteControlEnabled"
Cohesion: 0.36
Nodes (10): handleLocalMouseDown(), handleLocalMouseMove(), hideVirtualCursor(), normalizePrimaryPoint(), releaseRemoteHeldInput(), renderCursorForOwner(), setRemoteControlEnabled(), startLocalInputHook() (+2 more)

### Community 89 - "seed_machine_draft.py"
Cohesion: 0.60
Nodes (4): load(), Generate review-required locale drafts; never use this at application runtime., run(), save()

### Community 90 - "TeamSync redesign — handoff prompt for Claude Code"
Cohesion: 0.17
Nodes (11): Call sounds (uncommitted, after Phase 6), Decisions already made with the owner (do not re-ask), How to verify (the standard in this repo), Phase 1 — DONE (commits 3d49860, 4506d6e), Phase 2 — DONE: friend groups, group calls, typing, emoji, reactions, Phase 3 — DONE: PC-hosted servers, Phase 4 — Teams-inspired shell (branch `feat/teams-tarzi-arayuz`), Phase 5 — integration (uncommitted working tree) (+3 more)

### Community 91 - "createWindow"
Cohesion: 0.33
Nodes (6): applyDnsSettings(), createWindow(), getDnsProvider(), getTrayStrings(), mainT(), readSettings()

### Community 92 - "i18n-coverage.test.js"
Cohesion: 0.06
Nodes (111): accentColor(), addOps(), announceRemoteActivity(), applyLive(), bboxOf(), bindUI(), buildSwatches(), call() (+103 more)

### Community 94 - "renderVirtualCursor"
Cohesion: 0.40
Nodes (6): createCursorOverlay(), cursorProfile(), getControlBounds(), renderVirtualCursor(), safeCursorAvatar(), validNormalizedPoint()

### Community 95 - "dm-e2ee.test.js"
Cohesion: 0.17
Nodes (11): {
  APP_DIR, spawnPeer, cleanupPeer, evalJS, waitFor, makeFriends,
}, assert, clearToasts(), CryptoJS, fs, path, rawClient(), rnd() (+3 more)

### Community 96 - "lucky-wheel-redesign.test.js"
Cohesion: 0.29
Nodes (5): assert, fs, inspectWheel(), path, {
  spawnPeer,
  cleanupPeer,
  createRoom,
  evalJS,
  waitFor,
}

### Community 98 - "direct-call.js"
Cohesion: 0.27
Nodes (20): accept(), announceEnd(), answered(), call(), decline(), dismissIncoming(), inviteFids(), inviteToCurrent() (+12 more)

### Community 99 - "media-collect-resize.test.js"
Cohesion: 0.47
Nodes (8): apply(), applyStored(), bindHandle(), clamp(), init(), limitFor(), measuredReserve(), stored()

### Community 100 - "calls.js"
Cohesion: 0.42
Nodes (8): bind(), bucket(), dirLabel(), entryHtml(), fmtDuration(), kindLabel(), render(), renderBadge()

### Community 101 - "createPeerConnection"
Cohesion: 0.09
Nodes (35): acceptServerInvite(), appendChat(), beginRoomOperation(), censoredTextHtml(), cleanFriendEventName(), cleanText(), completeOutgoingFriendship(), connectGlobalBroker() (+27 more)

### Community 102 - "quick-poll-redesign.test.js"
Cohesion: 0.16
Nodes (17): assert, { captureExpr, compareLinear, WAV }, inboundAudioBytes(), measure(), sleep(), { spawnPeer, cleanupPeer, evalJS, waitFor, waitForShell, makeFriends, waitForPeerConnected }, assert, captureExpr() (+9 more)

### Community 103 - "shell-navigation.test.js"
Cohesion: 0.17
Nodes (15): accountCodeFor(), accountRefFor(), accountRefOf(), backupKeyFor(), credentialsFor(), deriveDeviceId(), displayCodeFor(), loadBackupKeys() (+7 more)

### Community 105 - "account-code-ui.test.js"
Cohesion: 0.20
Nodes (12): applyMic(), bindChannel(), dropPeer(), effectiveMic(), leave(), rnnoiseFailed(), sendHello(), setMic() (+4 more)

### Community 106 - "media-library.test.js"
Cohesion: 0.40
Nodes (4): assert, fs, path, {
  spawnPeer,
  cleanupPeer,
  createRoom,
  evalJS,
  waitFor,
}

### Community 107 - "startPttHook"
Cohesion: 0.47
Nodes (6): acquireInputHook(), pttHookKeydown(), pttHookKeyup(), releaseInputHook(), startPttHook(), stopPttHook()

### Community 108 - "getBroadcastAddresses"
Cohesion: 0.26
Nodes (12): constructor(), createPeer(), d(), discover(), iceServers(), makeOffer(), onMqtt(), processSignal() (+4 more)

### Community 109 - "quick-poll-redesign.test.js"
Cohesion: 0.25
Nodes (5): armNavCounter(), assert, http, navigateVia(), { spawnPeer, cleanupPeer, createRoom, joinRoom, waitForPeerConnected, evalJS, waitFor }

### Community 110 - "media-collect-resize.test.js"
Cohesion: 0.40
Nodes (4): assert, fs, path, {
  spawnPeer,
  cleanupPeer,
  evalJS,
  waitFor,
}

### Community 111 - "electronLanguages"
Cohesion: 0.14
Nodes (14): electronLanguages, ar, de, en-GB, en-US, es, es-419, fr (+6 more)

### Community 112 - "package.json"
Cohesion: 0.08
Nodes (23): @capacitor/android, @capacitor/app, @capacitor/cli, @capacitor/core, dependencies, @capacitor/android, @capacitor/app, @capacitor/core (+15 more)

### Community 113 - "MainActivity.java"
Cohesion: 0.47
Nodes (4): BridgeActivity, Bundle, Override, MainActivity

### Community 114 - "TeamSync Mobil (Android)"
Cohesion: 0.33
Nodes (5): Derleme, TeamSync Mobil (Android), Yapı, Yayın, Şu anki durum: 1.0.1 (deneme, Faz 0)

### Community 115 - "ExampleInstrumentedTest.java"
Cohesion: 0.60
Nodes (3): ExampleInstrumentedTest, Test, RunWith

### Community 116 - "vite.config.js"
Cohesion: 0.33
Nodes (4): here, pkg, SHARED, WEB_MANIFEST

### Community 118 - "gradlew"
Cohesion: 0.83
Nodes (3): gradlew script, die(), warn()

### Community 125 - "i"
Cohesion: 0.29
Nodes (8): delete(), detectRoute(), get(), i(), o(), post(), put(), request()

### Community 126 - "rnnoise-noise-suppression.js"
Cohesion: 0.43
Nodes (6): canCompileWasm(), createNoiseFilter(), isSupported(), loadArrayBuffer(), loadWasmBinary(), supportsWasmSimd()

### Community 127 - "mute-deafen.test.js"
Cohesion: 0.67
Nodes (3): getBroadcastAddresses(), getLocalIPs(), startDiscovery()

### Community 128 - "room-qr.js"
Cohesion: 0.67
Nodes (5): close(), onKey(), open(), qrSvg(), roomLink()

### Community 129 - "focus-minimize-responsive.test.js"
Cohesion: 0.33
Nodes (5): assert, fs, inspectControls(), path, {
  spawnPeer,
  cleanupPeer,
  createRoom,
  evalJS,
}

### Community 130 - "friend-list-responsive.test.js"
Cohesion: 0.33
Nodes (5): assert, fs, inspectAtWidth(), path, {
  spawnPeer,
  cleanupPeer,
  evalJS,
  waitFor,
}

## Ambiguous Edges - Review These
- `window.handlePokeImgError() sprite fallback chain` → `PokeAPI (pokeapi.co)`  [AMBIGUOUS]
  index.html · relation: calls

## Knowledge Gaps
- **472 isolated node(s):** `fs`, `path`, `crypto`, `fs`, `path` (+467 more)
  These have ≤1 connection - possible missing edges or undocumented components.
- **16 thin communities (<3 nodes) omitted from report** — run `graphify query` to explore isolated nodes.

## Suggested Questions
_Questions this graph is uniquely positioned to answer:_

- **What is the exact relationship between `window.handlePokeImgError() sprite fallback chain` and `PokeAPI (pokeapi.co)`?**
  _Edge tagged AMBIGUOUS (relation: calls) - confidence is low._
- **Why does `n()` connect `emoji.js` to `Audio Bitrate & Mic Controls`, `account-code-ui.test.js`, `getBroadcastAddresses`, `ts-ui.js`, `i18n-coverage.test.js`, `focus-minimize-responsive.test.js`, `rnnoise-audio.test.js`, `Diagnostics Tool`, `Yapay Denetleyici Tool`, `censorProfaneText`, `net-settings.js`, `dm-e2ee.js`, `i`?**
  _High betweenness centrality (0.197) - this node is a cross-community bridge._
- **Why does `i()` connect `i` to `UNO Card Game`, `account-code-ui.test.js`, `E2E Test: MQTT/First Run`, `activity.js`, `seed_machine_draft.py`, `focus-minimize-responsive.test.js`, `Chat Messaging & Invites`, `enterFocus`, `net-settings.js`, `emoji.js`, `Yapay Denetleyici Tool`?**
  _High betweenness centrality (0.148) - this node is a cross-community bridge._
- **Why does `active()` connect `rnnoise-audio.test.js` to `WebRTC ICE & TURN`, `createWindow`, `Electron Builder Config`?**
  _High betweenness centrality (0.123) - this node is a cross-community bridge._
- **What connects `fs`, `path`, `crypto` to the rest of the system?**
  _472 weakly-connected nodes found - possible documentation gaps or missing edges._
- **Should `UNO Card Game` be split into smaller, more focused modules?**
  _Cohesion score 0.11016949152542373 - nodes in this community are weakly interconnected._
- **Should `App Shell & Pokedex Data` be split into smaller, more focused modules?**
  _Cohesion score 0.07767722473604827 - nodes in this community are weakly interconnected._