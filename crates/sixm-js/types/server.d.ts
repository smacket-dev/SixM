// SixM JavaScript and TypeScript typings for server scripts (and shared scripts on the server).
/// <reference path="./shared.d.ts" />

/** Sends `eventName` to player `target` (a server ID), or to everyone with -1. */
declare function emitNet(eventName: string, target: number | string, ...args: SixMValue[]): void;
declare function TriggerClientEvent(eventName: string, target: number | string, ...args: SixMValue[]): void;
/** Sends up to 4 MiB of arguments little by little, `bps` bytes a second to each player (0 or less: 25000). Returns the event's id. */
declare function TriggerLatentClientEvent(eventName: string, target: number | string, bps: number, ...args: SixMValue[]): number;
declare function RegisterServerEvent(eventName: string, callback?: (...args: any[]) => void): void;

/** Server-only connection check; a returned Promise is not awaited. */
interface SixMConnectingDeferrals {
    defer(): void;
    update(text: string): void;
    done(reason?: string): void;
    /** Shows an Adaptive Card (an object or its JSON). `callback` gets each answer, and the JSON it came as. */
    presentCard(card: object | string, callback?: (data: Record<string, any>, rawData: string) => void): void;
    handover(data: Record<string, SixMValue> | SixMValue[]): void;
}
type SixMConnectingHandler = (name: string, setKickReason: (reason: string) => void, deferrals: SixMConnectingDeferrals) => void;
declare function on(eventName: 'playerConnecting', callback: SixMConnectingHandler): SixMConnectingHandler;
declare function addEventListener(eventName: 'playerConnecting', callback: SixMConnectingHandler): SixMConnectingHandler;
declare function AddEventHandler(eventName: 'playerConnecting', callback: SixMConnectingHandler): SixMConnectingHandler;

// Convars (docs/sixm/console.md). The last write decides who may read the convar.
/** As the console's `set`: only the server's scripts read it. */
declare function SetConvar(name: string, value: string): void;
/** As `setr`: clients' scripts may read it too. Never for secrets. */
declare function SetConvarReplicated(name: string, value: string): void;
/** As `sets`: part of the server's public details. Never for secrets. */
declare function SetConvarServerInfo(name: string, value: string): void;
/** `sets gametype` and `sets mapname`: what the server says it plays. */
declare function SetGameType(gametypeName: string): void;
declare function SetMapName(mapName: string): void;
/** As the console's `start` and `stop`. False if there is no such resource. */
declare function StartResource(resourceName: string): boolean;
declare function StopResource(resourceName: string): boolean;
/** The full path of a resource's folder, for `io` and `fs` (docs/sixm/files.md). Null if there is no such resource. */
declare function GetResourcePath(resourceName: string): string | null;

// Players.
/** Connected players' server IDs, as strings. */
declare function getPlayers(): string[];
declare function GetPlayers(): string[];
declare function GetPlayerIdentifiers(player: number | string): string[];
declare function GetNumPlayerIdentifiers(player: number | string): number;
declare function GetPlayerIdentifier(player: number | string, index: number): string | null;
declare function GetPlayerIdentifierByType(player: number | string, identifierType: string): string | null;
/** Whole seconds since the player joined. */
declare function GetPlayerTimeOnline(player: number | string): number;
declare function DropPlayer(player: number | string, reason?: string): void;
/** SixM v0.3: data scripts gave `deferrals.handover` while the player connected (docs/sixm/joining.md). */
declare function GetPlayerHandoverData(player: number | string): Record<string, unknown>;

/** SixM extension: commit 1–16 own-resource string sets or false deletes. Unix/private stores only; throws on refusal. */
declare function SixMCommitResourceKvpBatch(changes: readonly (readonly [key: string, value: string | false])[]): true;

