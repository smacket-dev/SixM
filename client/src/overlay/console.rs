//! SixM v0.4: the player's console window (docs/sixm/player-console.md): what [`Screen`] holds, a line to type into, and
//! a search field.
//!
//! This file is the layout and which lines show where ([`View`]), plain code tested on any OS. The window itself is
//! `console_win.rs`. It is the foreground window while it is up, so the game gets no key presses.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use super::Rect;
use crate::sixm::console::{Line, Screen};

#[cfg(windows)]
#[path = "console_win.rs"]
mod win;

static OPEN: AtomicBool = AtomicBool::new(false);
/// The window couldn't be kept out of screen captures (Windows before 10 2004): a server's screenshot must wait.
static CAPTURABLE: AtomicBool = AtomicBool::new(false);

/// Whether the console is up.
pub fn open() -> bool {
    OPEN.load(Relaxed)
}

/// Whether a picture of the screen would show the console now.
pub fn would_be_captured() -> bool {
    open() && CAPTURABLE.load(Relaxed)
}

/// Opens the console over the game.
pub fn show(screen: Screen) -> Result<(), String> {
    if super::text_box::open() {
        return Err("a text box is open".into());
    }
    if OPEN.swap(true, Relaxed) {
        return Ok(());
    }
    #[cfg(windows)]
    let r = win::start(screen);
    #[cfg(not(windows))]
    let r = {
        let _ = screen;
        Err("the console window needs Windows".to_string())
    };
    if r.is_err() {
        OPEN.store(false, Relaxed);
    }
    r
}

/// Where the parts go, in client pixels of the game's window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub panel: Rect,
    pub mark: Rect,
    pub title: Rect,
    /// The search field and the box around it.
    pub search: Rect,
    pub search_edit: Rect,
    pub output: Rect,
    /// The line to type into: its box, the `>` and the field.
    pub input: Rect,
    pub prompt: Rect,
    pub edit: Rect,
    pub hint: Rect,
    pub count: Rect,
    pub title_px: f32,
    pub text_px: f32,
    pub small_px: f32,
}

pub fn layout(pic: Rect) -> Layout {
    let s = (pic.h / 1080.0).clamp(0.6, 4.0);
    let (w, h) = ((pic.w * 0.9).round(), (pic.h * 0.62).round());
    let panel = Rect { x: (pic.x + (pic.w - w) / 2.0).round(), y: (pic.y + pic.h * 0.03).round(), w, h };
    let pad = 16.0 * s;
    let (x, inner) = (panel.x + pad, w - 2.0 * pad);
    let head = Rect { x, y: panel.y + 12.0 * s, w: inner, h: 34.0 * s };
    let mark = Rect { w: 30.0 * s, h: 30.0 * s, y: head.y + 2.0 * s, ..head };
    let search_w = (320.0 * s).min(inner * 0.45);
    let search = Rect { x: x + inner - search_w, w: search_w, ..head };
    let title = Rect { x: mark.x + mark.w + 10.0 * s, w: (search.x - mark.x - mark.w - 20.0 * s).max(1.0), ..head };
    let foot = Rect { x, y: panel.y + h - 30.0 * s, w: inner, h: 22.0 * s };
    let input = Rect { x, y: foot.y - 44.0 * s, w: inner, h: 38.0 * s };
    let output = Rect { x, y: head.y + head.h + 10.0 * s, w: inner, h: input.y - 8.0 * s - (head.y + head.h + 10.0 * s) };
    let field = |b: Rect, left: f32| Rect { x: b.x + left, y: b.y + (b.h - 23.0 * s) / 2.0, w: b.w - left - 8.0 * s, h: 23.0 * s };
    Layout {
        panel,
        mark,
        title,
        search,
        search_edit: field(search, 10.0 * s),
        output,
        input,
        prompt: Rect { x: input.x + 10.0 * s, w: 16.0 * s, ..input },
        edit: field(input, 28.0 * s),
        hint: Rect { w: inner * 0.72, ..foot },
        count: Rect { x: x + inner * 0.72, w: inner * 0.28, ..foot },
        title_px: 22.0 * s,
        text_px: 17.0 * s,
        small_px: 15.0 * s,
    }
}

/// Part of a line, as wide as the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    /// Which of the view's lines, and the part of its text.
    pub line: usize,
    pub from: usize,
    pub to: usize,
}

/// How many cells of a fixed-width font a character takes.
fn cells(c: char) -> usize {
    let wide = matches!(c as u32, 0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x1F300..=0x1FAFF | 0x20000..=0x3FFFD);
    1 + usize::from(wide)
}

