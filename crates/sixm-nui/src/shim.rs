//! The script every page gets before its own: what FiveM's NUI pages expect to find on `window`.
//!
//! - `GetParentResourceName()` returns the page's resource, so `fetch(`https://${GetParentResourceName()}/x`)`
//!   reaches its own callbacks.
//! - Messages from scripts arrive as `message` events on `window` with the JSON in `event.data`, as FiveM's
//!   pages listen for them (`window.addEventListener('message', ...)`). The browser hands them over through
//!   `window.chrome.webview` (WebView2), or through `window.__sixmNuiDeliver` where a host has no such channel
//!   (the headless test harness).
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

#[cfg(test)]
mod tests {
    #[test]
    fn quotes_the_name() {
        let s = super::init_script("a\"b</script>");
        assert!(s.contains(r#"const resource = "a\"b</script>";"#), "{s}");
    }
}
