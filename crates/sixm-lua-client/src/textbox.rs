//! SixM v0.5: the on-screen text box (`DisplayOnscreenKeyboard` and its readers) and the player's language.
//!
//! One box at a time. What the player types goes only to the resource that asked: each resource reads its own
//! status and result, which stay until it asks again. A box closes, and its resource reads "cancelled", when the
//! game's pause menu opens, a browser page takes the keyboard, the player leaves the game's window or the script
//! closes it. When its resource stops or the session ends it closes and its text is dropped.
//!
//! The host draws the box and edits the text ([`GameHost::open_text_box`]); this keeps who asked and what came back.

use std::collections::BTreeMap;
use std::rc::Rc;

use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::{script_error as lua_err, ResHandle};

use crate::host::{HostError, TextBoxEnd, TextBoxSpec};
use crate::ClientSide;

/// Longest text a box takes: `DisplayOnscreenKeyboard`'s, and with the longer initial string.
pub const MAX_INPUT: usize = 256;
pub const MAX_LONG_INPUT: usize = 500;
const MAX_TITLE: usize = 100;

/// FiveM's `eOSKStatus`.
const INVALID: i32 = -1;
const PENDING: i32 = 0;
const SUCCESS: i32 = 1;
const CANCELLED: i32 = 2;
const FAILED: i32 = 3;

/// `eKeyboardType` 2: the box shows dots.
const PASSWORD: i64 = 2;

#[derive(Default)]
pub(crate) struct Boxes {
    /// The resource whose box is open, and the most it may hold.
    open: Option<(String, usize)>,
    /// Each resource's last box: status, and the text once accepted.
    last: BTreeMap<String, (i32, Option<String>)>,
    pub(crate) log: Vec<String>,
}

impl Boxes {
    pub(crate) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    fn end(&mut self, status: i32, text: Option<String>) {
        if let Some((res, _)) = self.open.take() {
            self.last.insert(res, (status, text));
        }
    }
}

/// One line of at most `max` UTF-16 units (what Windows' text fields and JavaScript count), whole characters only.
pub(crate) fn one_line(text: &str, max: usize) -> String {
    let mut left = max;
    text.chars()
        .filter(|c| !c.is_control())
        .take_while(|c| {
            let n = c.len_utf16();
            let fits = n <= left;
            left = left.saturating_sub(n);
            fits
        })
        .collect()
}

/// Once a tick, before scripts run: whether the open box ended.
pub(crate) fn tick(side: &ClientSide) {
    if side.boxes.borrow().open.is_none() {
        return;
    }
    let page = side.nui.borrow().focus().has_keyboard();
    let mut host = side.host.borrow_mut();
    let mut b = side.boxes.borrow_mut();
    let end = match host.poll_text_box() {
        Some(end) => end,
        None if page => TextBoxEnd::Cancelled("a page took the keyboard".into()),
        None if host.pause_menu() => TextBoxEnd::Cancelled("the pause menu opened".into()),
        None => return,
    };
    host.close_text_box(page);
    match end {
        TextBoxEnd::Accepted(text) => {
            let max = b.open.as_ref().map_or(0, |(_, max)| *max);
            b.end(SUCCESS, Some(one_line(&text, max)));
        }
        TextBoxEnd::Cancelled(why) => {
            if !why.is_empty() {
                let line = format!("[{}] text box closed: {why}", b.open.as_ref().map_or("", |(r, _)| r));
                b.log.push(line);
            }
            b.end(CANCELLED, None);
        }
    }
}

/// `resource` stopped: its box closes and nothing it typed is kept.
pub(crate) fn cleanup(side: &ClientSide, resource: &str) {
    let mut b = side.boxes.borrow_mut();
    if b.open.as_ref().is_some_and(|(r, _)| r == resource) {
        side.host.borrow_mut().close_text_box(false);
        b.open = None;
    }
    b.last.remove(resource);
}

/// The session started over or ended.
pub(crate) fn reset(side: &ClientSide) {
    let mut b = side.boxes.borrow_mut();
    if b.open.take().is_some() {
        side.host.borrow_mut().close_text_box(false);
    }
    b.last.clear();
}

/// GTA's language number (`GET_CURRENT_LANGUAGE`) for a Windows locale name such as `pt-BR`; 0, American English,
/// for a language the game doesn't have.
pub fn language_number(tag: &str) -> i32 {
    let tag = tag.to_ascii_lowercase().replace('_', "-");
    let mut parts = tag.split('-');
    let language = parts.next().unwrap_or("");
    let rest: Vec<&str> = parts.collect();
    let has = |names: &[&str]| rest.iter().any(|p| names.contains(p));
    match language {
        "fr" => 1,
        "de" => 2,
        "it" => 3,
        // Spain's Spanish for Spain and a bare `es`; every other region gets the Latin American one.
        "es" if rest.is_empty() || has(&["es"]) => 4,
        "es" => 11,
        "pt" => 5,
        "pl" => 6,
        "ru" => 7,
        "ko" => 8,
        // The script when it is named, else the region.
        "zh" if has(&["hant"]) || (!has(&["hans"]) && has(&["tw", "hk", "mo"])) => 9,
        "ja" => 10,
        "zh" => 12,
        _ => 0,
    }
}

