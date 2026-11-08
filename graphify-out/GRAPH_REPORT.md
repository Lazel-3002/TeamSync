# Graph Report - kanka-voice  (2026-11-08)

## Corpus Check
- 164 files · ~591,245 words
- Verdict: corpus is large enough that graph structure adds value.

## Summary
- 4154 nodes · 11790 edges · 128 communities (122 shown, 6 thin omitted)
- Extraction: 97% EXTRACTED · 3% INFERRED · 0% AMBIGUOUS · INFERRED: 299 edges (avg confidence: 0.8)
- Token cost: 0 input · 0 output

## Graph Freshness
- Built from commit: `9dc2a766`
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
- E2E Test: Lucky Wheel
- E2E Test: Quick Poll
- E2E Test: Focus Minimize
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
- sendFile
- E2E Test Runner
- harness.js
- ts-ui.js
- call-tiles.js
- shell-friends.js
- activity.js
- quick-poll-redesign.test.js
- rnnoise-audio.test.js
- Whiteboard Feature
- shell-strings.js
- Modal Patch
- groups.js
- initCustomThemeEditor
- server-state.js
- group-view.js
- store.js
- server-dialogs.js
- App Icon & Logo Assets
- Cross-Fetch Dependency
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
- App State Module
- App Entry Point
- Vite Config
- nsis
- seed_machine_draft.py
- settings-language.test.js
- TeamSync localization terminology
- catalogs.bundle.js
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
- media-collect-resize.test.js
- getBroadcastAddresses
- shortcodes.js
- direct-call.js
- calendar.js
- calls.js
- createPeerConnection
- CapabilityRemote
- shell-navigation.test.js
- teams-strings.js
- show_card
- downloads.rs
- startup.rs
- invites.rs
- TeamSync — Rust rewrite
- Capability
- Capability
- tray.rs
- desktop-schema.json
- shell.rs
- local
- description
- local
- TeamSyncRnnoise
- Value
- ui/src/lib.rs
- windows-schema.json
- run
- render_editor

## God Nodes (most connected - your core abstractions)
1. `t()` - 143 edges
2. `g()` - 75 edges
3. `w()` - 66 edges
4. `tv()` - 49 edges
5. `get()` - 49 edges
6. `ServerState` - 48 edges
7. `Element` - 48 edges
8. `Client` - 41 edges
9. `u()` - 40 edges
10. `invoke()` - 40 edges

## Surprising Connections (you probably didn't know these)
- `request_control()` --calls--> `t()`  [INFERRED]
  crates/ui/src/control.rs → crates/ui/src/i18n.rs
- `copy_text()` --calls--> `t()`  [INFERRED]
  crates/ui/src/shell/ui.rs → crates/ui/src/i18n.rs
- `tray()` --calls--> `apply()`  [INFERRED]
  crates/ui/src/pages.rs → crates/ui/src/lightbox.rs
- `npm run release Build Step` --conceptually_related_to--> `GitHub Releases Link (Lazel-3002/TeamSync)`  [INFERRED]
  .github/workflows/release.yml → docs/index.html
- `find_exes()` --calls--> `walk()`  [INFERRED]
  crates/app/src/activity.rs → crates/ui/src/idb.rs

## Import Cycles
- None detected.

## Communities (128 total, 6 thin omitted)

### Community 0 - "UNO Card Game"
Cohesion: 0.06
Nodes (156): Actions, active_lobby(), add_bot(), add_chat(), add_memory(), Addressed, addressed_for(), after_night() (+148 more)

### Community 1 - "App Shell & Pokedex Data"
Cohesion: 0.06
Nodes (156): topics(), act(), activate(), all(), attempt_submit(), box_for(), can_view(), channel_last_msg_at() (+148 more)

### Community 2 - "Chat & Renderer Utilities"
Cohesion: 0.05
Nodes (147): accent(), add_ops(), announce_remote_activity(), apply_hist(), apply_live(), bbox(), bind_ui(), Board (+139 more)

