# Server translation example

Enable this original server-only resource with `ensure localization`. It isn't started
automatically. Try `sixm_translation_preview es help` in the local server console (or the dashboard console as a host allowed
`command.sixm_translation_preview`; never as a player):
`Pídele ayuda al anfitrión`.

Lua can call `exports.localization:translate('help', 'es-MX')`; JavaScript can
call `exports.localization.translate('help', 'es-MX')`. The preferred locale is
an explicit argument, not collected from a player. The lookup tries the exact
locale, its two-letter language, then the operator-configured default and its
base language. Set `sixm_localeDefault` to `en`, `es`, or `es-MX` before starting
the resource; unknown defaults use English. Missing entries return the optional
caller fallback, then the key. Invalid keys return the valid caller fallback or nil.

The loader reads only the three bundled filenames once per start, from the
resource's own server folder. They are not client asset declarations. The three JSON
objects are limited to 8 KiB, 128 ASCII keys and 256 UTF-8 bytes per nonempty,
string without ASCII control characters. A missing, oversized or invalid bundle is ignored; other
bundles keep working. Locale tags are two ASCII letters or two-letter language
plus two-letter region, case-insensitive. Restart the resource to reload its
bundles and default. No client language, UI, network events or external I/O.

Headless conformance: `cargo test --locked -p sixm-lua --test localization`
runs the shipped resource in the real Manager with Lua and QuickJS consumers.
This verifies fallback and operator preview, not an in-game input dialog.