pub(crate) fn natives(side: &Rc<ClientSide>, res: &ResHandle, lua: &Lua, n: &Table) -> mlua::Result<()> {
    let w = Rc::downgrade(side);
    let ctx = {
        let res = res.clone();
        move || -> mlua::Result<(Rc<ClientSide>, ResHandle)> {
            res.check()?;
            let side = w.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?;
            Ok((side, res.clone()))
        }
    };

    let c = ctx.clone();
    n.set("textbox_open", lua.create_function(move |_, (kind, title, text, max, long): (Value, String, String, Value, bool)| {
        let (side, res) = c()?;
        let number = |v: &Value| match v {
            Value::Integer(i) => *i,
            Value::Number(x) => *x as i64,
            _ => 0,
        };
        let limit = if long { MAX_LONG_INPUT } else { MAX_INPUT };
        let max = usize::try_from(number(&max)).ok().filter(|m| *m > 0).unwrap_or(limit).min(limit);
        let mut b = side.boxes.borrow_mut();
        let refused = match &b.open {
            // Asking again while the player types (a loop, say) leaves the box as it is.
            Some((owner, _)) if owner == res.name() => return Ok(()),
            Some((owner, _)) => Some(format!("{owner}'s text box is open")),
            None if side.nui.borrow().focus().has_keyboard() => Some("a page has the keyboard".into()),
            None => None,
        };
        let spec = TextBoxSpec { title: one_line(&title, MAX_TITLE), text: one_line(&text, max), max, password: number(&kind) == PASSWORD };
        let opened = match refused {
            Some(why) => Err(HostError::failed(why)),
            None => side.host.borrow_mut().open_text_box(&spec),
        };
        match opened {
            Ok(()) => {
                b.open = Some((res.name().to_string(), max));
                b.last.insert(res.name().to_string(), (PENDING, None));
            }
            Err(e) => {
                b.last.insert(res.name().to_string(), (FAILED, None));
                drop(b);
                res.log(false, format!("DisplayOnscreenKeyboard: {e}"));
            }
        }
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("textbox_status", lua.create_function(move |_, ()| {
        let (side, res) = c()?;
        let status = side.boxes.borrow().last.get(res.name()).map_or(INVALID, |(s, _)| *s);
        Ok(status)
    })?)?;

    let c = ctx.clone();
    n.set("textbox_result", lua.create_function(move |_, ()| {
        let (side, res) = c()?;
        let text = side.boxes.borrow().last.get(res.name()).and_then(|(_, t)| t.clone());
        Ok(text)
    })?)?;

    let c = ctx.clone();
    n.set("textbox_cancel", lua.create_function(move |_, ()| {
        let (side, res) = c()?;
        let mut b = side.boxes.borrow_mut();
        if b.open.as_ref().is_some_and(|(r, _)| r == res.name()) {
            side.host.borrow_mut().close_text_box(false);
            b.end(CANCELLED, None);
        }
        Ok(())
    })?)?;

    let c = ctx;
    n.set("language", lua.create_function(move |_, system: bool| {
        let (side, _) = c()?;
        let host = side.host.borrow();
        Ok(if system { host.system_language() } else { host.language() })
    })?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_languages_become_the_games_numbers() {
        for (tag, n) in [
            ("en-GB", 0), ("fr-CA", 1), ("de-AT", 2), ("it-IT", 3), ("es-ES", 4), ("es", 4), ("es-MX", 11), ("es-419", 11), ("pt-PT", 5), ("pt_BR", 5),
            ("pl", 6), ("ru-RU", 7), ("ko-KR", 8), ("zh-TW", 9), ("zh-Hant-HK", 9), ("zh-Hans-HK", 12), ("ja-JP", 10), ("zh-CN", 12), ("nl-NL", 0), ("", 0),
        ] {
            assert_eq!(language_number(tag), n, "{tag}");
        }
    }

    #[test]
    fn text_is_cut_between_characters() {
        assert_eq!(one_line("a\r\nb\tc", 10), "abc");
        assert_eq!(one_line("añ😀b", 3), "añ", "an emoji counts as two and never splits");
        assert_eq!(one_line("añ😀b", 4), "añ😀");
    }
}
