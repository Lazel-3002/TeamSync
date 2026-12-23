//! TeamSync UI (Rust → WebAssembly). Replaces renderer.js and js/**.
//!
//! The same `index.html` markup and stylesheets are used; this crate binds
//! behaviour to them through `web-sys`, exactly as the old scripts did.

#![allow(clippy::too_many_arguments)]

pub mod js;
pub mod dom;
pub mod storage;
pub mod bridge;
pub mod migration;
pub mod pages;
pub mod i18n;
pub mod util;
pub mod state;
pub mod toast;
pub mod mqtt;
pub mod settings;
pub mod theme;
pub mod volume;
pub mod sounds;
pub mod call_sounds;
pub mod profile_media;
pub mod net_settings;
pub mod msg_backup;
pub mod room_qr;
pub mod audio;
pub mod ice;
pub mod rtc;
pub mod signaling;
pub mod supabase;
pub mod accounts;
pub mod modals;
pub mod friends;
pub mod presence;
pub mod room;
pub mod invites;
pub mod crypto;
pub mod speaking;
pub mod moderation;
pub mod users;
pub mod focus;
pub mod video;
pub mod chat;
pub mod messages;
pub mod bind;
pub mod mic;
pub mod screen;
pub mod control;
pub mod files;
pub mod dm;
pub mod lobbies;
pub mod lightbox;
pub mod shortcuts;
pub mod shell;
pub mod media;
pub mod color_picker;
pub mod idb;
pub mod space;
pub mod teams;
pub mod activities;
pub mod startup;

use wasm_bindgen::prelude::*;

#[wasm_bindgen(start)]
pub fn start() {
    // A panic aborts the module; log where and why before that happens.
    std::panic::set_hook(Box::new(|info| {
        js::console_error(&format!("panic: {info}"));
    }));
    let page = dom::body().get_attribute("data-page").unwrap_or_default();
    match page.as_str() {
        "tray" => pages::tray(),
        "notification" => pages::notification(),
        "cursor" => pages::cursor_overlay(),
        _ => migration::before_start(main_page),
    }
}

fn main_page() {
    // Theme first: the stylesheet keeps <body> hidden until data-theme is set
    // (replaces the old inline <head> script that prevented a colour flash).
    let html = dom::html();
    let theme = storage::get("teamsync_theme").unwrap_or_else(|| "aurora".into());
    dom::set_attr(&html, "data-theme", &theme);
    let simple = if storage::get("teamsync_simple_ui").as_deref() == Some("0") { "0" } else { "1" };
    dom::set_attr(&html, "data-simple-ui", simple);
    // Hareketli süsler varsayılan kapalı; yalnızca kullanıcı açarsa '1'.
    dom::set_attr(&html, "data-motion-fx", if storage::get("teamsync_motion_fx").as_deref() == Some("1") { "1" } else { "0" });

    // The saved language is applied before the device sign-in starts, so the
    // auth screen never shows the static Turkish markup.
    settings::apply_user_language(&i18n::lang(), false);
    startup::init();
    // The shortcut gate must be registered before any room key listener.
    shortcuts::init();
    volume::init();
    accounts::bind();
    room::bind();
    friends::bind();
    settings::init_user_settings();
    files::init_preview();
    files::init_drop();
    moderation::init();
    rtc::start_peer_timeout_sweep();
    dm::bind();
    lobbies::bind();
    lightbox::bind();
    control::bind();
    shell::init();
    call_sounds::init();
    net_settings::init();
    media::init();
    color_picker::init();
    space::groups::init();
    space::servers::init();
    space::group_view::bind();
    space::server_view::bind();
    space::server_dialogs::init();
    teams::init();
    dom::spawn(async {
        let env = bridge::get_env().await;
        if let (Some(url), Some(key)) = (env.supabase_url.as_deref(), env.supabase_anon_key.as_deref()) {
            supabase::init(url, key);
        }
        accounts::check_session(env.e2e_offline).await;
    });
    log!("TeamSync UI started (theme {theme})");
}