### Community 3 - "Electron Main Process"
Cohesion: 0.08
Nodes (88): actor_el(), add_bot(), advance(), become_host(), block_effect(), bot_pick_color(), bot_play(), can_play() (+80 more)

### Community 4 - "Pokemon Assets & Landing Docs"
Cohesion: 0.20
Nodes (10): Download CTA Section, Features Section (P2P, Device ID, Screen Share, SFW, Activities, RNNoise), GitHub Releases Link (Lazel-3002/TeamSync), Hero Section (Sıfır Sunucu. Sıfır Sınır.), TeamSync Marketing Landing Page, Zero-Server / No-Account Positioning Rationale, Check Existing Release Step, npm run release Build Step (+2 more)

### Community 5 - "Audio Bitrate & Mic Controls"
Cohesion: 0.05
Nodes (92): apply_mic_state(), apply_ptt_mode(), on_mic_button(), ptt_press(), ptt_release(), MediaStream, set_audio_tracks(), set_mic_enabled() (+84 more)

### Community 6 - "User List & Avatars"
Cohesion: 0.06
Nodes (82): AtomicBool, activity_add_custom(), activity_get_state(), activity_list_running(), activity_remove_custom(), activity_rescan(), activity_set_enabled(), activity_set_hidden() (+74 more)

### Community 7 - "Electron Builder Config"
Cohesion: 0.06
Nodes (82): active_slot(), bind(), check_session(), create_legacy_from_name(), default_account(), delete_device_account(), delete_legacy_account(), device_accounts() (+74 more)

### Community 8 - "Sidebar UI Components"
Cohesion: 0.09
Nodes (88): add_detail_tags(), add_files(), advance_detail(), badge(), bind_collect(), bind_dropzone(), bind_filter_group(), clean_name() (+80 more)

### Community 9 - "WebRTC ICE & TURN"
Cohesion: 0.09
Nodes (88): activate(), active_call(), active_call_rt(), apply_effects(), beacon_loop(), Call, call_room(), check_permission() (+80 more)

### Community 10 - "E2E Test: MQTT/First Run"
Cohesion: 0.07
Nodes (70): add_custom(), build_index(), Current, Detector, find_exes(), icon_data_url(), Index, index_file() (+62 more)

### Community 11 - "E2E Test Harness"
Cohesion: 0.05
Nodes (74): apply_shared_turn(), build_turn_url_list(), custom_turn(), detect_tunnel_interference(), diagnose_failure(), doh_resolve(), entry_has_turn(), fetch_json() (+66 more)

### Community 12 - "E2E Test: Scroll/Download"
Cohesion: 0.07
Nodes (52): account_code(), credentials(), device_id(), device_info(), device_secret(), forget_imported(), identity_file(), import_account_code() (+44 more)

### Community 13 - "Native Dependencies"
Cohesion: 0.11
Nodes (29): bind_founder_toggles(), bind_ui(), input_of(), refresh_sfw_chat_ban_settings(), render_founder_panel(), reopen_founder_panel(), Event, HtmlElement (+21 more)

### Community 14 - "Shared Browser Feature"
Cohesion: 0.06
Nodes (46): connect(), Decoder, dedupe_key(), disconnect(), frame(), large_lengths_and_acks(), Packet, pingreq() (+38 more)

### Community 15 - "Focus Mode UI"
Cohesion: 0.07
Nodes (74): activity_add_custom(), activity_get_state(), activity_list_running(), activity_remove_custom(), activity_rescan(), activity_set_enabled(), activity_set_hidden(), app_quit_force() (+66 more)

### Community 16 - "E2E Test: RNNoise Toggle"
Cohesion: 0.06
Nodes (63): block_suspension(), Blocker, forward(), raise_priorities(), AppHandle, LPARAM, LRESULT, Send (+55 more)

### Community 17 - "Pokemon Data Fetch Tool"
Cohesion: 0.06
Nodes (72): attendees_html(), bind(), Cal, day_key(), day_ms(), dur_label(), end_of(), Event (+64 more)

