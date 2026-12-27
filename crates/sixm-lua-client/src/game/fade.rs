//! `DoScreenFadeOut` and `DoScreenFadeIn`: the screen to black and back. No native of GTA VI is known for it, so SixM
//! draws the black itself, over the game and whatever scripts draw, and under pages and the chat. There is one fade
//! for every resource, as in FiveM. The screen comes back when the resource that darkened it stops.

use std::rc::Rc;

use sixm_lua_core::mlua::{self, Lua, Table};

use super::Ctx;
use crate::host::{Anchor, Draw, Feature, HostError};

#[derive(Debug, Default)]
pub(crate) struct Fade {
    /// The resource that asked for black; `None`: the screen is on its way back, or is.
    owner: Option<String>,
    from: f32,
    start: u64,
    ms: u64,
    now: u64,
}

impl Fade {
    fn target(&self) -> f32 {
        if self.owner.is_some() { 1.0 } else { 0.0 }
    }

    /// How black the screen is, 0..1.
    pub(crate) fn level(&self) -> f32 {
        let gone = self.now.saturating_sub(self.start);
        if gone >= self.ms {
            return self.target();
        }
        self.from + (self.target() - self.from) * (gone as f32 / self.ms as f32)
    }

    fn done(&self) -> bool {
        self.now.saturating_sub(self.start) >= self.ms
    }

    fn to(&mut self, owner: Option<String>, ms: u64) {
        let from = self.level();
        let same = owner.is_some() == self.owner.is_some();
        self.owner = owner;
        if same {
            return; // already there, or on its way
        }
        *self = Self { owner: self.owner.take(), from, start: self.now, ms, now: self.now };
    }

    pub(crate) fn forget(&mut self, resource: &str) {
        if self.owner.as_deref() == Some(resource) {
            self.to(None, 0);
        }
    }

    pub(crate) fn tick(&mut self, now: u64) {
        self.now = now;
    }

    pub(crate) fn draw(&self) -> Option<Draw> {
        let a = (self.level() * 255.0).round() as u8;
        (a > 0).then_some(Draw::Rect { at: Anchor::Screen([0.5, 0.5]), size: [1.0, 1.0], rgba: [0, 0, 0, a] })
    }
}

pub(super) fn install(lua: &Lua, n: &Table, cx: &Rc<Ctx>) -> mlua::Result<()> {
    let c = cx.clone();
    n.set("fade", lua.create_function(move |_, (out, ms): (bool, Option<f64>)| {
        let side = c.get()?;
        if out {
            if let Err(why) = side.host.borrow().feature(Feature::Draw) {
                c.note("DoScreenFadeOut", &HostError::Unsupported(why));
            }
        }
        // As a script counts it; a minute is more than any fade needs.
        let ms = ms.unwrap_or(0.0).clamp(0.0, 60_000.0) as u64;
        side.fade.borrow_mut().to(out.then(|| c.res.name().to_string()), ms);
        Ok(())
    })?)?;
    // (black or on the way to it, and there)
    let c = cx.clone();
    n.set("fade_state", lua.create_function(move |_, ()| {
        let side = c.get()?;
        let f = side.fade.borrow();
        Ok((f.owner.is_some(), f.done()))
    })?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fade_turned_round_goes_back_from_where_it_was() {
        let mut f = Fade::default();
        f.tick(1000);
        assert!(f.done() && f.draw().is_none());
        f.to(Some("a".into()), 400);
        f.tick(1200);
        assert!((f.level() - 0.5).abs() < 1e-6 && !f.done());
        f.to(Some("b".into()), 400); // b's now, and no slower for it
        f.forget("a");
        f.to(None, 100);
        f.tick(1250);
        assert!((f.level() - 0.25).abs() < 1e-6);
        f.tick(1300);
        assert!(f.done() && f.level() == 0.0);
        f.to(Some("b".into()), 0);
        assert!(f.level() == 1.0);
        f.forget("b");
        assert!(f.level() == 0.0 && f.done());
    }
}