// Entities, routing buckets.
declare function GetHashKey(name: string): number;
/** Handles of the vehicles, peds (players' included) or objects the server's scripts know, not of traffic. */
declare function GetAllVehicles(): number[];
declare function GetAllPeds(): number[];
declare function GetAllObjects(): number[];
declare function CreateVehicle(model: number | string, x: number, y: number, z: number, heading: number, isNetwork: boolean, netMissionEntity: boolean): number;
declare function CreatePed(pedType: number, model: number | string, x: number, y: number, z: number, heading: number, isNetwork: boolean, bScriptHostPed: boolean): number;
declare function CreateObject(model: number | string, x: number, y: number, z: number, isNetwork: boolean, netMissionEntity: boolean, doorFlag: boolean): number;
declare function CreateObjectNoOffset(model: number | string, x: number, y: number, z: number, isNetwork: boolean, netMissionEntity: boolean, doorFlag: boolean): number;
declare function DeleteEntity(entity: number): void;
/** The state bag of an entity a server script created. Use its handle, not a network ID or a player's ped. */
declare function Entity(handle: number): { state: StateBag };
/** SixM extension. True means queued, not accepted; null deletes an own live server-script entity key. */
declare function SixMQueueOwnedEntityStateScalar(handle: number, key: string, value: boolean | number | string | null, replicated?: boolean): boolean;
declare function GetEntityType(entity: number): number;
declare function SetEntityHeading(entity: number, heading: number): void;
// SixM v0.4 (protocol 31): on a player's ped, that player's own game does these (docs/sixm/player-control.md).
/** Holds a player's ped where it is. */
declare function FreezeEntityPosition(entity: number, toggle: boolean): void;
declare function IsEntityPositionFrozen(entity: number): boolean;
/** Metres a second, at most 500. */
declare function SetEntityVelocity(entity: number, x: number, y: number, z: number): void;
declare function SetPlayerModel(player: number | string, model: number | string): void;
// SixM (protocol 35): on a player's ped only, by the entries of SixM.RegisterClothing (docs/sixm/clothing.md).
declare function SetPedComponentVariation(ped: number, componentId: number, drawableId: number, textureId: number, paletteId: number): void;
declare function SetPedPropIndex(ped: number, componentId: number, drawableId: number, textureId: number, attach: boolean): void;
declare function ClearPedProp(ped: number, propId: number): void;
/** Gives the player's own clothes back. */
declare function SetPedDefaultComponentVariation(ped: number): void;
declare function SetPlayerControl(player: number | string, bHasControl: boolean, flags: number): void;
/** Seat -1 is the driver's, 0 the front passenger's. */
declare function TaskWarpPedIntoVehicle(ped: number, vehicle: number, seatIndex: number): void;
declare function SetPedIntoVehicle(ped: number, vehicle: number, seatIndex: number): void;
/** Vehicle 0: whatever the player sits in. */
declare function TaskLeaveVehicle(ped: number, vehicle: number, flags: number): void;
/** The script-made vehicle a player sits in (0: none), or with lastVehicle the last one. */
declare function GetVehiclePedIsIn(ped: number, lastVehicle: boolean): number;
declare function NetworkGetEntityOwner(entity: number): number;
declare function NetworkGetNetworkIdFromEntity(entity: number): number;
declare function NetworkGetEntityFromNetworkId(netId: number): number;
declare function GetEntityHealth(entity: number): number;
declare function GetEntityMaxHealth(entity: number): number;
declare function GetPedArmour(ped: number): number;
declare function SetPedArmour(ped: number, amount: number): void;
/** SixM v0.6: a living player's health, 1..200 (the server holds health). */
declare function SetEntityHealth(ped: number, health: number): void;
/** SixM v0.6: whether the player holds the ACE object (roles, groups, identifiers; deny wins). */
declare function IsPlayerAceAllowed(player: number | string, object: string): boolean;
/** Whether a principal (`group.admin`, `identifier.sixm:...`, `player.3`, `resource.shop`) is allowed the ACE object. */
declare function IsPrincipalAceAllowed(principal: string, object: string): boolean;
/** Whether this resource itself (`resource.<name>`) is allowed the ACE object. */
declare function IsAceAllowed(object: string): boolean;
declare function GetSelectedPedWeapon(ped: number): number;
declare function GiveWeaponToPed(ped: number, weapon: number | string, ammo: number, isHidden: boolean, equipNow: boolean): void;
declare function RemoveWeaponFromPed(ped: number, weapon: number | string): void;
declare function RemoveAllPedWeapons(ped: number, p1?: boolean): void;
declare function SetPedAmmo(ped: number, weapon: number | string, ammo: number): void;
declare function GetPedSourceOfDeath(ped: number): number;
declare function GetPedCauseOfDeath(ped: number): number;
declare function GetEntityRoutingBucket(entity: number): number;
/** What the server makes always stays until it is deleted: mode 2, KeepEntity. */
declare function SetEntityOrphanMode(entity: number, orphanMode: number): void;
declare function GetEntityOrphanMode(entity: number): number;
declare function SetEntityRoutingBucket(entity: number, bucket: number): void;
declare function GetPlayerRoutingBucket(player: number | string): number;
declare function SetPlayerRoutingBucket(player: number | string, bucket: number): void;
declare function SetRoutingBucketEntityLockdownMode(bucket: number, mode: 'strict' | 'relaxed' | 'inactive'): void;
// SixM v0.2 (protocol 12): interiors and map state per routing bucket, given to every player of the bucket.
// Setters return false when the bucket holds as many as it may, or (doors) when there is no such door.
declare function SetRoutingBucketIpl(bucket: number, iplName: string, active: boolean): boolean;
declare function ClearRoutingBucketIpl(bucket: number, iplName: string): boolean;
declare function IsRoutingBucketIplActive(bucket: number, iplName: string): boolean;
declare function GetRoutingBucketIpls(bucket: number): Record<string, boolean>;
declare function SetRoutingBucketInteriorEntitySet(bucket: number, x: number, y: number, z: number, entitySetName: string, active: boolean): boolean;
declare function ClearRoutingBucketInteriorEntitySet(bucket: number, x: number, y: number, z: number, entitySetName: string): boolean;
declare function IsRoutingBucketInteriorEntitySetActive(bucket: number, x: number, y: number, z: number, entitySetName: string): boolean;
/** `doorHash`: the script's own number for the door, or a name hashed like GetHashKey. */
declare function AddRoutingBucketDoor(bucket: number, doorHash: number | string, modelHash: number | string, x: number, y: number, z: number): boolean;
declare function RemoveRoutingBucketDoor(bucket: number, doorHash: number | string): boolean;
/** DoorSystemSetDoorState's states: 0 unlocked, 1 locked, 2 locked until out of area, 3-6 forced this frame. */
declare function SetRoutingBucketDoorState(bucket: number, doorHash: number | string, state: 0 | 1 | 2 | 3 | 4 | 5 | 6): boolean;
declare function SetRoutingBucketDoorOpenRatio(bucket: number, doorHash: number | string, ratio: number | null): boolean;
declare function IsRoutingBucketDoorRegistered(bucket: number, doorHash: number | string): boolean;
/** -1 if the bucket has no such door. */
declare function GetRoutingBucketDoorState(bucket: number, doorHash: number | string): number;
declare function GetRoutingBucketDoorOpenRatio(bucket: number, doorHash: number | string): number;

