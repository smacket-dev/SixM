# Translation example

Enable this original resource with `ensure localization`. It isn't started automatically.

## On the server

Try `sixm_translation_preview es help` in the local server console (or the dashboard console as a host allowed
`command.sixm_translation_preview`; never as a player): `Pídele ayuda al anfitrión`.

Lua can call `exports.localization:translate('help', 'es-MX')`; JavaScript can
call `exports.localization.translate('help', 'es-MX')`. The preferred locale is
an explicit argument, not collected from a player. The lookup tries the exact
locale, its two-letter language, then the operator-configured default and its
base language. Set `sixm_localeDefault` to `en`, `es`, or `es-MX` before starting
the resource; unknown defaults use English. Missing entries return the optional
caller fallback, then the key. Invalid keys return the valid caller fallback or nil.

## On the client

Client scripts call `exports.localization:translate('help')`, or with a fallback text as second argument. The
language is the one the player's game is set to, or Windows' while the game's isn't known
(`GetCurrentLanguage`). `exports.localization:language()` returns it as a tag such as `es-mx`. Text that isn't
translated into it comes in English, or in `sixm_localeDefault` if the operator replicates it with `setr`. The
player's language stays on the player's PC: nothing is sent to the server.

## Bundles

Both sides read only the three bundled files from the resource's own folder. The server reads them once per start. Players
download them, and the client looks again at most once a second until all three are there. Each is a JSON object of at most
8 KiB, 128 ASCII keys and 256 UTF-8 bytes per nonempty string without ASCII control characters. A missing, oversized or invalid
bundle is ignored; other bundles keep working. Locale tags are two ASCII letters or two-letter language plus
two-letter region, case-insensitive. Restart the resource to reload its bundles and default.

Tests: `cargo test --locked -p sixm-lua --test localization` runs the server part in the real Manager with Lua and
QuickJS consumers, and `cargo test --locked -p sixm-lua-client --test textbox` the client part against the mock
game. Not verified in game.
