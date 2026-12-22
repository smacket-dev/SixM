//! Glob patterns for manifest file lists, following the table on FiveM's manifest page:
//! `*.lua` matches in the resource folder only, `dir/*.dll` in `dir` only, and
//! `**/*.lua` or `**.lua` match recursively.

/// True if `pattern` contains glob characters.
pub fn is_glob(pattern: &str) -> bool {
    pattern.contains(['*', '?'])
}

/// Matches a `/`-separated relative path against a pattern.
///
/// `*` and `?` never cross a `/`. `**` matches any run of characters including `/`, and
/// `**/` also matches nothing, so `**/*.lua` matches `main.lua` as well as `a/b/main.lua`.
pub fn matches(pattern: &str, path: &str) -> bool {
    let (p, s) = (pattern.as_bytes(), path.as_bytes());
    // Memoised on (pattern position, path position), so patterns with many `*` or `**` from
    // an untrusted manifest stay O(pattern x path^2) instead of exponential.
    let mut memo = vec![None; (p.len() + 1) * (s.len() + 1)];
    m(p, s, 0, 0, &mut memo)
}

fn m(p: &[u8], s: &[u8], pi: usize, si: usize, memo: &mut [Option<bool>]) -> bool {
    let key = pi * (s.len() + 1) + si;
    if let Some(r) = memo[key] {
        return r;
    }
    let r = match p.get(pi) {
        None => si == s.len(),
        Some(b'*') if p.get(pi + 1) == Some(&b'*') => {
            let rest = pi + 2;
            // `**/` may match zero directories.
            (p.get(rest) == Some(&b'/') && m(p, s, rest + 1, si, memo)) || (si..=s.len()).any(|i| m(p, s, rest, i, memo))
        }
        Some(b'*') => {
            let mut hit = false;
            for i in si..=s.len() {
                if m(p, s, pi + 1, i, memo) {
                    hit = true;
                    break;
                }
                if i < s.len() && s[i] == b'/' {
                    break;
                }
            }
            hit
        }
        Some(b'?') => si < s.len() && s[si] != b'/' && m(p, s, pi + 1, si + 1, memo),
        Some(&c) => si < s.len() && s[si] == c && m(p, s, pi + 1, si + 1, memo),
    };
    memo[key] = Some(r);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documented_examples() {
        assert!(matches("*.lua", "main.lua"));
        assert!(!matches("*.lua", "client/main.lua"));
        assert!(matches("dir/*.dll", "dir/a.dll"));
        assert!(!matches("dir/*.dll", "dir/sub/a.dll"));
        assert!(!matches("dir/*.dll", "other/a.dll"));
        for p in ["**/*.lua", "**.lua"] {
            assert!(matches(p, "main.lua"), "{p}");
            assert!(matches(p, "a/b/main.lua"), "{p}");
            assert!(!matches(p, "a/b/main.js"), "{p}");
        }
        assert!(matches("**/cl_*.lua", "client/cl_main.lua"));
        assert!(matches("**/cl_*.lua", "cl_main.lua"));
        assert!(!matches("**/cl_*.lua", "client/sv_main.lua"));
        assert!(!matches("**/cl_*.lua", "cl_dir/main.lua"));
    }

    #[test]
    fn question_mark_and_literals() {
        assert!(matches("a?.lua", "ab.lua"));
        assert!(!matches("a?.lua", "a/.lua"));
        assert!(matches("html/index.html", "html/index.html"));
        assert!(is_glob("x/*.js") && !is_glob("x/y.js"));
    }

    #[test]
    fn many_stars_stay_fast() {
        // Without memoisation this pattern backtracks for longer than the test run.
        let pattern = "**a".repeat(20) + "b";
        let path = "a".repeat(200);
        let t = std::time::Instant::now();
        assert!(!matches(&pattern, &path));
        assert!(!matches(&"*a".repeat(20), &"a".repeat(19)));
        assert!(matches(&"*a".repeat(20), &"a".repeat(200)));
        assert!(t.elapsed() < std::time::Duration::from_secs(2), "{:?}", t.elapsed());
    }
}