// SixM v0.2 (protocol 26): pickups the server holds (docs/sixm/pickups.md).
/**
 * Makes a pickup in routing bucket 0 and returns its handle, 0 when the bucket is full. The server gives the
 * weapon, ammo, health or armour its type names (PICKUP_WEAPON_PISTOL); any other type gives nothing and is for
 * scripts (`sixm:pickupCollected`). `value` 0 or less: the type's default. `modelHash` 0: no prop. */
declare function CreatePickup(pickupHash: number | string, posX: number, posY: number, posZ: number, p4: number, value: number, p6: boolean, modelHash: number | string): number;
/** Only rotZ shows; the flags do nothing yet. */
declare function CreatePickupRotate(pickupHash: number | string, posX: number, posY: number, posZ: number, rotX: number, rotY: number, rotZ: number, flag: number, amount: number, p9: number, p10: boolean, modelHash: number | string): number;
/** Gone for good once collected. */
declare function CreateAmbientPickup(pickupHash: number | string, posX: number, posY: number, posZ: number, flags: number, value: number, modelHash: number | string, returnHandle: boolean, p8: boolean): number;
declare function RemovePickup(pickup: number): void;
declare function RemoveAllPickupsOfType(pickupHash: number | string): void;
declare function DoesPickupExist(pickup: number): boolean;
/** True from the moment a player has it until it comes back. */
declare function HasPickupBeenCollected(pickup: number): boolean;
declare function GetPickupCoords(pickup: number): number[];
/** Milliseconds after it was collected; 0 or less: it stays away (the default). */
declare function SetPickupRegenerationTime(pickup: number, duration: number): void;
declare function ForcePickupRegenerate(pickup: number): void;
/** The weapon a pickup type gives, 0 for none. */
declare function GetWeaponTypeFromPickupType(pickupHash: number | string): number;
/** SixM: what it gives. `ammo` without a weapon is for the one in hand. */
declare function SetPickupReward(pickup: number, reward: string, amount?: number, weaponHash?: number | string): boolean;
/** SixM: how near a player must come, 0.1 to 50 metres (2 by default). */
declare function SetPickupCollectionRadius(pickup: number, radius: number): boolean;
declare function SetPickupRoutingBucket(pickup: number, bucket: number): boolean;
declare function GetPickupRoutingBucket(pickup: number): number;
/** SixM v0.2: off stops every player's game in the bucket from making NPCs and traffic. */
declare function SetRoutingBucketPopulationEnabled(bucket: number, mode: boolean): void;
/** FiveM's ePopulationType: 2 parked, 4 scenario, 5 ambient (in entityCreating), 7 script entities, else 0. */
declare function GetEntityPopulationType(entity: number): number;

