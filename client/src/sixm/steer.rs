//! SixM v0.2: what the game side does with its copy of a network entity another player owns: leave it, push it along,
//! or put it there (`game::net_game` carries it out). Plain arithmetic, tested on every platform.
//!
//! Vehicles are pushed rather than placed, as other players' own cars are (`game::dedicated`, `drive_car`): a car put
//! somewhere every frame throws its occupants about and shoves whoever stands beside it.

use std::time::Duration;

use sixm_lua_client::Motion;

/// The list of moving entities may be this old (the scripts' tick is late) before an entity just stops where it was
/// heading, and this old before the game takes its entities back.
const AHEAD_S: f32 = 0.25;
pub const FOLLOW_AGE: Duration = Duration::from_secs(2);
/// Further off than this, a vehicle is put there.
pub const WARP_M: f32 = 20.0;
/// A standing vehicle this close (m, degrees) to its place rests there.
const REST_M: f32 = 0.25;
const REST_DEG: f32 = 7.0;
/// A standing vehicle that can't get closer (something stands in the way) is put there from this far off, else left.
const BLOCKED_M: f32 = 3.0;
/// A standing vehicle leaning or lying otherwise than its owner's by this much (degrees) is put there.
const TIPPED_DEG: f32 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Steer {
    /// It is where it belongs: the game's own physics has it.
    Rest,
    /// Put it there, at the owner's speed.
    Place,
    /// Speed (m/s) and turn rate (rad/s, world axes) that bring it there.
    Push { vel: [f32; 3], spin: [f32; 3] },
}

/// Where `m` is `age` after it was worked out.
pub fn ahead(m: &Motion, age: Duration) -> Motion {
    let t = age.as_secs_f32().min(AHEAD_S);
    Motion { pos: std::array::from_fn(|i| m.pos[i] + f64::from(m.vel[i] * t)), ..*m }
}

fn len(v: [f32; 3]) -> f32 {
    v.iter().map(|c| c * c).sum::<f32>().sqrt()
}

/// The shortest turn from `a` to `b` as a world-axis rotation vector (radians).
pub fn turn(a: [f32; 4], b: [f32; 4]) -> [f32; 3] {
    // b * conjugate(a)
    let (ax, ay, az, aw) = (-a[0], -a[1], -a[2], a[3]);
    let [bx, by, bz, bw] = b;
    let mut q = [
        bw * ax + bx * aw + by * az - bz * ay,
        bw * ay - bx * az + by * aw + bz * ax,
        bw * az + bx * ay - by * ax + bz * aw,
        bw * aw - bx * ax - by * ay - bz * az,
    ];
    if q[3] < 0.0 {
        q = q.map(|c| -c);
    }
    let s = len([q[0], q[1], q[2]]);
    if !s.is_finite() || s < 1e-6 {
        return [0.0; 3];
    }
    let angle = 2.0 * s.atan2(q[3]);
    [q[0] / s * angle, q[1] / s * angle, q[2] / s * angle]
}

/// The world's up axis as the entity has it.
fn up(q: [f32; 4]) -> [f32; 3] {
    let [x, y, z, w] = q;
    [2.0 * (x * z + w * y), 2.0 * (y * z - w * x), 1.0 - 2.0 * (x * x + y * y)]
}

/// Degrees between the up axes: how much more one leans than the other.
fn lean(a: [f32; 4], b: [f32; 4]) -> f32 {
    let (a, b) = (up(a), up(b));
    (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).clamp(-1.0, 1.0).acos().to_degrees()
}

/// A vehicle at `now` whose owner has it at `to`. `flies`: nothing holds it level but its owner, so its pitch and roll
/// are turned too. `blocked`: it has stood off its place for a while without getting closer.
pub fn vehicle(now: &Motion, to: &Motion, flies: bool, blocked: bool) -> Steer {
    let off: [f32; 3] = std::array::from_fn(|i| (to.pos[i] - now.pos[i]) as f32);
    let (err, speed) = (len(off), len(to.vel));
    if !err.is_finite() || err > WARP_M {
        return Steer::Place;
    }
    let t = turn(now.rot, to.rot);
    let standing = speed < 0.3;
    if standing && !flies {
        if lean(now.rot, to.rot) > TIPPED_DEG {
            return Steer::Place;
        }
        if err <= REST_M && t[2].abs().to_degrees() <= REST_DEG {
            return Steer::Rest;
        }
        if blocked {
            return if err > BLOCKED_M { Steer::Place } else { Steer::Rest };
        }
    }
    let mut vel = [to.vel[0] + off[0] * 2.0, to.vel[1] + off[1] * 2.0, to.vel[2] + if flies { off[2] * 2.0 } else { off[2].clamp(-2.0, 2.0) }];
    let push = vel[0].hypot(vel[1]);
    if standing && push > 2.0 {
        // It creeps to its place, never a shove.
        (vel[0], vel[1]) = (vel[0] * 2.0 / push, vel[1] * 2.0 / push);
    }
    let spin = t.map(|c| (c * 4.0).clamp(-4.0, 4.0));
    Steer::Push { vel, spin: if flies { spin } else { [0.0, 0.0, spin[2]] } }
}

