//! How a console line is read: `;` between commands, "quotes" around words, addresses, and what in it is secret.

/// One word of a command, and where it starts in the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub text: String,
    pub at: usize,
}

/// The words of a command. A word may stand in "quotes", in which `\"` is a quote.
pub fn words(line: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut chars = line.char_indices().peekable();
    while let Some(&(at, c)) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        let mut text = String::new();
        if c == '"' {
            chars.next();
            while let Some((_, c)) = chars.next() {
                match c {
                    '"' => break,
                    '\\' if chars.peek().is_some_and(|(_, c)| *c == '"') => text.extend(chars.next().map(|(_, c)| c)),
                    c => text.push(c),
                }
            }
        } else {
            while let Some((_, c)) = chars.next_if(|(_, c)| !c.is_whitespace()) {
                text.push(c);
            }
        }
        out.push(Word { text, at });
    }
    out
}

/// The commands of a line: `;` separates them, outside quotes.
pub fn split(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let (mut quoted, mut escaped) = (false, false);
    for c in line.chars() {
        if c == ';' && !quoted {
            out.push(String::new());
            continue;
        }
        if c == '"' && !escaped {
            quoted = !quoted;
        }
        escaped = c == '\\';
        out.last_mut().expect("never empty").push(c);
    }
    out.retain(|c| !c.trim().is_empty());
    out
}

/// `true`, `false`, or nothing to change it over.
pub fn switch(arg: Option<&str>) -> Result<Option<bool>, ()> {
    match arg.map(str::to_ascii_lowercase).as_deref() {
        None => Ok(None),
        Some("true" | "1" | "on") => Ok(Some(true)),
        Some("false" | "0" | "off") => Ok(Some(false)),
        Some(_) => Err(()),
    }
}

/// SixM's usual port.
const PORT: u16 = 7777;

/// A server as typed, as `host:port` in lower case: the name its key is remembered under, as the launcher writes it.
pub fn address(text: &str) -> Result<String, String> {
    let t = text.trim().to_ascii_lowercase();
    let (host, port) = match (t.strip_prefix('[').and_then(|r| r.split_once(']')), t.rsplit_once(':')) {
        (Some((h, p)), _) => (format!("[{h}]"), p.strip_prefix(':')),
        (None, Some((h, _))) if h.contains(':') => (format!("[{t}]"), None),
        (None, Some((h, p))) => (h.to_string(), Some(p)),
        (None, None) => (t.clone(), None),
    };
    let port = match port {
        Some(p) => p.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(|| format!("\"{p}\" is no port number"))?,
        None => PORT,
    };
    let v6 = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
    let good = match v6 {
        Some(h) => h.parse::<std::net::Ipv6Addr>().is_ok(),
        None if host.chars().all(|c| c.is_ascii_digit() || c == '.') => host.parse::<std::net::Ipv4Addr>().is_ok(),
        None => host.len() <= 253 && host.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_')),
    };
    if !good || host.is_empty() {
        return Err(format!("\"{text}\" is no server address"));
    }
    Ok(format!("{host}:{port}"))
}

/// A command without the `/` it may start with.
pub fn bare(command: &str) -> &str {
    command.trim_start_matches(|c: char| c.is_whitespace() || c == '/')
}

