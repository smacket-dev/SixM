# The engine's network-object layer

Whether RAGE's own network objects can be used in this build. They cannot, so SixM has its own sync.

## The network-object layer: not usable in GTA6.Xbox.v1.0.2.1 (exe PE ts 1794606036)

Checked 2026-12-07 with `tools/analysis/natdis.py` and plain string search on the plaintext image.
- **No names.** Zero hits for CNetObjPed, CNetObjVehicle, CNetObjPlayer, netSyncTree, CPedSyncTree, netBlender,
  netObjectMgr, CNetworkObjectMgr, netGameEvent, WEAPON_DAMAGE_EVENT, REQUEST_CONTROL_EVENT, GIVE_CONTROL_EVENT,
  GAME_CLOCK_EVENT, DataNode, rlSession, snSession. (A master build has few strings, so this alone proves little.)
- **The NETWORK script namespace is 80 natives** (GTA V has several hundred), and the entity ones are empty:
  NETWORK_GET_ENTITY_IS_NETWORKED (0x4C14A70) writes 0 and returns without reading its argument;
  NETWORK_REQUEST_CONTROL_OF_NETWORK_ID (0x4C152B0) does nothing; NETWORK_HAS_CONTROL_OF_NETWORK_ID,
  SET_NETWORK_ID_EXISTS_ON_ALL_MACHINES, NETWORK_UNREGISTER_NETWORKED_ENTITY and
  _NETWORK_GET_PLAYER_OWNER_OF_NETWORK_ID have the same shape (18 of the 80 call no game code at all).
- **The player ones are single-player constants:** NETWORK_IS_PLAYER_ACTIVE -> fn 0x6382F0 = `player == 0`;
  NETWORK_IS_PLAYER_INDEX_VALID -> fn 0x4C1DD70 = `index < 32`.
- Not checked: whether dead network code still sits in the image without any script entry. Nothing points to it.

**Decision:** rank 8 (drive the game's own clones and blenders, as Cfx does) is closed for this build. SixM
keeps its own sync: bodies, cars and ambient copies made and steered by the mod. Re-check on any newer game build.