// SixM v0.4: HTTP (docs/sixm/http.md).
/** Response headers, names in lowercase. */
type SixMHttpHeaders = { [name: string]: string };
interface SixMHttpOptions {
    /** Follow redirects (default true). */
    followLocation?: boolean;
    /** SixM: the time limit in milliseconds (default 15000, at most 30000). */
    timeout?: number;
}
/**
 * Sends a request in the background; `callback` runs on a later server tick. `status` is 0 when no
 * answer came (refused by the allowlist or the private-address guard, timed out, unreachable), with the
 * reason in `errorData`. A 4xx or 5xx answer has no `body`; its body is `errorData`. Returns the request's id.
 */
declare function PerformHttpRequest(
    url: string,
    callback: ((status: number, body: string | null, headers: SixMHttpHeaders, errorData: string | null) => void) | null,
    method?: string,
    data?: string | object,
    headers?: { [name: string]: string | number },
    options?: SixMHttpOptions,
): number;
/** SixM: PerformHttpRequest as a promise of `[status, body, headers, errorData]`. */
declare function PerformHttpRequestAwait(url: string, method?: string, data?: string | object, headers?: { [name: string]: string | number }, options?: SixMHttpOptions): Promise<[number, string | null, SixMHttpHeaders, string | null]>;
interface SixMHttpRequest {
    method: string;
    /** The path after /<resource>, with the query string. */
    path: string;
    headers: { [name: string]: string };
    address: string;
    body: string;
    setDataHandler(cb: (data: string) => void): void;
}
interface SixMHttpResponse {
    writeHead(status: number, headers?: { [name: string]: string | number }): void;
    setHeader(name: string, value: string | number): void;
    setStatus(status: number): void;
    write(data: string): void;
    send(data?: string | object): void;
    end(data?: string | object): void;
}
/** Serves http://127.0.0.1:<health_port>/<resource>/... when the server's http_handlers setting is on. Pass null to stop. */
declare function SetHttpHandler(handler: ((req: SixMHttpRequest, res: SixMHttpResponse) => void) | null): void;
/** One thing a ped wears: a GTA VI item and its variant, as hashes. */
interface SixMOutfitItem { item: number; variant: number }
/** An item as scripts may write it: the hash, its name, or "0x..." in hexadecimal. Without a variant it gets the item's plain one. */
type SixMOutfitInput = Array<{ item: number | string; variant?: number | string }>;
/** What one of FiveM's clothing numbers stands for (docs/sixm/clothing.md). Leave texture or model out for any; no items means nothing is worn there. */
interface SixMClothingEntry { component?: number; prop?: number; drawable: number; texture?: number; model?: number | string; items: SixMOutfitInput }
/** SixM v0.6: a player on record (docs/sixm/player-records.md). `source` is the server ID of one who is here. */
interface SixMFoundPlayer { identifier: string; name: string; source?: number; lastVisit: number; playTime: number; notes: number; warnings: number; kicks: number; bans: number; banned: boolean }
/** SixM v0.6: a note, warning, kick or ban. `expiration` is a ban's end, or false. */
interface SixMPlayerAction { id: string; type: 'note' | 'warn' | 'kick' | 'ban'; timestamp: number; author: string; reason: string; expiration?: number | false; confirmed?: boolean; revoked: boolean; revokedBy?: string; state: string }
interface SixMPlayerRecord extends SixMFoundPlayer { names: string[]; firstVisit: number; visits: number; actions: SixMPlayerAction[] }
declare namespace SixM {
    /** SixM (protocol 38): the parts fitted to a vehicle, as the game's hashes; null while not known. */
    function GetVehicleParts(vehicle: number): number[] | null;
    /** SixM (protocol 38): fits exactly these parts. */
    function SetVehicleParts(vehicle: number, parts: number[]): void;
    /** SixM (protocol 38): a vehicle's damage, parts, plate, dents and fuel as plain data, for a garage to store. */
    function GetVehicleProperties(vehicle: number): SixMVehicleProperties | null;
    function SetVehicleProperties(vehicle: number, properties: SixMVehicleProperties): void;
    /** SixM (protocol 35): what a player wears, null while unknown, and whether the server holds it. */
    function GetPlayerOutfit(player: number | string): [SixMOutfitItem[] | null, boolean];
    /** SixM (protocol 35): dresses a player (at most 64 items). The server holds it: others and late joiners see it, and it comes back after a respawn or a model change. False when the player is gone. */
    function SetPlayerOutfit(player: number | string, outfit: SixMOutfitInput): boolean;
    /** SixM (protocol 35): lets go of it; the player gets their own clothes back. */
    function ResetPlayerOutfit(player: number | string): boolean;
    /** SixM: says what FiveM's component, drawable and texture numbers stand for in GTA VI. Replaces this resource's earlier entries. */
    function RegisterClothing(entries: SixMClothingEntry[]): void;
    /** How far a latent event of this side is: the slowest receiver's bytes, the payload's size and how many players still get it. Null once it is over (sent, cancelled or its receivers left). */
    function GetLatentEventProgress(id: number): { sent: number; total: number; players: number } | null;
    /** Stops one of this resource's latent events; receivers drop what they have. False if it was already over. */
    function CancelLatentEvent(id: number): boolean;
    /** Sends to the connected members of bucket (0–255) at server dispatch time. */
    function TriggerBucketClientEvent(bucket: number, eventName: string, ...args: SixMValue[]): void;
    /** Used by PerformHttpRequest; call that instead. */
    function HttpRequest(request: { url: string; method?: string; data?: string | null; headers?: object | null; followLocation?: boolean; timeout?: number | null }): number;
    /** Used by SetHttpHandler; call that instead. */
    function HttpHandler(on: boolean): void;
    /** Used by SetHttpHandler; call that instead. */
    function HttpRespond(id: number, status: number, headers: object | null, body: string): boolean;
    /** Used by the stock resource oxmysql; use MySQL instead (docs/sixm/database.md). `kind` is query, single, scalar, insert, update, prepare, rawExecute or transaction. */
    function DatabaseQuery(kind: string, sql: string | object, params?: any, callback?: ((value: any, error: string | null) => void) | null, loud?: boolean, caller?: string | null): number;
    /** Used by SixM.DatabaseQuery. */
    function DatabaseSubmit(kind: string, sql: string | object, params?: any, loud?: boolean, caller?: string | null): number;
    /** Whether the database in mysql_connection_string answers. `off`: there is none. */
    function DatabaseState(): 'ready' | 'connecting' | 'off';
    /** SixM v0.6: one record in the server's audit log under this resource's name. False when too many are pending. */
    function AuditLog(player: number | string, action: string, outcome?: 'ok' | 'denied' | 'failed', detail?: string): boolean;
    /** SixM v0.6: players on record by a part of a name they used, the start of their identifier or an action's id; without a query, the last to have been here. Times are Unix seconds, play time is in seconds. Null without the ACE command.player.find. */
    function FindPlayers(query?: string, limit?: number): SixMFoundPlayer[] | null;
    /** SixM v0.6: everything on record of a player, by server ID or identifier. Null when there is nothing, or without the ACE command.player.show. */
    function GetPlayerRecord(player: number | string): SixMPlayerRecord | null;
    /** SixM v0.6: who asks for a place on the allowlist. Null without the ACE command.allowlist.requests. */
    function GetAllowlistRequests(): { code: string; name: string; identifier: string; timestamp: number }[] | null;
    /** SixM v0.6: a note for moderators; the player doesn't see it. False without the ACE command.player.note. */
    function AddPlayerNote(player: number | string, text: string, author?: string): boolean;
    /** SixM v0.6: a warning the player has to confirm, now or at their next visit. False without the ACE command.player.warn. */
    function WarnPlayer(player: number | string, reason: string, author?: string): boolean;
    /** SixM v0.6: DropPlayer that goes on the player's record. False without the ACE command.clientkick. */
    function KickPlayer(player: number | string, reason?: string, author?: string): boolean;
    /** SixM v0.6: a ban by the server's own ban list; length is perm, or 30m, 12h, 7d or 2w. False without the ACE command.ban. */
    function BanPlayer(player: number | string, length: string, reason?: string, author?: string): boolean;
    /** SixM v0.6: takes back a note, warning, kick or ban by its id. A ban is lifted, which needs command.unban too. False without the ACE command.player.undo. */
    function UndoPlayerAction(actionId: string, author?: string): boolean;
    /** SixM v0.6: puts who asked with this code on the allowlist, or refuses them. False without the ACE command.allowlist.requests. */
    function AnswerAllowlistRequest(code: string, accept: boolean, author?: string): boolean;
    /** SixM v0.6: brings a dead player back where they are, at full health. */
    function RevivePlayer(player: number | string): void;
    /** SixM v0.6: the cheat checks ignore the player's speed and teleports for up to 60 s (0 ends it). */
    function ExemptPlayerMovement(player: number | string, seconds: number): boolean;
    /** SixM: keeps a vehicle, ped or object this resource created across server restarts, under a name of its own: saving another entity under the same name deletes the one it named. False when it can't be saved (the log says why). */
    function SaveEntity(entity: number, key: string): boolean;
    /** SixM: the entity saved under `key`, or 0. After a restart it is there before the resource's scripts run; wait for DoesEntityExist before reading it. */
    function GetSavedEntity(key: string): number;
    /** SixM: this resource's saved entities by key. */
    function GetSavedEntities(): Record<string, number>;
    /** SixM: stops saving an entity, named by its key or handle. The entity stays until its resource stops. */
    function ForgetEntity(entityOrKey: number | string): boolean;
    /** SixM v0.2 (protocol 25): hashes of the long guns a player shows on its back. */
    function GetPlayerBackWeapons(player: number | string): number[];
    /** SixM v0.2 (protocol 18): AddExplosion, StartScriptFire and StopFireInRange in another routing bucket. */
    function AddExplosionInBucket(bucket: number, x: number, y: number, z: number, explosionType: number, damageScale: number, isAudible: boolean, isInvisible: boolean, cameraShake: number): void;
    function StartScriptFireInBucket(bucket: number, x: number, y: number, z: number, maxChildren: number, isGasFire: boolean): number;
    function StopFireInRangeInBucket(bucket: number, x: number, y: number, z: number, radius: number): void;
}

