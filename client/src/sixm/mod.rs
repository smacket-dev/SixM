//! SixM's additions to the client (VODKA support). Kept out of upstream's files so upstream syncs stay
//! simple; upstream code calls in here only at lines marked `// SixM:`.

#[cfg(windows)]
pub mod exit;
pub mod anim_clip; // v0.2: the game's settings for a scripted animation (protocol 13)
pub mod addons; // v0.5: whether the server's add-on vehicles, maps and clothing are loaded
pub mod assets; // v0.4: resource files and streamed assets over HTTP
pub mod pause;
pub mod profile;
pub mod game_bridge; // v0.4: client scripts <-> game thread
pub mod scripts; // v0.4: the server's client scripts
pub mod host; // v0.1: what the game runs on: VODKA, larp and later ones (protocol 29)
pub mod input; // v0.4: keys and pads for script key mappings
pub mod map_rules; // v0.2: what the game side of map state, doors and script fires decides
pub mod sight; // v0.4: whom a wall hides, for gamer tags
pub mod dents; // v0.2: which dents fit a vehicle (protocol 38)
pub mod boom; // v0.4: which explosions are ours to tell, and who is kept from others'
pub mod throws; // v0.4: other players' grenades and rockets in flight
pub mod steer; // v0.2: how the game side moves the network entities other players own
pub mod mods; // v0.5: the mod list for servers with a client mod policy (protocol 19)
pub mod names;
pub mod nui; // v0.5: browser UI (WebView2)
pub mod streaming;
#[cfg(windows)]
pub mod capture; // v0.6: screenshots a server operator asked for
pub mod console; // v0.4: the player's console: typed commands, binds
pub mod perf; // v0.4: resmon, netgraph and frame time figures
pub mod crash; // v0.6: local crash reports, sent only with consent
pub mod uploads; // v0.6: screenshots and crash reports to the server's asset port
pub mod voice; // v0.3: proximity voice (protocol 9)
