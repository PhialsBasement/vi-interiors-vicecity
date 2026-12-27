//! Gives the map icons of a pack's own. The file `blips.json` in the mod's folder, made by vi-vicecity's build_blips.py, names them and the
//! texture dictionary that has their pictures.
//!
//! The game keeps its icons in one table by the hash of their name, and has one lookup for it (sub_141CC3750). Where that finds nothing, it
//! gets ours: a copy of the game's icon `blip_mission_bg`, which has nothing behind it, with another picture. The game paints an icon in the
//! colour of its blip; ours keep their own colours.

use std::path::Path;
use std::sync::OnceLock;

use pengvin_mod::LogLevel;
use pengvin_mod::hooks::Regs;
use serde::Deserialize;

use crate::{HOST, interior, is_added};
use crate::story::joaat;

/// The lookup: a hash to an icon, or 0. It keeps its argument in ecx.
pub const FIND: usize = 0x1CC_3750;
/// `push rsi; movzx edx, word ptr [the count]`.
pub const FIND_BYTES: [u8; 8] = [0x56, 0x0F, 0xB7, 0x15, 0x78, 0x72, 0xCD, 0x07];
/// Puts an icon's picture in a blip (sub_142A4A5E0). Its fourth argument is the icon; its eighth, a byte, says that the picture keeps its colours
/// and only fades with the blip.
pub const ADD_PICTURE: usize = 0x2A4_A5E0;
/// `push r15; push r14; push r13`.
pub const ADD_PICTURE_BYTES: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
const KEEPS_COLOURS: u64 = 0x40;                 // where on the stack at the start of the function
const TABLE: usize = 0x999_A9C8;
const TABLE_COUNT: usize = 0x999_A9D0;

const FILE: &str = "blips.json";
const MOST_ICONS: usize = 512;
const PATTERN: &str = "blip_mission_bg";
/// The 64-bit name of the game's own dictionary, `blips`.
const STOCK_DICTIONARY: u64 = 0x6D1C_C0F2_D547_99BB;

/// Fields of an icon, in 8 bytes: its dictionary; and in 4 bytes: its texture, and the icon behind it.
const DICTIONARY: usize = 0x08 / 8;
const TEXTURE: usize = 0x40 / 4;
const BEHIND: usize = 0x54 / 4;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    /// The pack with the pictures.
    pack: String,
    /// The 64-bit name of their dictionary, in hexadecimal.
    dictionary: String,
    /// An icon's name is that of its texture.
    icons: Vec<String>,
}

struct Wanted {
    pack: String,
    dictionary: u64,
    /// Sorted.
    hashes: Vec<u32>,
}

/// An icon as the game has it.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Icon([u64; 0x70 / 8]);

#[repr(C)]
struct Row {
    hash: u32,
    icon: usize,
}

static WANTED: OnceLock<Wanted> = OnceLock::new();
/// Made at the first question for one, in the order of the hashes; None if the game's pattern is not as expected.
static OURS: OnceLock<Option<Vec<Icon>>> = OnceLock::new();

fn checked(file: File) -> Result<Wanted, String> {
    interior::check_pack_name(&file.pack)?;
    let dictionary = u64::from_str_radix(&file.dictionary, 16).map_err(|error| format!("dictionary: {error}"))?;
    let mut hashes: Vec<u32> = file.icons.iter().map(|name| joaat(name)).collect();
    hashes.sort_unstable();
    hashes.dedup();
    if hashes.is_empty() || hashes.len() > MOST_ICONS || hashes.len() != file.icons.len() {
        return Err(format!("{} icons, {} of them different; at most {MOST_ICONS}", file.icons.len(), hashes.len()));
    }
    Ok(Wanted { pack: file.pack, dictionary, hashes })
}

/// Keeps the mod's file of the icons, if there is one.
pub fn read(mod_dir: &str) -> Result<(), String> {
    let path = Path::new(mod_dir).join(FILE);
    if !path.exists() {
        return Ok(());
    }
    let wanted = interior::read_text(&path)
        .and_then(|text| serde_json::from_str(&text).map_err(|error| error.to_string()))
        .and_then(checked)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    let _ = WANTED.set(wanted);
    Ok(())
}

pub fn is_wanted() -> bool {
    WANTED.get().is_some()
}

impl Icon {
    fn word(&self, at: usize) -> u32 {
        (self.0[at / 2] >> (32 * (at % 2))) as u32
    }

    fn with_picture(mut self, dictionary: u64, texture: u32) -> Self {
        let shift = 32 * (TEXTURE % 2);
        self.0[DICTIONARY] = dictionary;
        self.0[TEXTURE / 2] = self.0[TEXTURE / 2] & !(0xFFFF_FFFF << shift) | u64::from(texture) << shift;
        self
    }