### Community 18 - "Build Tooling Dependencies"
Cohesion: 0.09
Nodes (64): bound(), done(), key(), open(), req(), FnMut, FnOnce, IdbDatabase (+56 more)

### Community 19 - "Chat Messaging & Invites"
Cohesion: 0.10
Nodes (59): apply(), as_int(), Ban, base_perms(), can_manage_role(), Channel, channel_name(), channel_perms() (+51 more)

### Community 20 - "Diagnostics Tool"
Cohesion: 0.10
Nodes (55): Closer, bans_html(), can(), close_btn(), date_str(), delete_html(), expiry_text(), file_to_icon() (+47 more)

### Community 21 - "applyUserTheme"
Cohesion: 0.07
Nodes (55): ArrayBuffer, AudioNode, apply_room_noise_suppression(), apply_speaker_to(), apply_speaker_to_all(), audio_constraints(), can_compile_wasm(), close_preview_graph() (+47 more)

### Community 22 - "Yapay Denetleyici Tool"
Cohesion: 0.11
Nodes (57): all_voted(), apply(), Catalog, Challenge, close(), Data, emit(), empty_scores() (+49 more)

### Community 23 - "censorProfaneText"
Cohesion: 0.07
Nodes (50): AudioChain, Channel, Friend, friend_id(), FriendRequest, global_mqtt(), has_peer(), IncomingDmFile (+42 more)

### Community 24 - "NPM Scripts"
Cohesion: 0.12
Nodes (55): active_sid(), bind(), can(), can_manage_anything(), cooldown_left(), detail(), find_event(), hydrate_all() (+47 more)

### Community 25 - "RNNoise Noise Suppression"
Cohesion: 0.10
Nodes (50): BTreeSet, Alloc, arg(), attach_console(), attr(), build_msg(), client(), Creds (+42 more)

### Community 26 - "Smeargle Sprite Generator"
Cohesion: 0.14
Nodes (51): apply_remote_nav(), apply_video_sync(), broadcast_auth(), can_interact(), card_open(), current_url(), ensure_parked(), eval() (+43 more)

### Community 27 - "Package Metadata"
Cohesion: 0.10
Nodes (46): Arc, apply_lock(), build_engine(), cache_path(), configure(), create(), emit_main(), get() (+38 more)

### Community 28 - "E2E Test: Lucky Wheel"
Cohesion: 0.11
Nodes (53): t(), active_mic_device_id(), active_speaker_device_id(), apply_microphone_volume(), apply_speaker_volume(), apply_user_language(), check_radio(), checked_value() (+45 more)

### Community 29 - "E2E Test: Quick Poll"
Cohesion: 0.17
Nodes (26): decrypt_any(), dpapi(), os_crypt_key(), protect(), read_secret_file(), Option, Path, Result (+18 more)

### Community 30 - "E2E Test: Focus Minimize"
Cohesion: 0.07
Nodes (45): accept_invite(), add_friend_clicked(), bind(), close_join_request_note(), decline_pending_join(), ensure_bound(), friend_row(), is_persistent_friend_id() (+37 more)

### Community 31 - "E2E Test: Friend List"
Cohesion: 0.09
Nodes (36): apply_structured(), format_date_time(), format_time(), I18n, lang(), LangMeta, locale_tag(), observe_legacy_text() (+28 more)

### Community 32 - "appendChat"
Cohesion: 0.12
Nodes (32): access_token(), base_url(), Body, cfg(), Config, enc(), Error, from() (+24 more)

### Community 33 - "diagnose.js"
Cohesion: 0.14
Nodes (42): active_host(), bind(), clear_control_offer(), close_active_control_session(), close_ctrl_modal(), close_ctrl_offer_note(), controlled_by(), grant_control_to() (+34 more)

### Community 35 - "Watch Together Feature"
Cohesion: 0.11
Nodes (25): Child, Ctx, denoises_frames(), rn_free(), rn_input(), rn_new(), rn_output(), rn_process() (+17 more)

