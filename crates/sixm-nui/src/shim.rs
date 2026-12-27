//! The script every page gets before its own: what FiveM's NUI pages expect to find on `window`.
//!
//! - `GetParentResourceName()` returns the page's resource, so `fetch(`https://${GetParentResourceName()}/x`)`
//!   reaches its own callbacks.
//! - Messages from scripts arrive as `message` events on `window` with the JSON in `event.data`, as FiveM's
//!   pages listen for them (`window.addEventListener('message', ...)`). The browser hands them over through
//!   `window.chrome.webview` (WebView2), or through `window.__sixmNuiDeliver` where a host has no such channel
//!   (the headless test harness).
//!
//! - A loading screen also gets `window.nuiHandoverData` ([`handover_script`]).
//!
//! It defines nothing else, so pages can't tell resources apart from it or reach the game.

/// The script for `resource`'s view.
pub fn init_script(resource: &str) -> String {
    let name = serde_json::to_string(resource).unwrap_or_else(|_| "\"\"".into());
    format!(
        r#"(() => {{
  'use strict';
  const resource = {name};
  Object.defineProperty(window, 'GetParentResourceName', {{ value: () => resource, writable: false, configurable: false }});
  const deliver = (data) => window.dispatchEvent(new MessageEvent('message', {{ data }}));
  Object.defineProperty(window, '__sixmNuiDeliver', {{ value: deliver, writable: false, configurable: false }});
  const wv = window.chrome && window.chrome.webview;
  if (wv) wv.addEventListener('message', (e) => deliver(e.data));
}})();"#
    )
}

/// Added for a loading screen: `window.nuiHandoverData`. Frames inside the page, which may show another site, don't get it.
pub fn handover_script(data: &serde_json::Map<String, serde_json::Value>) -> String {
    let json = serde_json::to_string(data).unwrap_or_else(|_| "{}".into());
    // Parsed from a string: as an object literal, a key `__proto__` would do more than hold data. Without `<`, the script
    // can't end a <script> element where a host puts it into one.
    let text = serde_json::to_string(&json).unwrap_or_else(|_| "\"{}\"".into()).replace('<', "\\u003c");
    format!("\nif (window === window.top) window.nuiHandoverData = JSON.parse({text});")
}

#[cfg(test)]
mod tests {
    #[test]
    fn quotes_the_name() {
        let s = super::init_script("a\"b</script>");
        assert!(s.contains(r#"const resource = "a\"b</script>";"#), "{s}");
    }

    #[test]
    fn handover_data_is_only_ever_data() {
        let data = serde_json::json!({ "name": "</script><script>alert(1)//\"\\\u{2028}", "__proto__": { "x": 1 } });
        let s = super::handover_script(data.as_object().unwrap());
        assert!(!s.contains('<'), "{s}");
        let text = s.trim().strip_prefix("if (window === window.top) window.nuiHandoverData = JSON.parse(").unwrap().strip_suffix(");").unwrap();
        let json: String = serde_json::from_str(text).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&json).unwrap(), data);
    }
}
