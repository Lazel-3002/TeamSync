//! The Discord-style shell (port of js/ts-ui.js, status.js, activity.js,
//! profile.js, shell-*.js, call-tiles.js, ui/emoji.js, ui/typing.js,
//! dm-extras.js, dm-resize.js).

pub mod activity;
pub mod core;
pub mod dm;
pub mod dm_extras;
pub mod emoji;
pub mod friends;
pub mod profile;
pub mod resize;
pub mod status;
pub mod tiles;
pub mod typing;
pub mod ui;

/// Same order as the old `<script>` tags / DOMContentLoaded handlers.
pub fn init() {
    ui::init();
    status::init();
    activity::init();
    profile::init();
    core::init();
    friends::bind();
    dm::bind();
    tiles::init();
    emoji::init();
    typing::init();
    dm_extras::init();
    resize::init();
}