### Community 36 - "README Documentation"
Cohesion: 0.40
Nodes (5): Build & Portable Distribution, P2P Serverless Architecture, Project Structure Layout, RNNoise Noise Suppression, TeamSync Application

### Community 37 - "E2E Test: Pokemon Moves"
Cohesion: 0.08
Nodes (63): is_peer_moderator(), mark_settings_dirty(), active_theme(), apply_custom_colors(), apply_palette_to_editor(), apply_simple_ui(), apply_user_theme(), bind_card_host() (+55 more)

### Community 38 - "HTML Patch Tool v1"
Cohesion: 0.15
Nodes (39): act_key(), build_presence(), clear_presence(), cs_key(), Custom, custom_active(), duration_ms(), effective() (+31 more)

### Community 39 - "color-picker.js"
Cohesion: 0.13
Nodes (38): accelerator(), accelerator_key(), activity_foreground(), allowed(), apply_ptt_shortcut(), begin_rebind(), Binding, cancel_rebind() (+30 more)

### Community 40 - "shell-dm.js"
Cohesion: 0.10
Nodes (40): censor(), compact(), has_split_am(), is_az09(), is_letter_or_digit(), is_profane(), is_subsequence(), levenshtein() (+32 more)

### Community 41 - "sendFile"
Cohesion: 0.14
Nodes (38): build(), close(), commit(), current_hex(), dragify(), eligible(), Els, ensure_styles() (+30 more)

### Community 42 - "E2E Test Runner"
Cohesion: 0.13
Nodes (33): active_element(), body(), by_id(), class_id(), click_id(), create(), create_with(), display_id() (+25 more)

### Community 43 - "harness.js"
Cohesion: 0.20
Nodes (29): apply(), bind(), clamp_pan(), close(), compute_fit_scale(), copy_image(), ensure(), fit() (+21 more)

### Community 44 - "ts-ui.js"
Cohesion: 0.15
Nodes (19): activity_html(), banner_style(), card_html(), CardOpts, duration_menu(), event_fid(), frame_title(), init() (+11 more)

### Community 45 - "call-tiles.js"
Cohesion: 0.19
Nodes (34): apply_vote(), cast_vote(), choice(), counts(), editor_options(), editor_rows(), el(), handle_end() (+26 more)

### Community 46 - "shell-friends.js"
Cohesion: 0.21
Nodes (33): clear_inline_layout(), ensure_focus_controls_visible(), enter_focus(), exit_focus(), exit_fullscreen(), filter_activity_cards(), focused(), fullscreen_active() (+25 more)

### Community 47 - "activity.js"
Cohesion: 0.16
Nodes (33): add_control(), add_events(), add_new(), all_spaces(), channel_events(), collect(), control_of(), count_of() (+25 more)

### Community 48 - "quick-poll-redesign.test.js"
Cohesion: 0.13
Nodes (33): Button, Bounds, cursor_pos(), host_point_json(), init(), inject(), Input, kill() (+25 more)

### Community 49 - "rnnoise-audio.test.js"
Cohesion: 0.19
Nodes (32): add_item(), cancel_spin(), color_at(), draw(), draw_canvas(), fit_label(), handle_message(), handle_ready() (+24 more)

### Community 50 - "Whiteboard Feature"
Cohesion: 0.12
Nodes (30): append_file_msg(), chunk_message(), close_file_preview(), confirm_large_file_send(), escape_regex_free_find(), go_to_hit(), handle_message(), init_file_preview_modal() (+22 more)

### Community 51 - "shell-strings.js"
Cohesion: 0.14
Nodes (31): Array, arr(), await_promise(), await_value(), call(), call_async(), from_js(), get() (+23 more)

### Community 52 - "Modal Patch"
Cohesion: 0.17
Nodes (30): bind(), bind_file(), bind_send(), change_avatar(), close_dm(), dm_content_html(), ensure_list(), load_dms() (+22 more)

### Community 53 - "groups.js"
Cohesion: 0.17
Nodes (33): accept(), answered(), call(), call_with(), changed(), current_room(), decline(), dismiss_incoming() (+25 more)

