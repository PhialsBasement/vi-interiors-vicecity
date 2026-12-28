//! Replaces the game's story script: with the pack [`NAME`] in the game's `pack` folder, the game runs that pack's script of the same name
//! as the main script of story mode, and `Story000` never starts. Without the pack nothing changes.
//!
//! The game picks the main script by name (sub_1429DE7A0) once the level and its packs are loaded. If ours is not there, the game's stays.
//!
//! The file `scripts.json` in the mod's folder, made by vi-vicecity's build.sh, has the libraries that each script of the pack needs. The game reads
//! them from the pack's archive once, and loses them when a game is started or loaded again; it then crashes as it links the script (sub_143E09470).

use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use pengvin_mod::hooks::Regs;
use pengvin_mod::{Host, LogLevel};
use serde::Deserialize;

use crate::{HOST, interior};

/// The pack, and the script in it.
pub const NAME: &str = "vicecity";
/// The pack with the world that the story is set in.
pub const MAP: &str = "vicecity_map";
/// The pack with the story's cutscenes: their movements, sound, subtitles and sets.
pub const SCENES: &str = "vicecity_scenes";
/// The pack with the vehicles that the game has nothing like.
pub const VEHICLES: &str = "vicecity_vehicles";

/// Kills the player every five seconds after a minute outside of Leonida, and sinks boats and drops planes there (sub_1428537D0): Vice City
/// stands outside. It is left as it starts, before it takes its lock.
pub const LEAVING_MAP_RULE: usize = 0x285_37D0;
pub const LEAVING_MAP_RULE_BYTES: [u8; 12] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53];
pub const RETURN: [u8; 12] = [0xC3, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90];

/// Puts the main script of the game mode into [`MAIN_SCRIPT`]; and the one place that calls it.
pub const CHOOSE_SCRIPT: usize = 0x2AF_EEA0;
pub const CHOOSE_SCRIPT_CALL: usize = 0x29D_E7B3;
const MAIN_SCRIPT: usize = 0x697_EE34;
/// `Story000`, the main script of story mode.
const STOCK_STORY: u32 = 0x5B5E_EFFE;

/// The game's store of scripts: a chained hash of 12-byte {name, slot, next} entries.
const SCRIPT_STORE: usize = 0x9DD_7BC8;
const NAME_ENTRIES: usize = 0x80;
const NAME_BUCKETS: usize = 0x90;
const NAME_BUCKET_COUNT: usize = 0x98;
const NO_ENTRY: u32 = u32::MAX;
const SLOT_MASK: u32 = 0x3F_FFFF;
/// The libraries that must be loaded before each slot's script: how many slots have a list, and the lists, {count, pointer to the names}.
const NEEDS_COUNT: usize = 0xBC;
const NEEDS: usize = 0xC0;
const NEEDS_STRIDE: usize = 16;
const NEEDS_NAMES: usize = 8;

/// `(slot, names)`: writes such a list; the game does it as it reads a script archive. It copies the names.
const SET_NEEDS: usize = 0x29E_7CA0;
type SetNeeds = unsafe extern "win64" fn(u32, *const Names);

#[repr(C)]
struct Names {
    first: *const u32,
    count: u16,
}

const FILE: &str = "scripts.json";
const MOST_SCRIPTS: usize = 256;
/// Of one script.
const MOST_LIBRARIES: usize = 64;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    scripts: Vec<Script>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Script {
    name: String,
    /// Their names' hashes, in the script's own order.
    libraries: Vec<u32>,
}

/// The pack's scripts.
static SCRIPTS: OnceLock<Vec<Script>> = OnceLock::new();

