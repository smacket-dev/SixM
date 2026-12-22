//! SixM distance policy. Callers own their history per receiver and peer.
//! Coordinates are world metres, independent of the camera and map zoom.

/// Default interest radius: a peer comes into focus within this distance.
pub const ENTER_M: f64 = 1000.0;
/// Default exit distance: a peer in focus stays in focus up to here (100 m of hysteresis).
pub const EXIT_M: f64 = 1100.0;

/// SixM v0.2: one world's interest radii. A peer enters focus at `enter_m` or closer and leaves it beyond
/// `exit_m`, so a player moving along the boundary does not flip in and out every tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Interest {
    pub enter_m: f64,
    pub exit_m: f64,
}

impl Default for Interest {
    fn default() -> Self {
        Self { enter_m: ENTER_M, exit_m: EXIT_M }
    }
}

impl Interest {
    pub fn in_focus(&self, was_close: bool, observer: [f64; 3], peer: [f64; 3]) -> bool {
        let radius = if was_close { self.exit_m } else { self.enter_m };
        let [x, y, z] = std::array::from_fn(|i| observer[i] - peer[i]);
        x * x + y * y + z * z <= radius * radius
    }
}

/// The default radii (clients use these on servers that send no stream events).
pub fn in_focus(was_close: bool, observer: [f64; 3], peer: [f64; 3]) -> bool {
    Interest::default().in_focus(was_close, observer, peer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hysteresis_uses_the_exit_radius_only_once_in_focus() {
        let i = Interest { enter_m: 300.0, exit_m: 330.0 };
        let at = |d| [d, 0.0, 0.0];
        assert!(!i.in_focus(false, [0.0; 3], at(310.0)));
        assert!(i.in_focus(false, [0.0; 3], at(300.0)));
        assert!(i.in_focus(true, [0.0; 3], at(330.0)));
        assert!(!i.in_focus(true, [0.0; 3], at(330.5)));
        assert!(in_focus(true, [0.0; 3], at(EXIT_M)) && !in_focus(false, [0.0; 3], at(ENTER_M + 1.0)));
    }
}