    fn is_the_pattern(&self) -> bool {
        self.0[DICTIONARY] == STOCK_DICTIONARY && self.word(TEXTURE) == joaat(PATTERN) && self.word(BEHIND) == 0
    }
}

/// The game's pattern, once it has its icons.
unsafe fn pattern(base: usize) -> Option<Icon> {
    // SAFETY: the game's table and its count, as the hooked function reads them.
    unsafe {
        let (first, count) = (*((base + TABLE) as *const usize), *((base + TABLE_COUNT) as *const u16));
        if first == 0 {
            return None;
        }
        let rows = std::slice::from_raw_parts(first as *const Row, usize::from(count));
        let row = rows.binary_search_by_key(&joaat(PATTERN), |row| row.hash).ok()?;
        (rows[row].icon != 0).then(|| *(rows[row].icon as *const Icon))
    }
}

/// Runs after the lookup, on any thread.
pub unsafe extern "C" fn find_ours(_user: usize, regs: *mut Regs) {
    // SAFETY: the hook passes the registers as the function left them, and takes them back.
    let regs = unsafe { &mut *regs };
    if regs.rax != 0 {
        return;
    }
    let (Some(host), Some(wanted)) = (HOST.get(), WANTED.get()) else { return };
    let Ok(index) = wanted.hashes.binary_search(&(regs.rcx as u32)) else { return };
    if OURS.get().is_none() {
        // SAFETY: the game reads its table on this thread at this moment too.
        let Some(pattern) = (unsafe { pattern(host.title_base()) }) else { return };
        OURS.get_or_init(|| {
            let is_good = pattern.is_the_pattern() && is_added(&wanted.pack);
            let result = if is_good { "the pack's icons are on the map" } else { "the game's icons are not as expected, or the pack is not there" };
            host.log(if is_good { LogLevel::Info } else { LogLevel::Warn }, &format!("blips: {result}"));
            is_good.then(|| wanted.hashes.iter().map(|&hash| pattern.with_picture(wanted.dictionary, hash)).collect())
        });
    }
    if let Some(Some(icons)) = OURS.get() {
        regs.rax = &raw const icons[index] as u64;
    }
}

/// Whether an address is that of one of the icons.
fn is_among(icons: &[Icon], address: u64) -> bool {
    icons.as_ptr_range().contains(&(address as *const Icon))
}

/// Runs before a picture is put in a blip.
pub unsafe extern "C" fn keep_colours(_user: usize, regs: *mut Regs) {
    let Some(Some(icons)) = OURS.get() else { return };
    // SAFETY: the hook passes the registers of the call.
    let regs = unsafe { &*regs };
    if is_among(icons, regs.r9) {
        // SAFETY: the eighth argument, which the caller put on the stack.
        unsafe { *((regs.rsp + KEEPS_COLOURS) as *mut u8) = 1 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAWYER: &str = "vc_radar_lawyer";

    fn file(icons: &[&str]) -> File {
        File { pack: "vicecity_map".into(), dictionary: "8d9b4af1d7a13bc2".into(), icons: icons.iter().map(|&name| name.into()).collect() }
    }

    #[test]
    fn names_are_hashed_as_the_game_does() {
        const STOCK_HASH: u32 = 0xF888_671C;
        assert_eq!(joaat(PATTERN), STOCK_HASH);
    }

    #[test]
    fn an_icon_of_ours_differs_from_the_pattern_in_its_picture_only() {
        let mut stock = Icon([0x1111_1111_2222_2222; 14]);
        stock.0[BEHIND / 2] = 0;
        let stock = stock.with_picture(STOCK_DICTIONARY, joaat(PATTERN));
        assert!(stock.is_the_pattern());
        let ours = stock.with_picture(1, joaat(LAWYER));
        assert_eq!((ours.0[DICTIONARY], ours.word(TEXTURE)), (1, joaat(LAWYER)));
        assert_eq!(ours.with_picture(STOCK_DICTIONARY, joaat(PATTERN)).0, stock.0);
    }

    #[test]
    fn only_our_icons_keep_their_colours() {
        let ours = [Icon([0; 14]); 2];
        let stock = Icon([0; 14]);
        assert!(is_among(&ours, &raw const ours[1] as u64));
        assert!(!is_among(&ours, &raw const stock as u64));
    }

    #[test]
    fn the_same_icon_twice_is_refused() {
        assert!(checked(file(&[LAWYER])).is_ok());
        assert!(checked(file(&[LAWYER, LAWYER])).is_err());
        assert!(checked(file(&[])).is_err());
    }
}
