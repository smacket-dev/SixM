//! SixM v0.2 (protocol 13): what the game's `PLAY_ENTITY_SCRIPTED_ANIM` is given for a `TaskPlayAnim`. No game calls here;
//! `game/script_game.rs` makes them.
//!
//! GTA VI has no native of GTA V's `TASK_PLAY_ANIM` shape. Its own scripts pass a ped and a block of settings.
//!
//! Ported from:
//! - ViceHook (https://github.com/0x000NULL/vicehook, commit bcca2d1), `playClip` in `menu/pages/animations.cpp` and
//!   `docs/research/animation-clips.md`: the block for a clip on the whole body, seen playing in the game on build 1.0.2.1.
//!   MIT, Copyright (c) 2026 Ethan Aldrich (notice: crates/sixm-natives/data/LICENSE-MIT.txt).
//! - VI:MP (https://github.com/VI-MP/VI-MP, commit 20f8e41), `pointParams` in `client/gear.h`: which fields are the rate,
//!   the filter and the blend times, and the upper-body filter. GPL-3.0-or-later, Copyright (c) the VI:MP contributors.
//!   They ported it from vimp (gecko-vimp, https://github.com/Geckomacabre/vimp, commit c4a47fe), `point_params` in
//!   `crates/vimp-asi/src/game.rs`. GPL-3.0-or-later, Copyright (c) the vimp contributors.
//!
//! Changed: written in Rust, and filled from FiveM's arguments. NOT verified in game with SixM.
use revived_proto::anim::anim_flags;
use sixm_lua_client::AnimPlay;

/// The hash the game knows a dictionary, clip or filter by.
fn joaat(name: &str) -> u32 {
    sixm_lua_client::hash_key(name.as_bytes()) as u32
}

/// The game reads 0x90 bytes. ViceHook gives it 0x100, zeroed, and so do we.
pub const BLOCK: usize = 0x100;
/// joaat("upperbody_filter"): the clip moves the upper body only, and the legs go on with what they do.
const UPPER_BODY: u32 = 0x35B1_D869;

/// The block, aligned as the game's own.
#[repr(C, align(16))]
pub struct Block(pub [u8; BLOCK]);

impl Block {
    fn put<const N: usize>(&mut self, at: usize, v: [u8; N]) {
        self.0[at..at + N].copy_from_slice(&v);
    }
}

/// FiveM's blend speeds as the seconds this game takes: the usual 8.0 is 1/8 s, which is what ViceHook gives. The sign
/// (scripts write -8.0) means nothing, and 0 is the usual one.
pub fn blend_seconds(speed: f32) -> f32 {
    let speed = speed.abs();
    if !speed.is_finite() || speed == 0.0 {
        return 0.125;
    }
    (1.0 / speed).min(2.0)
}

/// The settings of one clip.
///
/// Of FiveM's flags, loop (1) and upper body (16) are known here. The others have no known counterpart: a clip that is
/// to hold its last frame ends instead.
pub fn block(a: &AnimPlay) -> Block {
    let upper = a.flags & anim_flags::UPPERBODY != 0;
    let looped = a.flags & anim_flags::LOOP != 0;
    // Scripts give 0 for "as made", and a rate of 0 would hold the first frame.
    let rate = if a.rate.is_finite() && a.rate > 0.0 { a.rate } else { 1.0 };
    let mut b = Block([0; BLOCK]);
    b.put(0x08, joaat(&a.dict).to_le_bytes());
    b.put(0x0C, joaat(&a.name).to_le_bytes());
    b.put(0x14, rate.to_le_bytes());
    b.put(0x18, 1.0f32.to_le_bytes()); // weight
    b.put(0x1C, if upper { UPPER_BODY } else { 0 }.to_le_bytes());
    b.put(0x20, blend_seconds(a.blend_in).to_le_bytes());
    b.put(0x24, blend_seconds(a.blend_out).to_le_bytes());
    // Milliseconds, -1 the clip's own length. With 0 the clip never starts (measured for ViceHook).
    b.put(0x28, if a.duration_ms > 0 { a.duration_ms } else { -1 }.to_le_bytes());
    b.put(0x38, u64::from(looped).to_le_bytes());
    b.put(0x40, 1u64.to_le_bytes());
    b.put(0x48, 0x8000u64.to_le_bytes());
    b.put(0x50, (-1.0f32).to_le_bytes());
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn play(flags: u32) -> AnimPlay {
        AnimPlay { dict: "gameplay@ai_getup@player@enter@to_skydive".into(), name: "From_Back_01".into(), blend_in: 8.0, blend_out: -8.0, duration_ms: -1, flags, rate: 0.0 }
    }
    fn u32_at(b: &Block, at: usize) -> u32 {
        u32::from_le_bytes(b.0[at..at + 4].try_into().unwrap())
    }
    fn f32_at(b: &Block, at: usize) -> f32 {
        f32::from_bits(u32_at(b, at))
    }

    #[test]
    fn the_usual_arguments_make_the_block_vicehook_played() {
        // The example of docs/research/animation-clips.md, byte for byte.
        let mut want = [0u8; BLOCK];
        for (at, v) in [(0x08, 0x6F87_1F9Au32), (0x0C, 0x1364_361A), (0x14, 1.0f32.to_bits()), (0x18, 1.0f32.to_bits()), (0x20, 0.125f32.to_bits()), (0x24, 0.125f32.to_bits()), (0x28, u32::MAX), (0x40, 1), (0x48, 0x8000), (0x50, (-1.0f32).to_bits())] {
            want[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        assert_eq!(block(&play(0)).0, want);
        want[0x38] = 1;
        assert_eq!(block(&play(anim_flags::LOOP)).0, want, "looped");
    }

    #[test]
    fn upper_body_clips_take_the_filter() {
        assert_eq!(joaat("upperbody_filter"), UPPER_BODY);
        let b = block(&play(anim_flags::UPPERBODY | anim_flags::LOOP | anim_flags::ENABLE_PLAYER_CONTROL));
        assert_eq!((u32_at(&b, 0x1C), u32_at(&b, 0x38)), (UPPER_BODY, 1), "bits the game isn't known to take stay out");
    }

    #[test]
    fn times_and_rates_the_game_cannot_take_are_never_passed() {
        let b = block(&AnimPlay { duration_ms: 0, blend_in: 0.0, blend_out: f32::NAN, rate: f32::INFINITY, ..play(0) });
        assert_eq!((u32_at(&b, 0x28), f32_at(&b, 0x20), f32_at(&b, 0x24), f32_at(&b, 0x14)), (u32::MAX, 0.125, 0.125, 1.0));
        let b = block(&AnimPlay { duration_ms: 3000, blend_in: 1000.0, blend_out: 0.01, rate: 0.5, ..play(0) });
        assert_eq!((u32_at(&b, 0x28), f32_at(&b, 0x20), f32_at(&b, 0x24), f32_at(&b, 0x14)), (3000, 0.001, 2.0, 0.5));
    }
}
