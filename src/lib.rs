#![feature(proc_macro_hygiene)]
#![allow(clippy::missing_safety_doc)]

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use smash::app::{lua_bind::*, sv_battle_object, BattleObjectModuleAccessor, FighterEntryID};
use smash::lib::lua_const::*;
use skyline::nn::ro::LookupSymbol;

const LOCAL_PLAYER_IDX: i32 = 0;
const RELEASE_HOLD_FRAMES: u32 = 4;
const REACH: f32 = 16.0;
const MAX_HITBOX_ID: i32 = 8;

static FIGHTER_MANAGER_ADDR: AtomicUsize = AtomicUsize::new(0);
static RELEASE_UNTIL: AtomicU32 = AtomicU32::new(0);
static LAST_FRAME: AtomicU32 = AtomicU32::new(0);

unsafe fn get_player_boma(player_idx: i32) -> Option<*mut BattleObjectModuleAccessor> {
    let mgr_ptr = FIGHTER_MANAGER_ADDR.load(Ordering::Relaxed);
    if mgr_ptr == 0 {
        return None;
    }
    let mgr = *(mgr_ptr as *mut *mut smash::app::FighterManager);
    if mgr.is_null() {
        return None;
    }
    let entry = FighterManager::get_fighter_entry(mgr, FighterEntryID(player_idx));
    if entry.is_null() {
        return None;
    }
    let id = FighterEntry::current_fighter_id(entry);
    let boma = sv_battle_object::module_accessor(id as u32);
    if boma.is_null() { None } else { Some(boma) }
}

unsafe fn incoming_hit(boma: *mut BattleObjectModuleAccessor) -> bool {
    let my_id = (*boma).battle_object_id;
    let my_pos = *PostureModule::pos(boma);

    let mgr_ptr = FIGHTER_MANAGER_ADDR.load(Ordering::Relaxed);
    if mgr_ptr == 0 {
        return false;
    }
    let mgr = *(mgr_ptr as *mut *mut smash::app::FighterManager);
    if mgr.is_null() {
        return false;
    }

    let count = FighterManager::entry_count(mgr);
    for i in 0..count {
        let entry = FighterManager::get_fighter_entry(mgr, FighterEntryID(i));
        if entry.is_null() {
            continue;
        }
        let id = FighterEntry::current_fighter_id(entry);
        if id == my_id {
            continue;
        }
        let other = sv_battle_object::module_accessor(id as u32);
        if other.is_null() || (*other).battle_object_id == my_id {
            continue;
        }

        let opp_pos = *PostureModule::pos(other);
        let dx = opp_pos.x - my_pos.x;
        let dy = opp_pos.y - my_pos.y;
        let dz = opp_pos.z - my_pos.z;
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();

        for h in 0..MAX_HITBOX_ID {
            if !AttackModule::is_attack(other, h, false) {
                continue;
            }
            let data = *AttackModule::attack_data(other, h, false);
            if dist - data.size < REACH {
                return true;
            }
        }
    }
    false
}

unsafe fn should_force_release(boma: *mut BattleObjectModuleAccessor) -> bool {
    let my_boma = match get_player_boma(LOCAL_PLAYER_IDX) {
        Some(b) => b,
        None => return false,
    };
    if boma != my_boma {
        return false;
    }

    let status = StatusModule::status_kind(boma);
    if status == *FIGHTER_STATUS_KIND_GUARD_DAMAGE {
        return false;
    }
    if !(*FIGHTER_STATUS_KIND_GUARD_ON..=*FIGHTER_STATUS_KIND_GUARD).contains(&status) {
        return false;
    }

    let current_frame = MotionModule::frame(boma) as u32;
    let prev_frame = LAST_FRAME.swap(current_frame, Ordering::Relaxed);
    let release_until = RELEASE_UNTIL.load(Ordering::Relaxed);

    if release_until > 0 && current_frame >= prev_frame && current_frame <= release_until {
        return true;
    }

    if incoming_hit(boma) {
        RELEASE_UNTIL.store(current_frame + RELEASE_HOLD_FRAMES, Ordering::Relaxed);
        return true;
    }

    RELEASE_UNTIL.store(0, Ordering::Relaxed);
    false
}

#[skyline::hook(replace = smash::app::lua_bind::ControlModule::check_button_on)]
unsafe fn hook_check_button_on(boma: *mut BattleObjectModuleAccessor, button: i32) -> bool {
    let orig = original!()(boma, button);
    if orig && button == *CONTROL_PAD_BUTTON_GUARD {
        if should_force_release(boma) {
            return false;
        }
    }
    orig
}

#[skyline::hook(replace = smash::app::lua_bind::ControlModule::check_button_off)]
unsafe fn hook_check_button_off(boma: *mut BattleObjectModuleAccessor, button: i32) -> bool {
    let orig = original!()(boma, button);
    if !orig && button == *CONTROL_PAD_BUTTON_GUARD {
        if should_force_release(boma) {
            return true;
        }
    }
    orig
}

#[skyline::main(name = "auto_parry")]
pub fn main() {
    unsafe {
        let mut addr: usize = 0;
        LookupSymbol(
            &mut addr as *mut usize,
            b"_ZN3lib9SingletonIN3app14FighterManagerEE9instance_E\0".as_ptr(),
        );
        FIGHTER_MANAGER_ADDR.store(addr, Ordering::Relaxed);
    }
    skyline::install_hooks!(hook_check_button_on, hook_check_button_off);
}