### Community 54 - "initCustomThemeEditor"
Cohesion: 0.11
Nodes (21): clear_interval(), clear_timeout(), copy_to_clipboard(), drop_later(), inner_size(), Interval, Listener, location_search_param() (+13 more)

### Community 55 - "server-state.js"
Cohesion: 0.15
Nodes (30): active_fid(), build_call_toolbar(), clear_find(), close_find(), el_of(), find_input(), group(), in_call() (+22 more)

### Community 56 - "group-view.js"
Cohesion: 0.15
Nodes (28): apply_limiter(), apply_peer_volume(), display_name(), ensure_boost_chain(), gain_to_percent(), init(), intended_volume_is_zero(), key_of() (+20 more)

### Community 57 - "store.js"
Cohesion: 0.19
Nodes (28): Display, tv(), avatar_for(), bind(), current(), friend_rows(), is_viewing(), me() (+20 more)

### Community 58 - "server-dialogs.js"
Cohesion: 0.07
Nodes (28): app, security, windows, withGlobalTauri, build, frontendDist, bundle, active (+20 more)

### Community 59 - "App Icon & Logo Assets"
Cohesion: 0.15
Nodes (39): bind(), clear_unread(), current_dm_view(), date_fmt(), day_label(), day_start(), ensure_loaded(), grouped_html() (+31 more)

### Community 60 - "Cross-Fetch Dependency"
Cohesion: 0.18
Nodes (25): clean_name(), complete_outgoing_friendship(), connect(), deliver_friend_request(), friend_request_rpc(), Guard, is_current(), mark_friend_offline() (+17 more)

### Community 61 - "Notification Window"
Cohesion: 0.17
Nodes (23): AppHandle, show(), base_builder(), color(), configure_webview(), create_cursor_overlay(), create_main(), create_notification() (+15 more)

### Community 62 - "Cursor Overlay Preload"
Cohesion: 0.19
Nodes (24): apply_reaction(), ensure_loaded(), init(), is_pending(), key(), on_ack(), on_friend_online(), on_react() (+16 more)

### Community 63 - "Notification Preload"
Cohesion: 0.18
Nodes (22): attach(), choose(), close_popup(), Data, init(), is_attached(), is_code_char(), load() (+14 more)

### Community 64 - "Tray Preload"
Cohesion: 0.13
Nodes (16): active(), close_all_cards(), close_simple(), handle_message(), init_ui(), name_city_text(), open_simple(), Display (+8 more)

### Community 65 - "Tray Menu"
Cohesion: 0.19
Nodes (21): activity_name(), bind(), check_spectator_ui(), clean_member(), close_activity_modal(), create_lobby(), handle_message(), join_lobby() (+13 more)

### Community 66 - "handlePeerDiscovered"
Cohesion: 0.23
Nodes (22): add_friend_error(), after_render(), bind(), drop_outgoing(), on_friend_request_sent(), Out, out_key(), outgoing() (+14 more)

### Community 67 - "Echo/Mic Threshold Toggles"
Cohesion: 0.19
Nodes (41): activities(), create_room(), create_server(), Ctx, friend_row(), friends_dm(), games(), group_message_shown() (+33 more)

### Community 68 - "Lucky Wheel Feature"
Cohesion: 0.17
Nodes (19): Accel, accelerators(), down(), emit(), init(), kb_proc(), key_vk(), mouse_proc() (+11 more)

### Community 69 - "Poke Feature Init"
Cohesion: 0.14
Nodes (26): Anchor, Avatar, avatar_html(), close_popover(), color_from_string(), copy_text(), format_elapsed(), game_art_html() (+18 more)

### Community 70 - "Supabase Client Dependency"
Cohesion: 0.13
Nodes (21): DynHtml, Element, add_class(), attr(), computed_style(), contains(), data(), data_attr() (+13 more)

