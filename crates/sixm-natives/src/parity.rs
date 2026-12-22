//! The natives parity list, `docs/sixm/natives.md`.

use crate::{declared, lua, plain, Database, FiveM, Native, CLIENT, SERVER, SHARED};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Client functions scripts can call that do nothing in the game yet, by the feature they belong to
/// (`Feature` in `crates/sixm-lua-client/src/host.rs`, turned off in `client/src/game/script_game.rs`),
/// with GTA VI natives that are named now and could do the work.
pub struct Off {
    pub what: &'static str,
    pub functions: &'static [&'static str],
    pub candidates: &'static [&'static str],
}

pub const OFF: &[Off] = &[
    Off {
        what: "Interiors: IPLs",
        functions: &["RequestIpl", "RemoveIpl", "IsIplActive"],
        candidates: &["REQUEST_IPL_HASH", "REMOVE_IPL", "IS_IPL_ACTIVE_HASH"],
    },
    Off {
        what: "Interiors: entity sets",
        functions: &["GetInteriorAtCoords", "ActivateInteriorEntitySet", "DeactivateInteriorEntitySet", "IsInteriorEntitySetActive", "RefreshInterior"],
        candidates: &["GET_INTERIOR_AT_COORDS", "ACTIVATE_INTERIOR_ENTITY_SET", "DEACTIVATE_INTERIOR_ENTITY_SET", "IS_INTERIOR_ENTITY_SET_ACTIVE", "REFRESH_INTERIOR"],
    },
    Off {
        what: "Doors",
        functions: &["AddDoorToSystem", "RemoveDoorFromSystem", "DoorSystemSetDoorState", "DoorSystemSetOpenRatio", "DoorSystemGetDoorState", "DoorSystemGetOpenRatio", "IsDoorRegisteredWithSystem"],
        candidates: &["GET_DOOR_FROM_ENTITY", "REQUEST_SET_DOOR_FLAGS", "SET_DOOR_OPEN_RATIO", "GET_DOOR_OPEN_RATIO", "IS_LOCKED_DOOR", "CLOSE_DOOR"],
    },
    Off {
        what: "Script fires",
        functions: &["StartScriptFire", "RemoveScriptFire"],
        candidates: &["START_SCRIPT_FIRE", "REMOVE_SCRIPT_FIRE"],
    },
    Off {
        what: "Particle effects",
        functions: &[
            "RequestNamedPtfxAsset", "HasNamedPtfxAssetLoaded", "RemoveNamedPtfxAsset", "UseParticleFxAsset",
            "UseParticleFxAssetNextCall", "StartParticleFxNonLoopedAtCoord", "StartParticleFxLoopedAtCoord", "StartParticleFxNonLoopedOnEntity",
            "StartParticleFxLoopedOnEntity", "StartParticleFxNonLoopedOnPedBone", "StartParticleFxLoopedOnPedBone",
            "StartNetworkedParticleFxNonLoopedAtCoord", "StartNetworkedParticleFxLoopedAtCoord", "StartNetworkedParticleFxNonLoopedOnEntity",
            "StartNetworkedParticleFxLoopedOnEntity", "StartNetworkedParticleFxNonLoopedOnPedBone", "StartNetworkedParticleFxLoopedOnEntityBone",
            "StopParticleFxLooped", "RemoveParticleFx", "DoesParticleFxLoopedExist",
        ],
        candidates: &["REQUEST_NAMED_PTFX_ASSET", "HAS_NAMED_PTFX_ASSET_LOADED", "USE_PARTICLE_FX_ASSET", "STOP_PARTICLE_FX_LOOPED", "REMOVE_PARTICLE_FX", "START_PARTICLE_FX_LOOPED_AT_COORD", "START_PARTICLE_FX_NON_LOOPED_AT_COORD"],
    },
    Off {
        what: "Animations",
        functions: &[
            "RequestAnimDict", "HasAnimDictLoaded", "RemoveAnimDict", "TaskPlayAnim", "TaskPlayAnimAdvanced", "StopAnimTask",
            "ClearPedTasks", "ClearPedTasksImmediately", "ClearPedSecondaryTask",
        ],
        candidates: &["TASK_PLAY_ANIM", "TASK_PLAY_ANIM_ADVANCED"],
    },
    Off {
        what: "Sounds",
        functions: &["PlaySound", "PlaySoundFrontend", "PlaySoundFromCoord", "PlaySoundFromEntity", "StopSound", "HasSoundFinished", "SetVariableOnSound"],
        candidates: &["PLAY_SOUND", "PLAY_SOUND_FRONTEND", "PLAY_SOUND_FROM_COORD", "PLAY_SOUND_FROM_ENTITY", "STOP_SOUND"],
    },
    Off {
        what: "GPS routes to blips",
        functions: &["SetBlipRoute", "SetBlipRouteColour"],
        candidates: &["SET_BLIP_ROUTE", "SET_BLIP_ROUTE_COLOUR"],
    },
    Off {
        what: "Mission trains",
        functions: &["CreateMissionTrain"],
        candidates: &["CREATE_MISSION_TRAIN"],
    },
    Off {
        what: "Scenario groups",
        functions: &["SetScenarioGroupEnabled"],
        candidates: &["SET_SCENARIO_GROUP_ENABLED"],
    },
    Off {
        what: "Spectating",
        functions: &["SixM.SpectatePlayer", "NetworkSetInSpectatorMode"],
        candidates: &["NETWORK_SET_IN_SPECTATOR_MODE"],
    },
];

