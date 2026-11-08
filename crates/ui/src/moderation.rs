//! Room permissions, persistent bans and founder succession
//! (port of renderer.js L6692-6790).

use crate::i18n::t;
use crate::{state, storage, toast};
use std::collections::HashSet;

/// Founder always; moderators only with the partial rights (mute/kick).
pub fn can_manage_room() -> bool {
    state::with(|s| s.is_room_founder || s.moderators.contains(&s.my_id))
}

pub fn is_peer_moderator(id: &str) -> bool {
    state::with(|s| s.moderators.contains(id))
}

/// Founder may act on anyone; a moderator only on ordinary members (never the
/// founder or another moderator). Used both for UI and for validating
/// incoming moderation messages.
pub fn can_moderate_target(actor: &str, target: &str) -> bool {
    let (founder, actor_mod, target_mod) =
        state::with(|s| (s.founder_id.clone(), s.moderators.contains(actor), s.moderators.contains(target)));
    let actor_founder = founder.as_deref() == Some(actor);
    if !actor_founder && !actor_mod {
        return false;
    }
    if actor_founder {
        return true;
    }
    founder.as_deref() != Some(target) && !target_mod
}

fn bans_key(room: &str) -> String {
    format!("teamsync_bans_{room}")
}

pub fn load_room_bans(room: &str) -> HashSet<String> {
    storage::get_json::<Vec<String>>(&bans_key(room)).map(|v| v.into_iter().collect()).unwrap_or_default()
}

pub fn save_room_bans(room: &str) {
    let list: Vec<String> = state::with(|s| s.banned_ids.iter().cloned().collect());
    storage::set_json(&bans_key(room), &list);
}

/// Deterministic successor: earliest-joined moderator still present, else the
/// earliest-joined member; unknown join stamps sort last, ties break by id.
/// Every client computes the same answer, so there is no split brain.
pub fn founder_successor_id() -> Option<String> {
    let (alive, mods) = state::with(|s| {
        let mut alive: Vec<(String, f64)> = Vec::new();
        if !s.my_id.is_empty() {
            alive.push((s.my_id.clone(), s.joined_at));
        }
        for (id, p) in &s.peers {
            if s.founder_id.as_deref() == Some(id.as_str()) || s.banned_ids.contains(id) {
                continue;
            }
            alive.push((id.clone(), p.borrow().joined_at));
        }
        (alive, s.moderators.clone())
    });
    let key = |j: f64| if j > 0.0 { j } else { f64::MAX };
    let order = |a: &(String, f64), b: &(String, f64)| key(a.1).total_cmp(&key(b.1)).then_with(|| a.0.cmp(&b.0));
    let mut m: Vec<_> = alive.iter().filter(|c| mods.contains(&c.0)).cloned().collect();
    m.sort_by(order);
    if let Some(f) = m.first() {
        return Some(f.0.clone());
    }
    let mut all = alive;
    all.sort_by(order);
    all.first().map(|c| c.0.clone())
}

pub fn handle_founder_left(prev_founder: &str) {
    let Some(new_id) = founder_successor_id() else {
        state::with_mut(|s| s.founder_id = None);
        return;
    };
    let me = state::with_mut(|s| {
        s.founder_id = Some(new_id.clone());
        s.moderators.remove(&new_id);
        new_id == s.my_id
    });
    if me {
        let (room, was_muted) = state::with_mut(|s| {
            s.is_room_founder = true;
            let id = s.my_id.clone();
            s.server_muted_ids.remove(&id);
            (s.room.clone(), std::mem::replace(&mut s.server_muted, false))
        });
        if !room.is_empty() {
            save_room_bans(&room);
        }
        if was_muted {
            crate::mic::apply_mic_state();
        }
        crate::users::update_founder_menu_visibility();
        toast::ok(&t("toast.founderLeftBecameOwner"));
    }
    crate::users::refresh_user_role_badge(&new_id);
    if !prev_founder.is_empty() {
        crate::users::refresh_user_role_badge(prev_founder);
    }
}
