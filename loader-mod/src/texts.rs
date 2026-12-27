//! Lets the game find the story's texts by their label alone, as the map's mission entries name them.
//!
//! For a text without a table the game searches a list of tables (sub_1409B3270 fills it). A pack's own table is loaded but does not get in the
//! list, so it is put there once it is known, and held so that it stays loaded.

use std::sync::atomic::{AtomicU32, Ordering};

use pengvin_mod::{Host, LogLevel};

use crate::story::joaat;

/// The table that vi-vicecity's build_scene_text.sh makes.
const TABLE: &str = "vcint";
const FRAMES_BETWEEN_CHECKS: u32 = 60;

/// `(out, hash)`: writes the table's number in the game, with u32::MAX in its upper half if there is none.
const FIND_TABLE: usize = 0x375_8D90;
/// `(number, 0)`: holds a table, and loads it if nobody did before.
const HOLD_TABLE: usize = 0x9B_3230;
/// `(room)`: makes the list larger.
const GROW_LIST: usize = 0x5D8_CBB0;
/// The lock of the list, and what takes and frees it.
const LOCK: usize = 0xAB4_44B8;
const TAKE_LOCK: usize = 0x4B40;
const FREE_LOCK: usize = 0x4D9_DAB0;
const LIST: usize = 0xAB4_4498;
const NONE: u32 = u32::MAX;

/// The game's list of the tables that it searches.
#[repr(C)]
struct Searched {
    room: u32,
    count: u32,
    first: *mut u64,
}

static FRAMES: AtomicU32 = AtomicU32::new(0);

/// Whether the list has a table.
///
/// # Safety
/// The list is the game's, and nobody changes it meanwhile.
unsafe fn has(list: &Searched, table: u64) -> bool {
    // SAFETY: the caller's.
    list.count != 0 && unsafe { std::slice::from_raw_parts(list.first, list.count as usize) }.contains(&table)
}

/// Runs each frame while the player is in the world, on the script thread.
pub fn keep_searched(host: &Host) {
    if FRAMES.fetch_add(1, Ordering::Relaxed) % FRAMES_BETWEEN_CHECKS != 0 {
        return;
    }
    let base = host.title_base();
    type Lock = unsafe extern "win64" fn(usize) -> i64;
    // SAFETY: the title functions at these addresses in 1.0.2.1; `init` lets the mod run in no other build. The list is changed under its own lock.
    unsafe {
        let find: unsafe extern "win64" fn(*mut u64, u32) -> u64 = std::mem::transmute(base + FIND_TABLE);
        let hold: unsafe extern "win64" fn(u64, u32) -> i64 = std::mem::transmute(base + HOLD_TABLE);
        let grow: unsafe extern "win64" fn(u32) -> i64 = std::mem::transmute(base + GROW_LIST);
        let (take, free): (Lock, Lock) = (std::mem::transmute(base + TAKE_LOCK), std::mem::transmute(base + FREE_LOCK));
        let list = (base + LIST) as *mut Searched;
        take(base + LOCK);
        let mut table = 0;
        find(&raw mut table, joaat(TABLE));
        let is_known = table as u32 != 0 && (table >> 32) as u32 != NONE;
        let is_missing = is_known && !has(&*list, table);
        if is_missing {
            hold(table, 0);
        }
        if is_missing && !has(&*list, table) {
            if (*list).count == (*list).room {
                grow((*list).room + (*list).room / 2 + 1);
            }
            *(*list).first.add((*list).count as usize) = table;
            (*list).count += 1;
        }
        free(base + LOCK);
        if is_missing {
            host.log(LogLevel::Info, &format!("texts: {TABLE} is searched now, with {} other tables", (*list).count - 1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_has_the_name_that_the_scripts_ask_for() {
        const OUR_TEXTS: u32 = 0xE133_5BF7;
        assert_eq!(joaat(TABLE), OUR_TEXTS);
    }

    #[test]
    fn a_table_is_found_in_the_list_only_if_it_is_there() {
        let mut tables = [5, 7];
        let list = Searched { room: 2, count: 2, first: tables.as_mut_ptr() };
        let none = Searched { room: 0, count: 0, first: std::ptr::null_mut() };
        // SAFETY: lists of this test.
        unsafe {
            assert!(has(&list, 7) && !has(&list, 6) && !has(&none, 7));
        }
    }
}