// SixM v0.2 (protocol 18): explosions and fires from the server, in routing bucket 0 (an owned explosion: the
// owner's bucket). FiveM has these as client natives only; every player in the bucket sees them.
declare function AddExplosion(x: number, y: number, z: number, explosionType: number, damageScale: number, isAudible: boolean, isInvisible: boolean, cameraShake: number): void;
/** `ped` must be a player's ped (GetPlayerPed). */
declare function AddOwnedExplosion(ped: number, x: number, y: number, z: number, explosionType: number, damageScale: number, isAudible: boolean, isInvisible: boolean, cameraShake: number): void;
declare function StartScriptFire(x: number, y: number, z: number, maxChildren: number, isGasFire: boolean): number;
declare function RemoveScriptFire(fireHandle: number): void;
declare function StopFireInRange(x: number, y: number, z: number, radius: number): void;

/** Server receipt snapshot for the latest script-pump tick; not verified physical position. */
declare function GetPlayerPositionObservation(player: number | string): {
    bucket: number;
    epoch: string;
    position?: [number, number, number];
    ageUs?: number;
    receiptSeq?: number;
    receivedAtUs?: number;
} | null;

/** Number of matching manifest values of an active server resource; zero if unavailable. */
declare function GetNumResourceMetadata(resourceName: string, key: string): number;
/** Zero-based active manifest value, or null if unavailable. */
declare function GetResourceMetadata(resourceName: string, key: string, index: number): string | null;