/// Whether a prop at `now` has to be put at `to`.
pub fn prop_moves(now: &Motion, to: &Motion) -> bool {
    let d: [f32; 3] = std::array::from_fn(|i| (to.pos[i] - now.pos[i]) as f32);
    len(d) > 0.02 || len(turn(now.rot, to.rot)).to_degrees() > 1.0
}

/// A rotation as `SET_ENTITY_ROTATION` takes it with order 2: pitch, roll, yaw (degrees; roll, then pitch, then yaw).
pub fn degrees(q: [f32; 4]) -> [f32; 3] {
    let [x, y, z, w] = q;
    let forward = [2.0 * (x * y - w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + w * x)];
    let (right_z, up_z) = (2.0 * (x * z - w * y), 1.0 - 2.0 * (x * x + y * y));
    let pitch = forward[2].clamp(-1.0, 1.0).asin();
    if forward[2].abs() > 0.9999 {
        // Straight up or down: roll and yaw are one turn.
        return [pitch.to_degrees(), 0.0, (2.0 * (x * y + w * z)).atan2(1.0 - 2.0 * (y * y + z * z)).to_degrees()];
    }
    [pitch.to_degrees(), (-right_z).atan2(up_z).to_degrees(), (-forward[0]).atan2(forward[1]).to_degrees()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
        [
            a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
            a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
            a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
            a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
        ]
    }

    fn axis(i: usize, deg: f32) -> [f32; 4] {
        let h = deg.to_radians() / 2.0;
        let mut q = [0.0, 0.0, 0.0, h.cos()];
        q[i] = h.sin();
        q
    }

    fn at(x: f64, deg: f64, v: f32) -> Motion {
        Motion { vel: [v, 0.0, 0.0], ..Motion::still([x, 0.0, 0.0], deg) }
    }

    #[test]
    fn a_rotation_comes_back_out_of_its_degrees() {
        for want in [[0.0, 0.0, 90.0], [20.0, 0.0, -150.0], [-35.0, 60.0, 10.0], [5.0, -170.0, 45.0]] {
            let q = mul(axis(2, want[2]), mul(axis(0, want[0]), axis(1, want[1])));
            let got = degrees(q);
            assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.05), "{got:?} for {want:?}");
        }
    }

    #[test]
    fn the_shortest_turn_goes_the_right_way_round() {
        let t = turn(Motion::still([0.0; 3], 350.0).rot, Motion::still([0.0; 3], 10.0).rot);
        assert!((t[2].to_degrees() - 20.0).abs() < 0.01 && t[0].abs() < 1e-4, "{t:?}");
        let t = turn(Motion::still([0.0; 3], 10.0).rot, Motion::still([0.0; 3], 350.0).rot);
        assert!((t[2].to_degrees() + 20.0).abs() < 0.01, "{t:?}");
    }

    #[test]
    fn a_vehicle_is_left_pushed_or_placed() {
        assert_eq!(vehicle(&at(0.1, 2.0, 0.0), &at(0.0, 0.0, 0.0), false, false), Steer::Rest);
        assert_eq!(vehicle(&at(0.0, 0.0, 0.0), &at(30.0, 0.0, 10.0), false, false), Steer::Place, "far off");
        // Behind a moving one: its owner's speed and some more.
        let Steer::Push { vel, spin } = vehicle(&at(0.0, 0.0, 9.0), &at(1.0, 10.0, 10.0), false, false) else { panic!() };
        assert!((vel[0] - 12.0).abs() < 1e-4 && spin[2] > 0.5, "{vel:?} {spin:?}");
        // Standing 2 m off: a gentle push, and none against something in its way.
        let Steer::Push { vel, .. } = vehicle(&at(0.0, 0.0, 0.0), &at(2.0, 0.0, 0.0), false, false) else { panic!() };
        assert!(vel[0] <= 2.0);
        assert_eq!(vehicle(&at(0.0, 0.0, 0.0), &at(2.0, 0.0, 0.0), false, true), Steer::Rest);
        assert_eq!(vehicle(&at(0.0, 0.0, 0.0), &at(4.0, 0.0, 0.0), false, true), Steer::Place);
        // On its roof at its owner's.
        let roof = Motion { rot: axis(1, 180.0), ..at(0.0, 0.0, 0.0) };
        assert_eq!(vehicle(&at(0.0, 0.0, 0.0), &roof, false, false), Steer::Place);
        // A climbing plane pitches up.
        let climbing = Motion { rot: axis(0, 20.0), ..at(0.0, 0.0, 40.0) };
        let Steer::Push { spin, .. } = vehicle(&at(0.0, 0.0, 40.0), &climbing, true, false) else { panic!() };
        assert!(spin[0] > 1.0, "{spin:?}");
    }

    #[test]
    fn a_late_list_carries_on_a_little() {
        let m = at(0.0, 0.0, 10.0);
        assert!((ahead(&m, Duration::from_millis(100)).pos[0] - 1.0).abs() < 1e-5);
        assert!((ahead(&m, Duration::from_secs(5)).pos[0] - 2.5).abs() < 1e-5);
    }
}