/// Breaks `text` into rows of at most `cols` cells, at a space where one is near the end.
fn wrap(text: &str, cols: usize, mut row: impl FnMut(usize, usize)) {
    let cols = cols.max(8);
    let (mut from, mut used, mut space) = (0, 0, None);
    for (i, c) in text.char_indices() {
        let n = cells(c);
        if used + n > cols {
            // A long word without a space in the last third is cut.
            let at = space.filter(|(_, u)| *u * 3 > cols * 2).map_or(i, |(at, _)| at);
            row(from, at);
            from = at;
            used = text[at..i].chars().map(cells).sum();
            space = None;
        }
        used += n;
        if c == ' ' {
            space = Some((i + 1, used));
        }
    }
    row(from, text.len());
}

/// Which lines and rows the window shows.
#[derive(Default)]
pub struct View {
    /// Number of the oldest line the console holds, and its lines.
    first: u64,
    lines: Vec<Line>,
    /// `first` when the rows were made.
    numbered: u64,
    search: String,
    /// Lines that match the search.
    found: usize,
    rows: Vec<Row>,
    cols: usize,
    height: usize,
    /// Rows below the bottom of the window.
    below: usize,
    /// First and last line marked, by number, in the order they were clicked.
    marked: Option<(u64, u64)>,
}

impl View {
    /// The newest lines, `first` being the number of the first. The rows shown stay put unless the end was shown.
    pub fn set_lines(&mut self, first: u64, lines: Vec<Line>) {
        (self.first, self.lines) = (first, lines);
        self.arrange();
    }

    pub fn resize(&mut self, cols: usize, height: usize) {
        (self.cols, self.height) = (cols, height.max(1));
        self.arrange();
    }

    pub fn search(&mut self, text: &str) {
        self.search = text.trim().to_lowercase();
        self.below = 0;
        self.arrange();
    }

    fn arrange(&mut self) {
        // The row at the bottom of the window, found again by its line and place.
        let bottom = (self.below > 0).then(|| self.rows.len().checked_sub(self.below + 1).map(|i| self.rows[i])).flatten();
        let held = bottom.map(|r| (self.numbered.wrapping_add(r.line as u64), r.from));
        self.rows.clear();
        self.found = 0;
        for (i, l) in self.lines.iter().enumerate() {
            if !self.search.is_empty() && !l.text.to_lowercase().contains(&self.search) {
                continue;
            }
            self.found += 1;
            wrap(&l.text, self.cols, |from, to| self.rows.push(Row { line: i, from, to }));
        }
        self.numbered = self.first;
        if let Some((line, from)) = held {
            let at = self.rows.partition_point(|r| (self.first + r.line as u64, r.from) <= (line, from));
            self.below = self.rows.len() - at.max(1).min(self.rows.len());
        }
        self.scroll(0);
    }

    /// Moves `up` rows back in time (negative: forward).
    pub fn scroll(&mut self, up: isize) {
        self.below = self.below.saturating_add_signed(up).min(self.rows.len().saturating_sub(self.height));
    }

    pub fn page(&self) -> isize {
        self.height.saturating_sub(1).max(1) as isize
    }

    /// The rows in the window, top first.
    pub fn shown(&self) -> impl Iterator<Item = (&Line, &str, bool)> {
        let end = self.rows.len() - self.below.min(self.rows.len());
        self.rows[end.saturating_sub(self.height)..end].iter().map(|r| {
            let l = &self.lines[r.line];
            (l, &l.text[r.from..r.to], self.is_marked(r.line))
        })
    }

    fn is_marked(&self, line: usize) -> bool {
        let n = self.first + line as u64;
        self.marked.is_some_and(|(a, b)| (a.min(b)..=a.max(b)).contains(&n))
    }

    /// A click on the `row`th row of the window: marks its line, or with `extend` everything from the first one marked.
    pub fn click(&mut self, row: usize, extend: bool) {
        let end = self.rows.len() - self.below.min(self.rows.len());
        let at = end.saturating_sub(self.height) + row;
        let Some(r) = self.rows.get(at).filter(|_| at < end) else {
            if !extend {
                self.marked = None;
            }
            return;
        };
        let n = self.first + r.line as u64;
        self.marked = Some((self.marked.filter(|_| extend).map_or(n, |(a, _)| a), n));
    }

    /// The lines marked, or all of them, that match the search. `None` if there are none.
    pub fn copy(&self, all: bool) -> Option<(String, usize)> {
        let mut out = String::new();
        let mut n = 0;
        for (i, l) in self.lines.iter().enumerate() {
            if (all || self.is_marked(i)) && (self.search.is_empty() || l.text.to_lowercase().contains(&self.search)) {
                out.push_str(&l.text);
                out.push_str("\r\n");
                n += 1;
            }
        }
        (n > 0).then_some((out, n))
    }

    pub fn count(&self) -> String {
        let (n, all) = (self.found, self.lines.len());
        let s = if all == 1 { "" } else { "s" };
        if self.search.is_empty() { format!("{all} line{s}") } else { format!("{n} of {all} line{s}") }
    }
}

/// The lines the Up and Down keys go through.
#[derive(Default)]
pub struct Recall {
    /// How far back, 0 = the line being typed.
    back: usize,
    typed: String,
}