// SixM v0.3 (protocol 9): voice (docs/sixm/voice.md). The server owns channels: a non-spatial channel's
// members hear each other anywhere in their routing bucket, a spatial one's within maxDistance.
/** Mode 0 non-spatial, 1 spatial, 2 custom (treated as non-spatial), 3 temporary spatial. Returns the channel id, or 65535. */
declare function CreateVoiceChannel(mode: 0 | 1 | 2 | 3, maxDistance: number): number;
declare function DeleteVoiceChannel(channel: number): boolean;
/** Adding a member again resets its muted and deaf state. Players leave every channel when they disconnect. */
declare function AddPlayerToVoiceChannel(channel: number, player: number | string): boolean;
declare function RemovePlayerFromVoiceChannel(channel: number, player: number | string): boolean;
/** A muted member can hear but not speak in this channel. */
declare function SetPlayerMutedInVoiceChannel(channel: number, player: number | string, muted: boolean): boolean;
/** A deaf member can speak but not hear in this channel. */
declare function SetPlayerDeafInVoiceChannel(channel: number, player: number | string, deaf: boolean): boolean;
/** Mutes a player's voice for everyone on the server. */
declare function MumbleSetPlayerMuted(player: number | string, toggle: boolean): void;
declare function MumbleIsPlayerMuted(player: number | string): boolean;
/** Legacy; SixM's client channels need no creation. */
declare function MumbleCreateChannel(id: number): void;

