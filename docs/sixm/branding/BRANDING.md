# SixM branding

![SixM banner](banner.png)

**SixM**: "Six" for GTA VI, "M" for multiplayer. Written `SixM` (capital S and M, no space). The launcher is the
**SixM Launcher**. Releases are `SixM-<workspace version>-sixm.<n>.zip`, e.g. `SixM-0.0.91-sixm.1.zip`.

## The mark
A diagonal cut separates the tip of the 6 from its triangular base. Use white on a dark background. Set the mark about 25% taller than the lettering and leave a fifth of its width between the two.

**Never use** Rockstar's GTA VI logo (or a look-alike "VI" numeral in its gradient), the Pricedown font or other
Rockstar fonts, screenshots, key art or trailer frames. The SixM mark, lettering and banners are original artwork under
GPL-3.0-or-later. Name GTA VI only to say what SixM works with, and keep the trademark line and
"unofficial fan project" wherever the name appears in public.

## Pieces
| File | What it is |
|---|---|
| [logo.svg](logo.svg) | White split 6 on transparency. The renderer adds a rounded midnight tile for Windows icons. |
| [wordmark.svg](wordmark.svg) | Custom outlined lettering for dark backgrounds. |
| [brand.css](brand.css) | Shared sunset artwork and locally hosted Archivo type. |
| [nav-source.html](nav-source.html) → `launcher/assets/sixm-nav.png` | Skyline for the default launcher theme. |
| [banner-source.html](banner-source.html) → `banner.png` | README banner, 1920x600. |
| [social-source.html](social-source.html) → `social.png` | GitHub social preview, 1152x576 (repo Settings > Social preview). |
| `launcher/assets/sixm.png`, `sixm.ico` | Window and executable icons rendered from logo.svg. |
| [header-source.html](header-source.html) → `launcher/assets/sixm-header.png` | Transparent 780x248 logo and wordmark for the launcher. |
| [render.ps1](render.ps1) | Renders all of the above with headless Edge or Chrome. Rerun after changing a source. |
| [tools/sixm/Build-Release.ps1](../../../tools/sixm/Build-Release.ps1) | Builds `SixM-<v>-sixm.<n>.zip` with `SixM-Launcher.exe` and a release-notes draft. |

In the launcher, the name, links and theme live in [launcher/src/brand.rs](../../../launcher/src/brand.rs). The
wordmark is drawn in [launcher/src/gui_sixm.rs](../../../launcher/src/gui_sixm.rs).

Use [bay.jpg](../../../site/assets/bay.jpg) as the master landscape. The dashboard embeds it at build time. Copy it to `resources/loading-example/html/bay.jpg` for standalone use. Keep the [Archivo license](../../../site/assets/fonts/Archivo-OFL.txt) with the font. Run `pwsh -File docs/sixm/branding/render.ps1` from the repository root to refresh cards and icons.

## Wordmark
Use the SVG for display artwork. The launcher tints the transparent header with the active theme's text colour.

## Where the brand is applied
Every SixM screen uses the colours above and the split six:

| Screen | Source |
|---|---|
| Launcher | `launcher/src/brand.rs` (`SIXM` theme, the default) |
| F8 menu | `client/src/overlay/nametags/Main.hx` (`THEMES[0]`, the mark drawn in the header) and `client/src/game/menu.rs` (`sixm` theme, the default) |
| Form while joining | `crates/sixm-nui/src/card.html` (colours at the top) |
| Text box for scripts | `client/src/overlay/text_box.rs` (layout, mark) and `text_box_win.rs` (colours) |
| Player console | `client/src/overlay/console.rs` (layout) and `console_win.rs` (colours) |
| Client figures | `client/src/overlay/figures.rs` (layout) and `client/src/overlay/win.rs` (colours) |
| Rejoin panel | `client/src/overlay/rejoin.rs` (layout) and `client/src/overlay/win.rs` (colours, mark) |
| Web dashboard | `server/src/dashboard/web/` (mark and wordmark inline, trademark line in the footer) |
| Admin menu | `resources/[sixm]/adminmenu/html/` |
| Street race HUD | `resources/street-race/html/` |
| Example HUD and loading screen | `resources/hud-example/html/`, `resources/loading-example/html/`. Server owners replace these with their own look. |

Rebuild `tags.gfx` with `client/src/overlay/nametags/build.py` after changing Main.hx.

## Default colours
| Role | Hex |
|---|---|
| Midnight background | `#11131E` |
| Cards | `#191D2C` |
| Text | `#FFFFFF` |
| Secondary text | `#BDC1D1` |
| Highlights | `#FF8658` |
| Primary button with dark text | `#FF713B` on the button, `#1C1016` for text |
| Controls with white text | `#BA401C` |
| Success | `#6FE3C1` |
| Warning | `#FFC46B` |

The launcher's test `text_is_readable_in_every_theme` checks text contrast.
README badges pair slate labels with burnt orange (`#BA401C`) or blue-grey (`#35394D`).
