//! SixM v0.6: the chat on screen while playing: the newest lines under the HUD line, each for [`SHOW`], and all that are
//! kept while the player types.
use super::Rect;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a line stays on screen after it came.
pub const SHOW: Duration = Duration::from_secs(12);
/// Most lines kept.
pub const KEPT: usize = 8;
/// Longest line shown, in characters: an error a script sends to the chat doesn't cover the screen.
const LONGEST: usize = 300;

static FEED: Mutex<Feed> = Mutex::new(Feed(VecDeque::new()));

struct Feed(VecDeque<(Instant, String)>);

impl Feed {
    fn push(&mut self, now: Instant, text: &str) {
        let line: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(LONGEST).collect();
        if line.trim().is_empty() {
            return;
        }
        self.0.push_back((now, line));
        while self.0.len() > KEPT {
            self.0.pop_front();
        }
    }

    fn shown(&self, now: Instant, typing: bool) -> Vec<String> {
        self.0.iter().filter(|(at, _)| typing || now.saturating_duration_since(*at) < SHOW).map(|(_, l)| l.clone()).collect()
    }
}

pub fn push(text: &str) {
    if let Ok(mut f) = FEED.lock() {
        f.push(Instant::now(), text);
    }
}

/// Empties the chat (FiveM's `chat:clear`).
pub fn clear() {
    if let Ok(mut f) = FEED.lock() {
        f.0.clear();
    }
}

/// The lines to show now, oldest first.
pub fn shown() -> Vec<String> {
    FEED.lock().map(|f| f.shown(Instant::now(), super::text_box::open())).unwrap_or_default()
}

/// Where the lines go in the game's picture, from the top down, and their text height.
pub fn layout(pic: Rect) -> (Rect, f32) {
    let px = (pic.h * 0.021).clamp(14.0, 40.0);
    (Rect { x: pic.x + 12.0, y: pic.y + pic.h * 0.05, w: pic.w * 0.36, h: pic.h * 0.4 }, px)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_go_after_a_while_and_come_back_while_typing() {
        let mut f = Feed(VecDeque::new());
        let t = Instant::now();
        f.push(t, "first");
        f.push(t + Duration::from_secs(8), "second\nline");
        f.push(t, " \n");
        assert_eq!(f.shown(t + Duration::from_secs(9), false), ["first", "second line"]);
        assert_eq!(f.shown(t + Duration::from_secs(13), false), ["second line"]);
        assert_eq!(f.shown(t + Duration::from_secs(60), false), Vec::<String>::new());
        assert_eq!(f.shown(t + Duration::from_secs(60), true), ["first", "second line"]);
    }

    #[test]
    fn keeps_the_newest_and_cuts_long_ones() {
        let mut f = Feed(VecDeque::new());
        let t = Instant::now();
        (0..20).for_each(|i| f.push(t, &format!("{i}")));
        assert_eq!(f.shown(t, false).first().map(String::as_str), Some("12"));
        assert_eq!(f.0.len(), KEPT);
        f.push(t, &"é".repeat(5000));
        assert_eq!(f.shown(t, false).last().unwrap().chars().count(), LONGEST);
    }

    #[test]
    fn stays_inside_the_picture() {
        for (w, h) in [(1280.0, 720.0), (3440.0, 1440.0), (640.0, 360.0)] {
            let pic = super::super::picture(w, h);
            let (at, px) = layout(pic);
            assert!(at.x >= pic.x && at.x + at.w <= pic.x + pic.w / 2.0 && at.y > pic.y + 8.0 && at.y + at.h < pic.y + pic.h && px >= 14.0);
        }
    }
}