### Community 71 - "Preload Script"
Cohesion: 0.21
Nodes (17): add(), clear(), ensure_invite_tile(), Info, init(), is_hex(), peer_info(), remove() (+9 more)

### Community 74 - "Fez SVG Asset"
Cohesion: 0.20
Nodes (17): init(), line_html(), local_activity(), my_verb(), on_dm_typing_event(), on_render(), remote_stopped(), remote_typing() (+9 more)

### Community 75 - "deep-link.js"
Cohesion: 0.20
Nodes (16): decrypt(), derive_key(), encrypt(), matches_webcrypto(), Option, RoomKey, String, Vec (+8 more)

### Community 76 - "App State Module"
Cohesion: 0.27
Nodes (16): call(), current_vid(), ensure_api(), handle_message(), init(), load_video(), on_close_all(), on_state_change() (+8 more)

### Community 77 - "App Entry Point"
Cohesion: 0.24
Nodes (19): bind_settings(), Game, init(), inject(), is_settings_open(), key_of(), mine(), presence_field() (+11 more)

### Community 78 - "Vite Config"
Cohesion: 0.16
Nodes (15): attach_video(), close_mix_ctx(), limit_video_bitrate(), quality(), HtmlVideoElement, JsValue, MediaStream, Result (+7 more)

### Community 79 - "nsis"
Cohesion: 0.28
Nodes (13): check(), check_inner(), client(), enabled(), pick_installer(), AppHandle, Option, Result (+5 more)

### Community 80 - "seed_machine_draft.py"
Cohesion: 0.22
Nodes (23): Command, compile(), nsis_dir(), Path, PathBuf, Result, String, run() (+15 more)

### Community 81 - "settings-language.test.js"
Cohesion: 0.15
Nodes (13): definitions, Number, PermissionEntry, Target, Value, anyOf, description, anyOf (+5 more)

### Community 82 - "TeamSync localization terminology"
Cohesion: 0.22
Nodes (12): forward_to_primary(), from_args(), is_code_char(), listen(), normalize(), pipe_name(), Fn, Option (+4 more)

### Community 83 - "catalogs.bundle.js"
Cohesion: 0.25
Nodes (11): dispatch(), dispatch_custom(), on(), on_capture(), on_el(), on_passive(), EventTarget, F (+3 more)

### Community 84 - "showToast"
Cohesion: 0.15
Nodes (13): properties, Identifier, default, description, type, description, oneOf, type (+5 more)

### Community 85 - "enterFocus"
Cohesion: 0.15
Nodes (13): definitions, Number, PermissionEntry, Target, Value, anyOf, description, anyOf (+5 more)

### Community 86 - "emoji.js"
Cohesion: 0.15
Nodes (18): as_kb(), as_mouse(), by_id_as(), checked(), closest(), closest_el(), event_target_el(), input() (+10 more)

### Community 87 - "shell-teams.js"
Cohesion: 0.30
Nodes (14): apply(), apply_stored(), bind_handle(), clamp(), current(), Drag, init(), measured_reserve() (+6 more)

### Community 88 - "setRemoteControlEnabled"
Cohesion: 0.24
Nodes (11): add_video_card(), build_card_volume_box(), card_id(), is_peer_screen_open(), is_screen_joined(), play(), remove_video_card(), Channel (+3 more)

### Community 89 - "seed_machine_draft.py"
Cohesion: 0.60
Nodes (4): load(), Generate review-required locale drafts; never use this at application runtime., run(), save()

### Community 90 - "TeamSync redesign — handoff prompt for Claude Code"
Cohesion: 0.22
Nodes (8): Decisions already made with the owner (do not re-ask), How to verify (the standard in this repo), Phase 1 — DONE (commits 3d49860, 4506d6e), Phase 2 — DONE: friend groups, group calls, typing, emoji, reactions, Phase 3 — DONE: PC-hosted servers, Phase 4 — Teams-inspired shell (branch `feat/teams-tarzi-arayuz`), TeamSync redesign — handoff prompt for Claude Code, What the owner asked for (from his sketches)