/// A native the game client calls by hash: `const N_NAME: u64 = 0x…;`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Call {
    pub name: String,
    pub hash: u64,
    /// Path from `client/src/`, without a line so that edits elsewhere in the file don't age the list.
    pub file: String,
}

/// The `N_*` native hashes a client source file declares.
pub fn calls(file: &str, text: &str) -> Vec<Call> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let at = l.find("const N_").filter(|at| !l[..*at].contains("//"))?;
            let (name, rest) = l[at + "const N_".len()..].split_once(": u64 = 0x")?;
            let hex: String = rest.split(';').next()?.chars().filter(|c| *c != '_').collect();
            Some(Call { name: name.into(), hash: u64::from_str_radix(&hex, 16).ok()?, file: file.into() })
        })
        .collect()
}

fn code<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    names.into_iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ")
}

/// Whether every word of our name is in the database's (`SET_PED_DENSITY_THIS_FRAME` and
/// `SET_PED_DENSITY_MULTIPLIER_THIS_FRAME`; `BLOCK` and `BLOCKING`).
fn alike(ours: &str, theirs: &str) -> bool {
    let words: Vec<&str> = theirs.split('_').collect();
    ours.split('_').filter(|w| !w.is_empty()).all(|w| words.iter().any(|t| t.starts_with(w)))
}

/// How sure the name is, in the list's own words.
fn trust(n: &Native) -> &'static str {
    match n.confidence.as_str() {
        c if c.starts_with("verified") => "tested",
        "corroborated" => "fits the code layout",
        c if c.starts_with("inferred") => "inferred",
        "guide-order-conflict" => "doubtful",
        _ => "unchecked",
    }
}

