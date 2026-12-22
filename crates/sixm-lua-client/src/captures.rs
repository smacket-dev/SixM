//! SixM v0.6: screenshots a server operator asks for, and crash reports a player chooses to send.
//!
//! Both travel as runtime-owned network events (names starting `__sixm_internal:`, which scripts can't register
//! or trigger) plus one HTTP upload each to the server's asset port, for a one-time token
//! (`sixm_assets::upload`). No game protocol change.
//!
//! - Screenshots: the server sends [`SCREENSHOT_EVENT`] `(token, reason, max_bytes)`. The client tells the player
//!   at once (a chat line and a feed notice), captures the screen through [`crate::GameHost::capture_screen`],
//!   scales it to at most [`MAX_WIDTH`] pixels wide, encodes it as JPEG under `max_bytes` and queues an
//!   [`Upload`]. If it can't, it answers [`SCREENSHOT_FAILED_EVENT`] `(token, why)`.
//! - Crash reports: reports the game client wrote (redacted, `sixm_crash::Reports`) are offered on the next join.
//!   With consent `ask` (the default) the player sees how many there are and types `/sixm_crash send` (or
//!   `delete`, `show`); with `always` they're offered at once; with `never` nothing is said or sent. An offer is
//!   [`CRASH_OFFER_EVENT`] `(count)`; the server answers [`CRASH_TICKETS_EVENT`] `(max_bytes, token, ...)` and
//!   one [`Upload`] per token follows.

use crate::Frame;

pub use sixm_crash::events::{
    CRASH_OFFER as CRASH_OFFER_EVENT, CRASH_TICKETS as CRASH_TICKETS_EVENT, MAX_REPORTS_PER_OFFER, SCREENSHOT as SCREENSHOT_EVENT,
    SCREENSHOT_FAILED as SCREENSHOT_FAILED_EVENT,
};
/// The client command for crash reports.
pub const CRASH_COMMAND: &str = "sixm_crash";
/// Screenshots are scaled down to this width.
pub const MAX_WIDTH: u32 = 1280;

/// A body for the game client to send to the server's asset port: `POST path`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Upload {
    pub path: String,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    /// The crash report this is (`sixm_crash::Reports::mark_sent` once the server has it).
    pub report: Option<String>,
}

/// Whether crash reports are offered to servers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CrashConsent {
    /// Tell the player on join; send only when they type `/sixm_crash send`.
    #[default]
    Ask,
    /// Send them on join without asking.
    Always,
    /// Keep them on this PC only.
    Never,
}

impl CrashConsent {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "ask" => Some(Self::Ask),
            "always" | "send" => Some(Self::Always),
            "never" | "off" => Some(Self::Never),
            _ => None,
        }
    }
}

/// The notice a player sees when a screenshot is taken.
pub fn notice(reason: &str) -> String {
    let reason = reason.trim();
    if reason.is_empty() {
        "[SixM] A server moderator took a screenshot of your screen.".into()
    } else {
        format!("[SixM] A server moderator took a screenshot of your screen: {reason}")
    }
}

/// `f` scaled down (averaging boxes of pixels) so it's at most `max_width` wide; smaller frames stay.
pub fn scale(f: &Frame, max_width: u32) -> Frame {
    if f.width <= max_width || f.width == 0 || f.height == 0 {
        return f.clone();
    }
    let (w, h) = (max_width, ((u64::from(f.height) * u64::from(max_width)) / u64::from(f.width)).max(1) as u32);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        let (y0, y1) = ((y * f.height / h), ((y + 1) * f.height / h).max(y * f.height / h + 1));
        for x in 0..w {
            let (x0, x1) = ((x * f.width / w), ((x + 1) * f.width / w).max(x * f.width / w + 1));
            let mut sum = [0u32; 3];
            for sy in y0..y1.min(f.height) {
                let row = (sy * f.width) as usize * 3;
                for sx in x0..x1.min(f.width) {
                    let i = row + sx as usize * 3;
                    for c in 0..3 {
                        sum[c] += u32::from(f.rgb[i + c]);
                    }
                }
            }
            let n = (y1.min(f.height) - y0) * (x1.min(f.width) - x0);
            rgb.extend(sum.iter().map(|s| (s / n.max(1)) as u8));
        }
    }
    Frame { width: w, height: h, rgb }
}

