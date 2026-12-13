#![feature(proc_macro_hygiene)]
#![allow(clippy::missing_safety_doc)]

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use skyline::nn::ro::LookupSymbol;

const LOCAL_PLAYER_IDX: i32 = 0;
const RELEASE_HOLD_FRAMES: u32 = 4;
const REACH: f32 = 16.0;
const MAX_HITBOX_ID: i32 = 8;

const CONTROL_PAD_BUTTON_GUARD: i32 = 0x8;
const FIGHTER_STATUS_KIND_GUARD_ON: i32 = 0x19;
const FIGHTER_STATUS_KIND_GUARD: i32 = 0x1a;
const FIGHTER_STATUS_KIND_GUARD_DAMAGE: i32 = 0x1c;

#[repr(C)]
#[derive(Copy, Clone)]
pub struct Vector3f {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct AttackData {
    _pad: [u8; 0x38],
    pub size: f32,
}

extern "C" {
    #[link_name = "\u{1}_ZN3app15sv_battle_object15module_accessorEj"]
    fn module_accessor(id: u32) -> *mut u8;

    #[link_name = "\u{1}_ZN3app8lua_bind14FighterManager11entry_countEPNS_14FighterManagerE"]
    fn entry_count(mgr: *mut u8) -> i32;

    #[link_name = "\u{1}_ZN3app8lua_bind14FighterManager17get_fighter_entryEPNS_14FighterManagerENS_14FighterEntryIDE"]
    fn get_fighter_entry(mgr: *mut u8, entry_id: i32) -> *mut u8;

    #[link_name = "\u{1}_ZN3app8lua_bind12FighterEntry18current_fighter_idEPNS_12FighterEntryE"]
    fn current_fighter_id(entry: *mut u8) -> u32;

    #[link_name = "\u{1}_ZN3app8lua_bind13PostureModule3posEPNS_26BattleObjectModuleAccessorE"]
    fn posture_pos(boma: *mut u8) -> *const Vector3f;

    #[link_name = "\u{1}_ZN3app8lua_bind12AttackModule9is_attackEPNS_26BattleObjectModuleAccessorEib"]
    fn is_attack(boma: *mut u8, index: i32, is_shield: bool) -> bool;

    #[link_name = "\u{1}_ZN3app8lua_bind12AttackModule11attack_dataEPNS_26BattleObjectModuleAccessorEib"]
    fn attack_data(boma: *mut u8, index: i32, is_shield: bool) -> *const AttackData;

    #[link_name = "\u{1}_ZN3app8lua_bind12StatusModule11status_kindEPNS_26BattleObjectModuleAccessorE"]
    fn status_kind(boma: *mut u8) -> i32;

    #[link_name = "\u{1}_ZN3app8lua_bind12MotionModule5frameEPNS_26BattleObjectModuleAccessorE"]
    fn motion_frame(boma: *mut u8) -> f32;
}

static FIGHTER_MANAGER_ADDR: AtomicUsize = AtomicUsize::new(0);
static RELEASE_UNTIL: AtomicU32 = AtomicU32::new(0);
static LAST_FRAME: AtomicU32 = AtomicU32::new(0);

unsafe fn get_battle_object_id(boma: *mut u8) -> u32 {
    *(boma.add(0x8) as *const u32)
}

unsafe fn get_player_boma(player_idx: i32) -> Option<*mut u8> {
    let mgr_ptr = FIGHTER_MANAGER_ADDR.load(Ordering::Relaxed);
    if mgr_ptr == 0 {
        return None;
    }
    let mgr = *(mgr_ptr as *mut *mut u8);
    if mgr.is_null() {
        return None;
    }
    let entry = get_fighter_entry(mgr, player_idx);
    if entry.is_null() {
        return None;
    }
    let id = current_fighter_id(entry);
    let boma = module_accessor(id);
    if boma.is_null() { None } else { Some(boma) }
}

unsafe fn incoming_hit(boma: *mut u8) -> bool {
    let my_id = get_battle_object_id(boma);
    let my_pos = *posture_pos(boma);

    let mgr_ptr = FIGHTER_MANAGER_ADDR.load(Ordering::Relaxed);
    if mgr_ptr == 0 {
        return false;
    }
    let mgr = *(mgr_ptr as *mut *mut u8);
    if mgr.is_null() {
        return false;
    }

    let count = entry_count(mgr);
    for i in 0..count {
        let entry = get_fighter_entry(mgr, i);
        if entry.is_null() {
            continue;
        }
        let id = current_fighter_id(entry);
        if id == my_id {
            continue;
        }
        let other = module_accessor(id);
        if other.is_null() || get_battle_object_id(other) == my_id {
            continue;
        }

        let opp_pos = *posture_pos(other);
        let dx = opp_pos.x - my_pos.x;
        let dy = opp_pos.y - my_pos.y;
        let dz = opp_pos.z - my_pos.z;
        let dist = (dx * dx + dy * dy + dz * dz).sqrt();

        for h in 0..MAX_HITBOX_ID {
            if !is_attack(other, h, false) {
                continue;
            }
            let data = *attack_data(other, h, false);
            if dist - data.size < REACH {
                return true;
            }
        }
    }
    false
}

unsafe fn should_force_release(boma: *mut u8) -> bool {
    let my_boma = match get_player_boma(LOCAL_PLAYER_IDX) {
        Some(b) => b,
        None => return false,
    };
    if boma != my_boma {
        return false;
    }

    let status = status_kind(boma);
    if status == FIGHTER_STATUS_KIND_GUARD_DAMAGE {
        return false;
    }
    if !(FIGHTER_STATUS_KIND_GUARD_ON..=FIGHTER_STATUS_KIND_GUARD).contains(&status) {
        return false;
    }

    let current_frame = motion_frame(boma) as u32;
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

#[skyline::hook(replace = hook_check_button_on_sym)]
unsafe fn hook_check_button_on(boma: *mut u8, button: i32) -> bool {
    let orig = original!()(boma, button);
    if orig && button == CONTROL_PAD_BUTTON_GUARD {
        if should_force_release(boma) {
            return false;
        }
    }
    orig
}

#[skyline::hook(replace = hook_check_button_off_sym)]
unsafe fn hook_check_button_off(boma: *mut u8, button: i32) -> bool {
    let orig = original!()(boma, button);
    if !orig && button == CONTROL_PAD_BUTTON_GUARD {
        if should_force_release(boma) {
            return true;
        }
    }
    orig
}

extern "C" {
    #[link_name = "\u{1}_ZN3app8lua_bind13ControlModule15check_button_onEPNS_26BattleObjectModuleAccessorEi"]
    fn hook_check_button_on_sym(boma: *mut u8, button: i32) -> bool;

    #[link_name = "\u{1}_ZN3app8lua_bind13ControlModule16check_button_offEPNS_26BattleObjectModuleAccessorEi"]
    fn hook_check_button_off_sym(boma: *mut u8, button: i32) -> bool;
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