### Community 91 - "createWindow"
Cohesion: 0.17
Nodes (12): $ref, array, null, description, items, type, uniqueItems, description (+4 more)

### Community 92 - "i18n-coverage.test.js"
Cohesion: 0.17
Nodes (12): $ref, array, null, description, items, type, uniqueItems, description (+4 more)

### Community 94 - "renderVirtualCursor"
Cohesion: 0.35
Nodes (10): decrypt(), encrypt(), evp_bytes_to_key(), mqtt_secret_for_topic(), roundtrip(), Option, String, topic_wrapping() (+2 more)

### Community 95 - "media-collect-resize.test.js"
Cohesion: 0.18
Nodes (10): description, identifier, permissions, $schema, windows, core:default, cursor-overlay, main (+2 more)

### Community 96 - "getBroadcastAddresses"
Cohesion: 0.27
Nodes (8): code_from_bytes(), directory_topic(), link(), matches_webcrypto(), material(), parse(), Option, String

### Community 97 - "shortcodes.js"
Cohesion: 0.20
Nodes (10): type, webviews, windows, items, description, items, type, description (+2 more)

### Community 98 - "direct-call.js"
Cohesion: 0.20
Nodes (10): type, webviews, windows, items, description, items, type, description (+2 more)

### Community 99 - "calendar.js"
Cohesion: 0.36
Nodes (8): ctx(), note(), play(), ring_once(), AudioContext, Option, start_ring_loop(), stop_ring_loop()

### Community 100 - "calls.js"
Cohesion: 0.22
Nodes (9): description, properties, required, type, CapabilityRemote, urls, urls, description (+1 more)

### Community 101 - "createPeerConnection"
Cohesion: 0.15
Nodes (13): properties, Identifier, default, description, type, description, oneOf, type (+5 more)

### Community 102 - "CapabilityRemote"
Cohesion: 0.22
Nodes (9): description, properties, required, type, CapabilityRemote, urls, urls, description (+1 more)

### Community 103 - "shell-navigation.test.js"
Cohesion: 0.44
Nodes (7): canonical(), js_number(), js_string(), String, Value, write(), Number

### Community 104 - "teams-strings.js"
Cohesion: 0.42
Nodes (8): handle_sync(), init(), player(), HtmlVideoElement, Option, Value, send(), state_msg()

### Community 105 - "show_card"
Cohesion: 0.25
Nodes (17): answer(), attempt(), cached_rev(), custom_of(), emit_profile(), first_frame_avatar(), friend_model(), on_event() (+9 more)

### Community 106 - "downloads.rs"
Cohesion: 0.46
Nodes (7): download_dir(), handle(), AppHandle, Path, PathBuf, unique_path(), DownloadEvent

### Community 107 - "startup.rs"
Cohesion: 0.50
Nodes (6): apply_status(), init(), init_update_button(), on_download_done(), render_update_btn(), Value

### Community 108 - "invites.rs"
Cohesion: 0.43
Nodes (6): accept(), dismiss(), Invite, HtmlElement, String, show_server_invite_notification()

### Community 109 - "TeamSync — Rust rewrite"
Cohesion: 0.29
Nodes (6): Architecture, Build, Checklist, Migration from 1.x (Electron), Progress, TeamSync — Rust rewrite

### Community 110 - "Capability"
Cohesion: 0.33
Nodes (6): description, required, type, Capability, identifier, permissions

### Community 111 - "Capability"
Cohesion: 0.33
Nodes (6): description, required, type, Capability, identifier, permissions

### Community 112 - "tray.rs"
Cohesion: 0.40
Nodes (5): create(), AppHandle, Result, Value, strings()

### Community 113 - "desktop-schema.json"
Cohesion: 0.40
Nodes (4): anyOf, description, $schema, title

### Community 114 - "shell.rs"
Cohesion: 0.50
Nodes (3): open(), Option, shell_execute()

### Community 115 - "local"
Cohesion: 0.50
Nodes (4): default, description, type, local

