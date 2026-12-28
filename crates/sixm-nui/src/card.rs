//! SixM (protocol 38): the card a server shows a player who is still joining (`deferrals.presentCard`), drawn by a page of
//! SixM's own, `card.html`, ported from VI:MP (see there and LEGAL.md section 10).
//!
//! The card is the server's and isn't trusted. The page gets it as data and makes every element itself; nothing in it can
//! be HTML, a script or a style. The page has its own origin ([`ORIGIN`]) and can only ask for the four things in [`Ask`].
//! It has the keyboard and cursor while a card shows, and gives them back when the server takes the card away, lets the
//! player in, refuses them or is gone.

use serde_json::Value;

/// The view's name. No resource's: with a dot it can't be a web address, so none can open a page as it.
pub const VIEW: &str = "join.card";
pub const HOST: &str = "sixm-card";
/// The page's address, and its origin with a slash.
pub const URL: &str = "https://sixm-card/";
pub const PAGE: &str = include_str!("card.html");

/// The largest answer: a form's inputs and its button's data.
pub const MAX_ANSWER: usize = revived_proto::card::MAX_ANSWER;
/// A server that shows card after card gets the newest one drawn, this often.
pub const EVERY_MS: u64 = 250;

/// What the page asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// The player filled in card `card`: a JSON object for the server.
    Submit { card: u32, json: String },
    /// The player doesn't want to join.
    Leave,
    /// The player pressed a link, saw where it goes and said yes.
    OpenUrl(String),
    /// The card can't be shown, and why.
    CantShow(String),
}

/// The card shown now.
#[derive(Debug, Default)]
pub(crate) struct Card {
    /// The page is there from the first card until the join is over: another card often follows.
    pub open: bool,
    /// Its number and the message for the page.
    pub shown: Option<(u32, String)>,
    /// The page has yet to get `shown`.
    pub fresh: bool,
    pub drawn_ms: Option<u64>,
    /// What it can't draw was logged.
    pub noted: bool,
    pub asks: Vec<Ask>,
}

/// The message with a card for the page. `Err`: it is no card.
pub(crate) fn message(id: u32, card: &str, server: &str, over: bool) -> Result<String, String> {
    let card: Value = serde_json::from_str(card).map_err(|e| format!("it isn't JSON ({e})"))?;
    if !card.is_object() {
        return Err("it isn't a JSON object".into());
    }
    let server: String = server.chars().filter(|c| !c.is_control()).take(80).collect();
    Ok(serde_json::json!({ "type": "card", "id": id, "card": card, "server": server, "over": over }).to_string())
}

/// Reads one of the page's requests. `Err`: the answer's status.
pub(crate) fn read(name: &str, body: &[u8], shown: Option<u32>) -> Result<Read, u16> {
    let text = std::str::from_utf8(body).map_err(|_| 400u16)?;
    match name {
        "submit" => {
            let (id, json) = text.split_once(' ').ok_or(400u16)?;
            let card: u32 = id.parse().map_err(|_| 400u16)?;
            if shown != Some(card) {
                return Err(409);
            }
            if json.len() > MAX_ANSWER {
                return Err(413);
            }
            if !serde_json::from_str::<Value>(json).is_ok_and(|v| v.is_object()) {
                return Err(400);
            }
            Ok(Read::Ask(Ask::Submit { card, json: json.into() }))
        }
        "leave" => Ok(Read::Ask(Ask::Leave)),
        "open" => web_address(text).then(|| Read::Ask(Ask::OpenUrl(text.into()))).ok_or(400),
        "unknown" => {
            let names: Vec<String> = serde_json::from_str(text).map_err(|_| 400u16)?;
            // They are the server's words, and go into the log.
            let clean = |s: &String| -> String { s.chars().filter(|c| c.is_ascii_alphanumeric() || " .-_".contains(*c)).take(60).collect() };
            Ok(Read::Odd(names.iter().take(20).map(clean).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")))
        }
        _ => Err(404),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Read {
    Ask(Ask),
    /// Parts of the card the page doesn't draw.
    Odd(String),
}

/// A page on the web, and nothing a program could take for anything else: the player's browser is started with it.
pub fn web_address(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"));
    url.len() <= 2048
        && rest.is_some_and(|r| r.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '[' || !c.is_ascii()))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control() || "\"<>\\^`|".contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_pages_open() {
        for good in ["https://example.com", "http://example.com/a?b=1&c=%20#d", "HTTPS://Example.com"] {
            assert!(web_address(good), "{good}");
        }
        let long = format!("https://example.com/{}", "a".repeat(2048));
        for bad in ["", "example.com", "file:///C:/x.exe", "C:\\x.exe", "https://", "https:///x", "https://a b", "https://a\" /x", "javascript:1", "ms-settings:", "https://a\n.example", long.as_str()] {
            assert!(!web_address(bad), "{bad}");
        }
    }

    #[test]
    fn requests_are_checked() {
        assert_eq!(read("submit", br#"3 {"a":"1"}"#, Some(3)), Ok(Read::Ask(Ask::Submit { card: 3, json: r#"{"a":"1"}"#.into() })));
        assert_eq!(read("submit", br#"2 {"a":"1"}"#, Some(3)), Err(409));
        assert_eq!(read("submit", br#"3 {"a":"1"}"#, None), Err(409));
        assert_eq!(read("submit", b"3 [1]", Some(3)), Err(400));
        assert_eq!(read("submit", format!("3 {{\"a\":\"{}\"}}", "x".repeat(MAX_ANSWER)).as_bytes(), Some(3)), Err(413));
        for bad in [&b""[..], b"3", b"x {}", b"\xff {}", b"3 {"] {
            assert_eq!(read("submit", bad, Some(3)), Err(400));
        }
        assert_eq!(read("open", b"file:///x", Some(3)), Err(400));
        assert_eq!(read("eval", b"1", Some(3)), Err(404));
        assert_eq!(read("unknown", b"[\"Media\\n[0.0] net: hello\",\"\",\"Input.Rating\"]", Some(3)), Ok(Read::Odd("Media0.0 net hello, Input.Rating".into())));
    }

    #[test]
    fn a_card_reaches_the_page_as_data() {
        let m = message(4, r#"{"body":[{"text":"</script><b>"}]}"#, "My\u{7} server", false).unwrap();
        let v: Value = serde_json::from_str(&m).unwrap();
        assert_eq!((&v["id"], &v["server"], &v["card"]["body"][0]["text"]), (&4.into(), &"My server".into(), &"</script><b>".into()));
        assert!(message(1, "[]", "", false).is_err() && message(1, "{", "", false).is_err());
        assert!(message(1, &"[".repeat(5000), "", false).is_err());
    }
}
