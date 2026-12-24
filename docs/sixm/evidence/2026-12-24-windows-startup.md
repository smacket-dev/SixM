# Windows protocol 31 startup, 2026-12-24

Tested the GNU x64 release build of `37816a1edcf0b0dd63d0c969acfa712c9cf08e1e`
with a separate VODKA 1.0.2.1 installation and copied saves. The SixM client
SHA-256 was `1CB9C356780B894378035F863E8A01DD439EBC4E7934537220DA1A214730707C`.
The local server enabled ambient sync, loading-example and hud-example.
The client used dedicated puppets, ambient peds, no overlay and no game-thread mode.

The launcher selected another installation. Starting the isolated executable
directly exposed Windows loader error 126. The GNU client imports
WebView2Loader.dll. Adding the Microsoft-signed x64 loader supplied with the
locked webview2-com-sys 0.39.1 dependency beside the isolated host executable
resolved the error. MSVC uses the static loader. Keep the MSVC requirement
for Windows release candidates.

The isolated client joined, started both resource scripts and received 8,756
snapshots. After about 15 minutes it still reported no world entry and zero
player states sent. A normal window close produced a clean departure on the
server and the server stopped with no players. No bot was added to this run.
Concurrent compiler processes and a temporary CPU affinity change make the
run unsuitable for performance comparison.

This covers startup and network delivery only. It gives no evidence of a
rendered page, input focus, movement or remote bodies. Repeat with an operator
at the game controls before counting any of Part B.