pub fn generate(db: &Database, fivem: &FiveM, client_calls: &[Call]) -> String {
    // What Lua or JavaScript offers: the JavaScript typings, and what Lua has in its own form.
    let [shared, server, client] = [(SHARED, 0), (SERVER, 1), (CLIENT, 2)].map(|(dts, i)| {
        let mut names = declared(dts);
        names.extend([["GlobalState"].as_slice(), &[], &["LocalPlayer"]][i].iter().map(|n| n.to_string()));
        names.extend(lua::defined(&lua::generate(&lua::SIDES[i])).into_iter().filter(|n| !n.starts_with("Citizen.") && n.starts_with(|c: char| c.is_ascii_uppercase()) && !n.starts_with("StateBag.")));
        names
    });
    let client: BTreeSet<String> = client.union(&shared).cloned().collect();
    let server: BTreeSet<String> = server.union(&shared).cloned().collect();
    let off: BTreeSet<&str> = OFF.iter().flat_map(|o| o.functions.iter().copied()).collect();
    let by_name: BTreeMap<String, &Native> = db.natives.iter().map(|n| (plain(&n.name), n)).collect();
    let by_hash: BTreeMap<u64, &Native> = db.natives.iter().map(|n| (n.hash(), n)).collect();

    let mut o = String::from(
        "# Natives parity list\n\n\
         <!-- Generated by crates/sixm-natives. Do not edit: run `SIXM_UPDATE_GENERATED=1 cargo test -p sixm-natives`. -->\n\n\
         Which functions of FiveM's scripts SixM has, and which natives of GTA VI are named. The functions SixM has come\n\
         from its [typings](scripting.md#editor-typings), which tests compare with the running script engines. GTA VI's names\n\
         come from public databases ([sources and licences](../../crates/sixm-natives/data/README.md)).\n\n\
         A named native is a lead, not a feature. SixM scripts can call only the functions SixM has; there is no\n\
         `Citizen.InvokeNative`. Nothing in this list was verified in game by SixM.\n\n",
    );

    let has = |n: &str| (client.contains(n), server.contains(n));
    let common_client = fivem.common.iter().filter(|n| client.contains(*n)).count();
    let common_off = fivem.common.iter().filter(|n| off.contains(n.as_str())).count();
    let wanted: usize = fivem.functions.values().map(Vec::len).sum();
    let side_has = |n: &str, side: &str| if side == "client" { client.contains(n) } else { server.contains(n) };
    let offered: usize = fivem.functions.iter().map(|(n, sides)| sides.iter().filter(|s| side_has(n, s)).count()).sum();
    let _ = write!(
        o,
        "## Summary\n\n| What | Count |\n| --- | --- |\n\
         | Functions in SixM's client scripts | {} |\n| Functions in SixM's server scripts | {} |\n\
         | Natives common FiveM resources call, in SixM's client scripts | {common_client} of {} ({common_off} of them do nothing in the game yet) |\n\
         | FiveM's own functions, each counted once per side it runs on | {offered} of {wanted} |\n\
         | GTA VI natives with a name (build {}) | {} of {} |\n\n",
        client.len(), server.len(), fivem.common.len(), db.build, db.natives.len(), db.total,
    );

    o.push_str(
        "## Natives that common FiveM resources call\n\n\
         Picked by VI:MP from the client code of ESX, QBCore, ox and pma-voice. **Off** means scripts can call it, but the game\n\
         client doesn't carry it out yet. The GTA VI column names the native with the same name, if one is known:\n\
         *tested* and *fits the code layout* are its database's stronger grades; *inferred*, *unchecked* and *doubtful* names may be\n\
         wrong. The same name doesn't promise GTA V's arguments, and SixM may do the work another way.\n\n\
         | Native | Client | Server | GTA VI native |\n| --- | --- | --- | --- |\n",
    );
    let mut common: Vec<&String> = fivem.common.iter().collect();
    common.sort();
    for n in common {
        let (c, s) = has(n);
        let c = if off.contains(n.as_str()) { "Off" } else if c { "Yes" } else { "No" };
        let game = by_name.get(&plain(n)).map_or("Not named".into(), |g| format!("`{}` ({})", g.id, trust(g)));
        let _ = writeln!(o, "| `{n}` | {c} | {} | {game} |", if s { "Yes" } else { "No" });
    }

    o.push_str(
        "\n## FiveM's own functions SixM lacks\n\n\
         Functions FiveM adds to the game's natives. The names come from VI:MP's comparison, which leaves out 422 more that depend\n\
         on GTA V itself.\n\n",
    );
    for (side, title) in [("server", "Server"), ("client", "Client")] {
        let missing = fivem.functions.iter().filter(|(n, sides)| sides.iter().any(|s| s == side) && !side_has(n, side)).map(|(n, _)| n.as_str());
        let _ = write!(o, "**{title}:** {}.\n\n", code(missing));
    }

    o.push_str(
        "## Functions that are off in the game, and natives that could turn them on\n\n\
         Scripts can call these functions, but the game client doesn't carry them out on build 1.0.2.1. Animations work once a\n\
         tester sets `SIXM_NATIVE_TASK_PLAY_ANIM` ([animations](animations.md)). Test a candidate's arguments in game before\n\
         using it. Those marked *not named* still have to be found.\n\n\
         | Functions | Candidates |\n| --- | --- |\n",
    );
    for f in OFF {
        let c: Vec<String> = f.candidates.iter().map(|n| match by_name.get(&plain(n)) {
            Some(g) => format!("`{}` `{}({})`, {}", g.id, g.name, g.params.join(", "), trust(g)),
            None => format!("`{n}`, *not named*"),
        }).collect();
        let _ = writeln!(o, "| **{}**: {} | {} |", f.what, code(f.functions.iter().copied()), c.join("<br>"));
    }

    o.push_str(
        "\n## Hashes the game client uses under another name\n\n\
         The client calls natives by hash. The databases disagree with SixM's name for these, so check in game what each one does.\n\
         A hash the running game lacks does nothing, but one that means something else may do harm.\n\n\
         | SixM's name | Hash | Databases say | File |\n| --- | --- | --- | --- |\n",
    );
    let mut rows = BTreeSet::new();
    for c in client_calls {
        // `_D` and `_T` mark a second constant for one native.
        let name = c.name.trim_end_matches("_D").trim_end_matches("_T");
        // The SDK list is where many of SixM's names came from, and argonz describes handlers in its own words.
        let outside = |s: &str| !matches!(s, "argonz" | "sdk");
        let mut says: Vec<String> = Vec::new();
        if let Some(g) = by_hash.get(&c.hash) {
            let names = std::iter::once((&g.source, &g.name)).chain(&g.differ).filter(|(s, _)| outside(s)).map(|(_, n)| n.as_str());
            let names: Vec<&str> = names.collect();
            if names.iter().any(|n| alike(name, n)) {
                continue;
            }
            says.extend(names.iter().map(|n| format!("`{n}`")));
        }
        if let Some(g) = by_name.get(&plain(name)).filter(|g| g.hash() != c.hash && outside(&g.source)) {
            says.push(format!("this name is `{}`", g.id));
        }
        if !says.is_empty() {
            rows.insert(format!("| `{name}` | `0x{:016X}` | {} | `{}` |", c.hash, says.join(", "), c.file));
        }
    }
    for r in rows {
        o.push_str(&r);
        o.push('\n');
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_names_are_alike() {
        assert!(alike("SET_PED_DENSITY_THIS_FRAME", "SET_PED_DENSITY_MULTIPLIER_THIS_FRAME"));
        assert!(alike("TASK_INTIMIDATED", "_TASK_INTIMIDATED_2"));
        assert!(!alike("GET_PED_ARMOUR", "GET_PED_TO_PLAYER_WEAPON_DAMAGE_MODIFIER"));
    }

    #[test]
    fn reads_client_hashes() {
        let text = "    pub(super) const N_TASK_JUMP: u64 = 0xFB1F_984E_F51B_F79E;\n// const N_OLD: u64 = 0x1;\nconst N_X: u32 = 0x5;\n";
        assert_eq!(calls("a.rs", text), [Call { name: "TASK_JUMP".into(), hash: 0xFB1F_984E_F51B_F79E, file: "a.rs".into() }]);
    }
}