fn checked(file: File) -> Result<Vec<Script>, String> {
    if file.scripts.len() > MOST_SCRIPTS {
        return Err(format!("{} scripts; at most {MOST_SCRIPTS}", file.scripts.len()));
    }
    if let Some(script) = file.scripts.iter().find(|script| script.libraries.is_empty() || script.libraries.len() > MOST_LIBRARIES) {
        return Err(format!("{} has {} libraries; 1 to {MOST_LIBRARIES} can be", script.name, script.libraries.len()));
    }
    if !file.scripts.iter().any(|script| script.name == NAME) {
        return Err(format!("{NAME} is not in it"));
    }
    Ok(file.scripts)
}

/// Keeps the mod's file of the scripts, if there is one.
pub fn read(mod_dir: &str) -> Result<(), String> {
    let path = Path::new(mod_dir).join(FILE);
    if !path.exists() {
        return Ok(());
    }
    let scripts = interior::read_text(&path)
        .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
        .and_then(checked)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let _ = SCRIPTS.set(scripts);
    Ok(())
}

/// The game's script threads: pointers to them, and how many there are.
const THREADS: usize = 0x9DF_7858;
const THREAD_COUNT: usize = 0x9DF_7860;
/// Fields of a thread: its program, whose name is at [`PROGRAM_NAME`], and its number, 0 when unused.
const THREAD_PROGRAM: usize = 0x270;
const PROGRAM_NAME: usize = 0x10;
const THREAD_NUMBER: usize = 840;

static LAST_SEEN: AtomicU32 = AtomicU32::new(0);