### Community 116 - "description"
Cohesion: 0.24
Nodes (16): ensure_loaded(), export_ext(), ext_key(), import_ext(), is_hex(), media_whitelist(), mine(), persist_local() (+8 more)

### Community 117 - "local"
Cohesion: 0.50
Nodes (4): default, description, type, local

### Community 119 - "Value"
Cohesion: 0.33
Nodes (9): action_buttons(), bind_card_actions(), Model, Fn, HtmlElement, Rc, self_model(), show_card() (+1 more)

### Community 125 - "windows-schema.json"
Cohesion: 0.40
Nodes (4): anyOf, description, $schema, title

### Community 126 - "run"
Cohesion: 0.36
Nodes (7): set_text(), cursor_overlay(), notification(), HtmlElement, Value, tray(), update_profile()

### Community 127 - "render_editor"
Cohesion: 0.33
Nodes (7): edit_draft(), editor_dirty(), editor_preview(), is_editor_dirty(), render_editor(), FnOnce, esc()

## Knowledge Gaps
- **128 isolated node(s):** `$schema`, `identifier`, `description`, `main`, `tray-menu` (+123 more)
  These have ≤1 connection - possible missing edges or undocumented components.
- **6 thin communities (<3 nodes) omitted from report** — run `graphify query` to explore isolated nodes.

## Suggested Questions
_Questions this graph is uniquely positioned to answer:_

- **Why does `t()` connect `E2E Test: Lucky Wheel` to `App Shell & Pokedex Data`, `Audio Bitrate & Mic Controls`, `Electron Builder Config`, `Sidebar UI Components`, `WebRTC ICE & TURN`, `E2E Test Harness`, `E2E Test: Scroll/Download`, `Native Dependencies`, `E2E Test: RNNoise Toggle`, `Pokemon Data Fetch Tool`, `Diagnostics Tool`, `applyUserTheme`, `NPM Scripts`, `E2E Test: Focus Minimize`, `E2E Test: Friend List`, `diagnose.js`, `E2E Test: Pokemon Moves`, `color-picker.js`, `shell-dm.js`, `harness.js`, `ts-ui.js`, `shell-friends.js`, `Whiteboard Feature`, `Modal Patch`, `groups.js`, `server-state.js`, `store.js`, `App Icon & Logo Assets`, `Cross-Fetch Dependency`, `handlePeerDiscovered`, `Poke Feature Init`, `App Entry Point`, `startup.rs`, `render_editor`?**
  _High betweenness centrality (0.315) - this node is a cross-community bridge._
- **Why does `w()` connect `Chat & Renderer Utilities` to `rnnoise-audio.test.js`, `App Shell & Pokedex Data`?**
  _High betweenness centrality (0.053) - this node is a cross-community bridge._
- **Why does `Element` connect `Supabase Client Dependency` to `Electron Main Process`, `Poke Feature Init`, `color-picker.js`, `E2E Test Runner`, `ts-ui.js`, `E2E Test: RNNoise Toggle`, `E2E Test: Focus Minimize`, `Diagnostics Tool`, `initCustomThemeEditor`, `emoji.js`, `NPM Scripts`, `store.js`, `server-state.js`, `App Icon & Logo Assets`, `run`?**
  _High betweenness centrality (0.051) - this node is a cross-community bridge._
- **Are the 137 inferred relationships involving `t()` (e.g. with `bind()` and `check_session()`) actually correct?**
  _`t()` has 137 INFERRED edges - model-reasoned connections that need verification._
- **Are the 3 inferred relationships involving `w()` (e.g. with `fit_label()` and `on_direct()`) actually correct?**
  _`w()` has 3 INFERRED edges - model-reasoned connections that need verification._
- **Are the 45 inferred relationships involving `tv()` (e.g. with `update_account_limit_ui()` and `friend_row()`) actually correct?**
  _`tv()` has 45 INFERRED edges - model-reasoned connections that need verification._
- **What connects `$schema`, `identifier`, `description` to the rest of the system?**
  _128 weakly-connected nodes found - possible documentation gaps or missing edges._