/// `line` with the password of every `connect` and other secret values hidden.
pub fn hide_secrets(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut from = 0;
    // `split` drops empty commands, so walk the separators here.
    let (mut quoted, mut escaped) = (false, false);
    let mut ends: Vec<usize> = Vec::new();
    for (i, c) in line.char_indices() {
        if c == ';' && !quoted {
            ends.push(i);
        } else if c == '"' && !escaped {
            quoted = !quoted;
        }
        escaped = c == '\\';
    }
    ends.push(line.len());
    for end in ends {
        let part = &line[from..end];
        out.push_str(&part[..part.len() - bare(part).len()]);
        let part = bare(part);
        let w = words(part);
        let name = w.first().map(|w| bare(&w.text).to_ascii_lowercase()).unwrap_or_default();
        match (name.as_str(), w.get(2)) {
            // To the end of the line: a `;` may be part of a password without quotes.
            ("connect", secret) if secret.is_some() || end < line.len() => {
                out.push_str(&part[..secret.map_or(part.len(), |s| s.at)]);
                out.push_str("<hidden>");
                return out;
            }
            // The command inside a bind is one of its own.
            ("bind" | "rbind", _) => {
                let n = if name == "bind" { 3 } else { 4 };
                match w.get(n) {
                    Some(inner) => {
                        out.push_str(&part[..inner.at]);
                        let whole = part[inner.at..].trim_end();
                        let plain = if w.len() == n + 1 { inner.text.as_str() } else { whole };
                        let hidden = hide_secrets(plain);
                        out.push_str(if hidden == plain { &part[inner.at..] } else { &hidden });
                    }
                    None => out.push_str(part),
                }
            }
            _ => out.push_str(&sixm_crash::redact_typed(part)),
        }
        if end < line.len() {
            out.push(';');
        }
        from = end + 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_split_into_commands_and_words() {
        assert_eq!(split("say hi; wait 250;;say bye"), ["say hi", " wait 250", "say bye"]);
        assert_eq!(split("bind keyboard F9 \"say hi; wait 250; say \\\"a;b\\\"\"; help").len(), 2);
        let text = |l: &str| words(l).into_iter().map(|w| w.text).collect::<Vec<_>>();
        assert_eq!(text("bind keyboard  F9 \"say hi; say \\\"x\\\"\""), ["bind", "keyboard", "F9", "say hi; say \"x\""]);
        assert_eq!(text("say it's 5\" long"), ["say", "it's", "5\"", "long"]);
        assert_eq!(text("a \"\" \"open"), ["a", "", "open"]);
        assert_eq!(words("  é x")[1].at, 5);
        assert_eq!((switch(None), switch(Some("True")), switch(Some("0")), switch(Some("x"))), (Ok(None), Ok(Some(true)), Ok(Some(false)), Err(())));
    }

    #[test]
    fn addresses_are_named_as_the_launcher_names_them() {
        for (typed, want) in [
            ("Play.Example.com", "play.example.com:7777"),
            ("25.1.2.3:4000", "25.1.2.3:4000"),
            ("[2001:db8::1]:4000", "[2001:db8::1]:4000"),
            ("2001:db8::1", "[2001:db8::1]:7777"),
            ("localhost", "localhost:7777"),
        ] {
            assert_eq!(address(typed).as_deref(), Ok(want));
        }
        for bad in ["", "a b", "25.1.2", "host:0", "host:99999", "https://x", "[zz]:1", "a/b", ":7777"] {
            assert!(address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn secrets_in_typed_lines_are_hidden() {
        for (typed, want) in [
            ("connect play.example.com hunter2", "connect play.example.com <hidden>"),
            ("say hi; /Connect  a:1 \"two; words\" ; help", "say hi; /Connect  a:1 <hidden>"),
            ("/ connect a:1 pw", "/ connect a:1 <hidden>"),
            ("connect a:1 pa;ss", "connect a:1 <hidden>"),
            ("connect a:1;ss", "connect a:1<hidden>"),
            ("bind keyboard F9 \"/ connect a b\"", "bind keyboard F9 / connect a <hidden>"),
            ("login --authToken abc", "login --authToken <hidden>"),
            ("set rcon_password abc", "set rcon_password <hidden>"),
            ("bind keyboard F9 \"connect a b\"", "bind keyboard F9 connect a <hidden>"),
            ("bind keyboard F9 connect a b", "bind keyboard F9 connect a <hidden>"),
            ("bind keyboard F9 \"say hi; wait 250\"", "bind keyboard F9 \"say hi; wait 250\""),
            ("connect play.example.com", "connect play.example.com"),
        ] {
            assert_eq!(hide_secrets(typed), want);
        }
    }
}