/// The game's 32-bit hash of a lower-case name.
pub fn joaat(name: &str) -> u32 {
    let mut hash = 0u32;
    for byte in name.bytes() {
        hash = hash.wrapping_add(u32::from(byte));
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

unsafe fn word(at: usize) -> u32 {
    // SAFETY: the caller's.
    unsafe { *(at as *const u32) }
}

unsafe fn pointer(at: usize) -> usize {
    // SAFETY: the caller's.
    unsafe { *(at as *const usize) }
}

/// The slot that the game has for a script of this name, loaded or not.
unsafe fn slot_of(base: usize, name: u32) -> Option<usize> {
    let store = base + SCRIPT_STORE;
    // SAFETY (all reads): fields of the game's own store, laid out as sub_1429DE7A0 reads them.
    unsafe {
        let count = word(store + NAME_BUCKET_COUNT);
        if count == 0 {
            return None;
        }
        let mut index = word(pointer(store + NAME_BUCKETS) + 4 * (name % count) as usize);
        while index != NO_ENTRY {
            let entry = pointer(store + NAME_ENTRIES) + 12 * index as usize;
            if word(entry) == name {
                let slot = word(entry + 4) & SLOT_MASK;
                return (slot != SLOT_MASK).then_some(slot as usize);
            }
            index = word(entry + 8);
        }
    }
    None
}

/// The libraries that the game would load before the script in a slot.
unsafe fn listed_needs(base: usize, slot: usize) -> Vec<u32> {
    let store = base + SCRIPT_STORE;
    // SAFETY: the lists as sub_142994B10 reads them.
    unsafe {
        if slot >= word(store + NEEDS_COUNT) as usize {
            return Vec::new();
        }
        let list = pointer(store + NEEDS) + slot * NEEDS_STRIDE;
        let names = pointer(list + NEEDS_NAMES);
        if names == 0 {
            return Vec::new();
        }
        (0..word(list) as usize).map(|k| word(names + 4 * k)).collect()
    }
}

/// Gives a script its list of libraries if the game has none. Says whether the list is there and right.
unsafe fn restore_needs(host: &Host, script: &Script) -> bool {
    let (base, name) = (host.title_base(), &script.name);
    // SAFETY: the script store exists; the signature of the title function at this address in 1.0.2.1.
    unsafe {
        let Some(slot) = slot_of(base, joaat(name)) else {
            host.log(LogLevel::Error, &format!("story: the game does not know the script {name}"));
            return false;
        };
        if listed_needs(base, slot).is_empty() {
            let set_needs: SetNeeds = std::mem::transmute(base + SET_NEEDS);
            set_needs(slot as u32, &Names { first: script.libraries.as_ptr(), count: script.libraries.len() as u16 });
            host.log(LogLevel::Info, &format!("story: the game had lost the libraries of {name}; put back {}", script.libraries.len()));
        }
        let is_right = listed_needs(base, slot) == script.libraries;
        if !is_right {
            host.log(LogLevel::Error, &format!("story: the libraries of {name} are not those in {FILE}; is the file of another build?"));
        }
        is_right
    }
}

/// Runs after the game has chosen the main script of a game mode, on its own thread.
pub unsafe extern "C" fn choose_ours(_user: usize, _regs: *mut Regs) {
    let Some(host) = HOST.get() else { return };
    let base = host.title_base();
    let main_script = (base + MAIN_SCRIPT) as *mut u32;
    // SAFETY: the variable the hooked function has just written.
    if unsafe { *main_script } != STOCK_STORY {
        return;
    }
    let ours = joaat(NAME);
    // SAFETY: the script store exists: the caller looks the main script up in it next.
    if unsafe { slot_of(base, ours) }.is_none() {
        return;
    }
    let Some(scripts) = SCRIPTS.get() else {
        host.log(LogLevel::Error, &format!("story: without {FILE} the pack's scripts can't run"));
        return;
    };
    // SAFETY: as above, before the game asks for any of them.
    let ready: Vec<&str> = scripts.iter().filter(|script| unsafe { restore_needs(host, script) }).map(|script| script.name.as_str()).collect();
    host.log(LogLevel::Info, &format!("story: {} of {} scripts have their libraries", ready.len(), scripts.len()));
    if !ready.contains(&NAME) {
        return;
    }
    // SAFETY: as above.
    unsafe { *main_script = ours };
    host.log(LogLevel::Info, &format!("story: {NAME} is the main script"));
}

/// The number of the thread that runs a script, or None.
unsafe fn thread_of(base: usize, script: u32) -> Option<u32> {
    // SAFETY (all reads): the game's own list of script threads, as sub_143DEC030 reads it, and fields of its entries.
    unsafe {
        let (threads, count) = (pointer(base + THREADS), *((base + THREAD_COUNT) as *const u16));
        (0..usize::from(count)).map(|i| pointer(threads + 8 * i)).find_map(|thread| {
            if thread == 0 || word(thread + THREAD_NUMBER) == 0 {
                return None;
            }
            let program = pointer(thread + THREAD_PROGRAM);
            (program != 0 && word(program + PROGRAM_NAME) == script).then(|| word(thread + THREAD_NUMBER))
        })
    }
}

/// Logs when the story's script starts, ends or starts anew. Call it from the script thread.
pub fn report(host: &Host) {
    // SAFETY: the script thread, in the build that `init` checked.
    let thread = unsafe { thread_of(host.title_base(), joaat(NAME)) }.unwrap_or(0);
    if LAST_SEEN.swap(thread, Ordering::Relaxed) == thread {
        return;
    }
    let state = if thread == 0 { "does not run".into() } else { format!("runs, thread {thread}") };
    host.log(LogLevel::Info, &format!("story: {NAME} {state}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_hash_as_the_game_hashes_them() {
        assert_eq!(joaat("story000"), STOCK_STORY);
    }

    fn file(text: &str) -> Result<Vec<Script>, String> {
        checked(serde_json::from_str(text).map_err(|error| error.to_string())?)
    }

    #[test]
    fn a_file_needs_the_main_script_and_libraries_for_each() {
        assert!(file(r#"{"scripts": [{"name": "vicecity", "libraries": [1]}, {"name": "vc_the_party", "libraries": [1, 2]}]}"#).is_ok_and(|scripts| scripts.len() == 2));
        assert!(file(r#"{"scripts": [{"name": "vc_the_party", "libraries": [1]}]}"#).is_err());
        assert!(file(r#"{"scripts": [{"name": "vicecity", "libraries": []}]}"#).is_err());
    }
}