// SixM v0.2 (protocol 13): animations, scenarios and attachments on a player's ped or a server entity. Everyone in
// the routing bucket sees them, players who arrive later too.
declare function TaskPlayAnim(ped: number, dict: string, name: string, blendIn: number, blendOut: number, duration: number, flag: number, playbackRate: number, lockX: boolean, lockY: boolean, lockZ: boolean): void;
declare function StopAnimTask(ped: number, dict: string, name: string, blendOut: number): void;
declare function ClearPedTasks(ped: number): void;
declare function ClearPedTasksImmediately(ped: number): void;
declare function ClearPedSecondaryTask(ped: number): void;
declare function TaskStartScenarioInPlace(ped: number, name: string, timeToLeave: number, playEnterAnim: boolean): void;
declare function SetEntityCoords(entity: number, x: number, y: number, z: number, ...rest: any[]): void;
declare function TaskStartScenarioAtPosition(ped: number, name: string, x: number, y: number, z: number, heading: number, duration: number, sittingScenario: boolean, teleport: boolean): void;
declare function AttachEntityToEntity(entity1: number, entity2: number, boneIndex: number, xPos: number, yPos: number, zPos: number, xRot: number, yRot: number, zRot: number, p9: boolean, useSoftPinning: boolean, collision: boolean, isPed: boolean, vertexIndex: number, fixedRot: boolean): void;
declare function DetachEntity(entity: number, dynamic: boolean, collision: boolean): void;
// SixM v0.2 (protocol 17): wanted levels and police. The server holds every player's level, capped at its routing
// bucket's maximum. The bucket argument is SixM's (default 0): the rules apply to every player in that bucket.
declare function SetPlayerWantedLevel(player: number | string, wantedLevel: number, delayedResponse: boolean): void;
declare function ClearPlayerWantedLevel(player: number | string): void;
declare function GetPlayerWantedLevel(player: number | string): number;
declare function IsPlayerWantedLevelGreater(player: number | string, wantedLevel: number): boolean;
/** 0..6, for every player in `bucket` (default 0). */
declare function SetMaxWantedLevel(maxWantedLevel: number, bucket?: number): void;
declare function GetMaxWantedLevel(bucket?: number): number;
/** FiveM's dispatch service numbers 1..15; GTA VI's police come or not on service 1 (police automobile). */
/** SixM extra: FiveM's client `EnableDispatchService`, for a routing bucket (default 0). */
declare function EnableDispatchService(dispatchService: number, toggle: boolean, bucket?: number): void;
/** Alias of `EnableDispatchService`. */
declare function SetDispatchServiceActive(dispatchService: number, toggle: boolean, bucket?: number): void;
/** SixM extra. */
declare function IsDispatchServiceActive(dispatchService: number, bucket?: number): boolean;
// SixM v0.2 (protocol 11): boats, aircraft and trains, as the vehicle's owner (or CreateVehicleServerSetter) reported them.
declare function CreateVehicleServerSetter(model: number | string, type: 'automobile' | 'bike' | 'boat' | 'heli' | 'plane' | 'submarine' | 'trailer' | 'train', x: number, y: number, z: number, heading: number): number;
declare function GetVehicleType(vehicle: number): string | undefined;
/** 0 deployed, 1 closing, 2 opening, 3 retracted, 4 broken. */
declare function GetLandingGearState(vehicle: number): number;
declare function GetIsVehicleEngineRunning(vehicle: number): boolean;
/** SixM v0.2 (protocol 25): the siren's lights flash. */
declare function IsVehicleSirenOn(vehicle: number): boolean;
/** The siren is on and makes its sound. */
declare function IsVehicleSirenAudioOn(vehicle: number): boolean;
/** Whether the vehicle is known, then lights and high beams as 1 or 0. */
declare function GetVehicleLightsState(vehicle: number): [boolean, number, number];
/** 0 none, 1 left, 2 right, 3 both. */
declare function GetVehicleIndicatorLights(vehicle: number): number;
declare function GetHeliMainRotorHealth(vehicle: number): number;
declare function GetHeliTailRotorHealth(vehicle: number): number;
declare function GetHeliRearRotorHealth(vehicle: number): number;
declare function IsHeliTailBoomBroken(vehicle: number): boolean;
/** SixM: rotor or propeller speed, 0..1. */
declare function GetHeliBladesSpeed(vehicle: number): number;
declare function GetVehicleFlightNozzlePosition(vehicle: number): number;
/** SixM: whether a boat is anchored. */
declare function IsBoatAnchored(vehicle: number): boolean;
declare function GetTrainCarriageEngine(train: number): number;
declare function GetTrainCarriageIndex(train: number): number;
declare function GetTrainTrackIndex(train: number): number;
declare function GetTrainDirection(train: number): boolean;
declare function GetTrainCruiseSpeed(train: number): number;
declare function DoesTrainStopAtStations(train: number): boolean;
declare function GetTrainForwardCarriage(train: number): number;
declare function GetTrainBackwardCarriage(train: number): number;
declare function IsTrainCaboose(train: number): boolean;
