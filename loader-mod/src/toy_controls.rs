//! Flies the radio-controlled helicopter with the number pad, as the older games do: 8 and 5 lean it forward and back, 4 and 6 to the sides,
//! 7 and 9 turn it. The main script (game/toys.scr) keeps the camera from being moved.
//!
//! The keys say how far it leans, and it is held there: by the game's own controls a toy this light swings and goes over. What lifts it, and how
//! fast it flies, stays the game's.

use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use pengvin_mod::Host;

const PLAYER_PED_ID: u64 = 0x6471_F11F_F69D_8A77;
const GET_VEHICLE_PED_IS_USING: u64 = 0xE5D1_5782_9F6B_52FE;
const GET_ENTITY_MODEL: u64 = 0x6DEF_2C9A_2589_560C;
const IS_ENTITY_IN_AIR: u64 = 0xB68D_FF49_7791_C813;
const GET_ENTITY_ROTATION: u64 = 0x3CD3_4B70_1F63_5079;
/// Stops the entity dead: its velocity has to be given back.
const SET_ENTITY_ROTATION: u64 = 0x0121_BBE1_6337_CEB2;
const GET_ENTITY_SPEED_VECTOR: u64 = 0x95BE_623A_0D24_F67E;
const SET_ENTITY_VELOCITY: u64 = 0x9169_2E90_E366_4484;

/// The game's hash of `vcrcheli`.
const TOY_HELICOPTER: u64 = 0x0CD0_AA88_575D_2A73;
/// As Rockstar's scripts give it: x is the pitch, nose up, y the roll, to the right, z the heading, to the left; in radians.
const ROTATION_ORDER: u64 = 2;
const IN_THE_WORLD: u64 = 0;

const NUMPAD_4: u8 = 0x64;
const NUMPAD_5: u8 = 0x65;
const NUMPAD_6: u8 = 0x66;
const NUMPAD_7: u8 = 0x67;
const NUMPAD_8: u8 = 0x68;
const NUMPAD_9: u8 = 0x69;

/// Degrees, and degrees a second.
const MOST_LEAN: f32 = 20.0;
const LEANS_BY: f32 = 60.0;
const MOST_TURN: f32 = 90.0;
/// Degrees a second, gained in a second.
const TURNS_FASTER_BY: f32 = 240.0;
const LONGEST_FRAME: f32 = 0.1;

/// What the keys ask for: -1 to 1 each.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct Wish {
    pitch: f32,
    roll: f32,
    turn: f32,
}

impl Wish {
    fn of(is_down: impl Fn(u8) -> bool) -> Self {
        let between = |more, less| f32::from(u8::from(is_down(more))) - f32::from(u8::from(is_down(less)));
        Self { pitch: between(NUMPAD_5, NUMPAD_8), roll: between(NUMPAD_6, NUMPAD_4), turn: between(NUMPAD_7, NUMPAD_9) }
    }
}

/// How it is held now: degrees, and degrees a second.
#[derive(Clone, Copy, Default)]
struct Flight {
    pitch: f32,
    roll: f32,
    turn: f32,
}

impl Flight {
    fn towards(&mut self, wish: Wish, seconds: f32) {
        let step = |now: f32, goal: f32, most: f32| now + (goal - now).clamp(-most, most);
        self.pitch = step(self.pitch, wish.pitch * MOST_LEAN, LEANS_BY * seconds);
        self.roll = step(self.roll, wish.roll * MOST_LEAN, LEANS_BY * seconds);
        self.turn = step(self.turn, wish.turn * MOST_TURN, TURNS_FASTER_BY * seconds);
    }
}

#[derive(Default)]
struct State {
    flight: Flight,
    ticked_at: Option<Instant>,
}

static STATE: Mutex<State> = Mutex::new(State { flight: Flight { pitch: 0.0, roll: 0.0, turn: 0.0 }, ticked_at: None });

fn vector(x: f32, y: f32, z: f32) -> [u64; 2] {
    [u64::from(x.to_bits()) | u64::from(y.to_bits()) << 32, u64::from(z.to_bits())]
}