impl Recall {
    /// The line to show after Up (`older`) or Down, with `now` in the field.
    pub fn step(&mut self, history: &[String], older: bool, now: &str) -> Option<String> {
        let to = if older { (self.back + 1).min(history.len()) } else { self.back.saturating_sub(1) };
        if to == self.back {
            return None;
        }
        if self.back == 0 {
            self.typed = now.to_string();
        }
        self.back = to;
        Some(if to == 0 { std::mem::take(&mut self.typed) } else { history[history.len() - to].clone() })
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::picture;
    use crate::sixm::console::Kind;

    fn lines(texts: &[&str]) -> Vec<Line> {
        texts.iter().map(|t| Line { kind: Kind::Text, text: t.to_string() }).collect()
    }

    fn shown(v: &View) -> Vec<String> {
        v.shown().map(|(_, t, _)| t.to_string()).collect()
    }

    #[test]
    fn the_parts_fit_the_picture() {
        for (w, h) in [(1920.0, 1080.0), (2560.0, 1080.0), (1920.0, 1200.0), (3840.0, 2160.0), (1280.0, 720.0), (640.0, 360.0)] {
            let pic = picture(w, h);
            let l = layout(pic);
            let inside = |a: Rect, b: Rect| a.x >= b.x - 0.01 && a.y >= b.y - 0.01 && a.x + a.w <= b.x + b.w + 0.01 && a.y + a.h <= b.y + b.h + 0.01;
            assert!(inside(l.panel, pic), "{w}x{h}: {l:?}");
            for part in [l.mark, l.title, l.search, l.output, l.input, l.hint, l.count] {
                assert!(inside(part, l.panel) && part.w > 0.0 && part.h > 0.0, "{w}x{h}: {part:?}");
            }
            assert!(inside(l.search_edit, l.search) && inside(l.edit, l.input) && inside(l.prompt, l.input));
            assert!(l.output.h > l.text_px * 5.0 && l.output.y + l.output.h <= l.input.y && l.input.y + l.input.h <= l.hint.y);
        }
    }

    #[test]
    fn long_lines_wrap_and_the_place_is_kept_while_lines_come_in() {
        let mut v = View::default();
        v.resize(10, 3);
        v.set_lines(0, lines(&["one two three four", "abcdefghijklmnop", "日本語日本語", ""]));
        assert_eq!(v.rows.len(), 7);
        assert_eq!(shown(&v), ["日本語日本", "語", ""]);
        v.scroll(100);
        assert_eq!(shown(&v), ["one two ", "three four", "abcdefghij"]);
        // Older lines went, new ones came: the same rows stay as long as they are there.
        v.scroll(-1);
        assert_eq!(shown(&v), ["three four", "abcdefghij", "klmnop"]);
        v.set_lines(1, lines(&["abcdefghijklmnop", "日本語日本語", "", "x", "y"]));
        assert_eq!(shown(&v), ["abcdefghij", "klmnop", "日本語日本"], "the window can't go above the first row");
        v.scroll(-100);
        assert_eq!(shown(&v), ["", "x", "y"]);
        v.set_lines(1, lines(&["z"]));
        assert_eq!(shown(&v), ["z"]);
        v.set_lines(2, Vec::new());
        assert!(shown(&v).is_empty());
        v.click(0, false);
        assert_eq!(v.copy(true), None);
    }

    #[test]
    fn search_marks_and_copies() {
        let mut v = View::default();
        v.resize(40, 10);
        v.set_lines(5, lines(&["[shop] opened", "[race] start", "[Shop] closed", "end"]));
        v.search("SHOP");
        assert_eq!((shown(&v).len(), v.count().as_str()), (2, "2 of 4 lines"));
        assert_eq!(v.copy(true).unwrap(), ("[shop] opened\r\n[Shop] closed\r\n".to_string(), 2));
        v.search("");
        assert_eq!(v.copy(false), None);
        v.click(2, false);
        v.click(1, true);
        assert_eq!(v.copy(false).unwrap().0, "[race] start\r\n[Shop] closed\r\n");
        // Marks are the lines', not the places'.
        v.set_lines(6, lines(&["[race] start", "[Shop] closed", "end", "more"]));
        assert_eq!(v.copy(false).unwrap().1, 2);
        v.click(9, false);
        assert_eq!(v.copy(false), None);
    }

    #[test]
    fn up_and_down_go_through_typed_lines() {
        let h: Vec<String> = ["a", "b"].map(String::from).to_vec();
        let mut r = Recall::default();
        assert_eq!(r.step(&h, false, "x"), None);
        assert_eq!(r.step(&h, true, "half"), Some("b".into()));
        assert_eq!(r.step(&h, true, "b"), Some("a".into()));
        assert_eq!(r.step(&h, true, "a"), None);
        assert_eq!(r.step(&h, false, "a"), Some("b".into()));
        assert_eq!(r.step(&h, false, "b"), Some("half".into()));
        assert_eq!(r.step(&[], true, ""), None);
    }
}