/// `f` as a JPEG of at most `max_bytes`: at most [`MAX_WIDTH`] wide, lowering the quality and then the size
/// until it fits.
pub fn encode_jpeg(f: &Frame, max_bytes: usize) -> Result<Vec<u8>, String> {
    if f.width == 0 || f.height == 0 || f.rgb.len() != (f.width as usize) * (f.height as usize) * 3 {
        return Err(format!("the captured frame is malformed ({}x{}, {} bytes)", f.width, f.height, f.rgb.len()));
    }
    if f.width > u32::from(u16::MAX) || f.height > u32::from(u16::MAX) {
        return Err("the captured frame is too large".into());
    }
    let mut frame = scale(f, MAX_WIDTH);
    loop {
        for quality in [80u8, 60, 40] {
            let mut out = Vec::new();
            jpeg_encoder::Encoder::new(&mut out, quality)
                .encode(&frame.rgb, frame.width as u16, frame.height as u16, jpeg_encoder::ColorType::Rgb)
                .map_err(|e| format!("couldn't encode the screenshot: {e}"))?;
            if out.len() <= max_bytes {
                return Ok(out);
            }
        }
        if frame.width <= 160 {
            return Err(format!("even a small screenshot is over the server's limit of {max_bytes} bytes"));
        }
        frame = scale(&frame, frame.width / 2);
    }
}

/// Whether every pixel is (nearly) black: the capture saw nothing (exclusive full screen, a minimised window).
pub fn all_black(f: &Frame) -> bool {
    f.rgb.iter().all(|&c| c < 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(w: u32, h: u32) -> Frame {
        let mut rgb = Vec::new();
        for y in 0..h {
            for x in 0..w {
                rgb.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, ((x ^ y) % 256) as u8]);
            }
        }
        Frame { width: w, height: h, rgb }
    }

    #[test]
    fn frames_scale_to_the_width_limit_keeping_their_shape() {
        let f = frame(2560, 1440);
        let s = scale(&f, MAX_WIDTH);
        assert_eq!((s.width, s.height, s.rgb.len()), (1280, 720, 1280 * 720 * 3));
        let small = frame(100, 50);
        assert_eq!(scale(&small, MAX_WIDTH), small);
        let flat = Frame { width: 4, height: 2, rgb: vec![10; 24] };
        assert_eq!(scale(&flat, 2).rgb, vec![10; 6]);
    }

    #[test]
    fn jpegs_fit_the_limit_or_say_why_not() {
        let f = frame(1920, 1080);
        let j = encode_jpeg(&f, 4 << 20).unwrap();
        assert_eq!(&j[..3], &[0xFF, 0xD8, 0xFF]);
        assert_eq!(&j[j.len() - 2..], &[0xFF, 0xD9]);
        let tight = encode_jpeg(&f, 60_000).unwrap();
        assert!(tight.len() <= 60_000, "{}", tight.len());
        assert!(encode_jpeg(&f, 100).unwrap_err().contains("over the server's limit"));
        assert!(encode_jpeg(&Frame { width: 2, height: 2, rgb: vec![0; 3] }, 1000).unwrap_err().contains("malformed"));
        assert!(all_black(&Frame { width: 1, height: 1, rgb: vec![1, 2, 3] }));
        assert!(!all_black(&f));
    }

    #[test]
    fn consent_and_notice_text() {
        assert_eq!(CrashConsent::parse(" Always "), Some(CrashConsent::Always));
        assert_eq!(CrashConsent::parse("never"), Some(CrashConsent::Never));
        assert_eq!(CrashConsent::parse("maybe"), None);
        assert!(notice("").ends_with("screen."));
        assert!(notice("aimbot report").ends_with(": aimbot report"));
    }
}