/// Each frame, on the script thread.
pub fn tick(host: &Host) {
    let natives = host.natives();
    // SAFETY (all calls): the natives' own signatures; an entity and a vector are 16 bytes each.
    let toy = unsafe {
        natives.call::<2>(PLAYER_PED_ID, &[]).and_then(|ped| natives.call::<2>(GET_VEHICLE_PED_IS_USING, &[ped[0], ped[1], 0])).filter(|toy| toy[0] != 0)
            .filter(|toy| natives.call::<1>(GET_ENTITY_MODEL, toy) == Some([TOY_HELICOPTER]))
    };
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some([lo, hi]) = toy else {
        *state = State::default();
        return;
    };
    let now = Instant::now();
    let seconds = state.ticked_at.replace(now).map_or(0.0, |before| (now - before).as_secs_f32().min(LONGEST_FRAME));
    if unsafe { natives.call::<1>(IS_ENTITY_IN_AIR, &[lo, hi]) }.is_none_or(|[is_in_air]| is_in_air as u32 == 0) {
        state.flight = Flight::default();
        return;
    }
    let input = host.input();
    state.flight.towards(Wish::of(|key| input.is_key_down(key)), seconds);
    let (turned, velocity) = unsafe { (natives.call::<2>(GET_ENTITY_ROTATION, &[lo, hi, ROTATION_ORDER]), natives.call::<2>(GET_ENTITY_SPEED_VECTOR, &[lo, hi, IN_THE_WORLD])) };
    let (Some([_, heading]), Some(velocity)) = (turned, velocity) else { return };
    let flight = state.flight;
    let heading = f32::from_bits(heading as u32) + flight.turn.to_radians() * seconds;
    let [x_y, z] = vector(flight.pitch.to_radians(), flight.roll.to_radians(), heading);
    unsafe {
        natives.call::<0>(SET_ENTITY_ROTATION, &[lo, hi, x_y, z, ROTATION_ORDER, 0]);
        natives.call::<0>(SET_ENTITY_VELOCITY, &[lo, hi, velocity[0], velocity[1]]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A_FRAME: f32 = 1.0 / 60.0;

    fn after(seconds: f32, keys: &[u8]) -> Flight {
        let mut flight = Flight::default();
        for _ in 0..(seconds / A_FRAME) as u32 {
            flight.towards(Wish::of(|key| keys.contains(&key)), A_FRAME);
        }
        flight
    }

    #[test]
    fn each_key_does_what_it_does_in_the_older_games() {
        let wish = |key| Wish::of(|down| down == key);
        assert_eq!(wish(NUMPAD_8).pitch, -1.0, "8 puts the nose down");
        assert_eq!(wish(NUMPAD_5).pitch, 1.0, "5 puts the nose up");
        assert_eq!(wish(NUMPAD_4).roll, -1.0, "4 rolls to the left");
        assert_eq!(wish(NUMPAD_6).roll, 1.0, "6 rolls to the right");
        assert_eq!(wish(NUMPAD_7).turn, 1.0, "7 turns to the left");
        assert_eq!(wish(NUMPAD_9).turn, -1.0, "9 turns to the right");
    }

    #[test]
    fn it_never_leans_further_than_it_may() {
        let held = after(10.0, &[NUMPAD_8, NUMPAD_6]);
        assert_eq!((held.pitch, held.roll), (-MOST_LEAN, MOST_LEAN));
    }

    #[test]
    fn it_is_level_again_once_the_keys_are_let_go() {
        const TIME_TO_LEVEL: f32 = MOST_LEAN / LEANS_BY + 2.0 * A_FRAME;
        let mut flight = after(10.0, &[NUMPAD_8, NUMPAD_7]);
        for _ in 0..(TIME_TO_LEVEL / A_FRAME).ceil() as u32 {
            flight.towards(Wish::default(), A_FRAME);
        }
        assert!(flight.pitch.abs() < 0.001, "it still leans by {} degrees", flight.pitch);
    }
}
