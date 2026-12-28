// SixM JavaScript and TypeScript typings for client scripts (and shared scripts on the client).
/// <reference path="./shared.d.ts" />

/** Sends `eventName` to the server. */
declare function emitNet(eventName: string, ...args: SixMValue[]): void;
declare function TriggerServerEvent(eventName: string, ...args: SixMValue[]): void;
/** Sends up to 4 MiB of arguments little by little, `bps` bytes a second (0 or less: 25000; at most 64 KiB). Returns the event's id. */
declare function TriggerLatentServerEvent(eventName: string, bps: number, ...args: SixMValue[]): number;

/** The local player's state bag (writable; replicated writes go to the server). */
declare var LocalPlayer: { state: StateBag };

// Players. SixM's PlayerId() and GetPlayerServerId(PlayerId()) are the same number.
declare function PlayerId(): number;
declare function PlayerPedId(): number;
declare function GetPlayerServerId(player: number): number;
declare function GetPlayerFromServerId(serverId: number): number;
declare function GetActivePlayers(): number[];
declare function NetworkIsPlayerActive(player: number): boolean;

// Entities.
declare function GetEntityHealth(entity: number): number;
declare function GetVehiclePedIsUsing(ped: number): number;
declare function IsPedOnFoot(ped: number): boolean;
/** The player in that seat (-1 is the driver's), or 0. NPCs' seats aren't known. */
declare function GetPedInVehicleSeat(vehicle: number, seat: number): number;
/** Always 0: SixM hears of a vehicle once the ped sits in it. */
declare function GetVehiclePedIsTryingToEnter(ped: number): number;
/** Always -3, as GetVehiclePedIsTryingToEnter. */
declare function GetSeatPedIsTryingToEnter(ped: number): number;
declare function IsPedInAnyVehicle(ped: number, atGetIn?: boolean): boolean;

// Game control (docs/sixm/scripting.md#game-control-on-the-client). Models are GTA VI 64-bit hashes,
// a 32-bit low half, or a vehicle's shown name; weapons and weather types are 32-bit name hashes.
type ModelHash = number | string;
// Entities.
declare function SetEntityCoords(entity: number, x: number, y: number, z: number, ...rest: any[]): void;
declare function SetEntityCoordsNoOffset(entity: number, x: number, y: number, z: number, ...rest: any[]): void;
declare function SetEntityHeading(entity: number, heading: number): void;
declare function GetEntityType(entity: number): number;
declare function IsEntityAPed(entity: number): boolean;
declare function IsEntityAVehicle(entity: number): boolean;
declare function IsEntityAnObject(entity: number): boolean;
declare function IsEntityDead(entity: number): boolean;
declare function IsPedFatallyInjured(ped: number): boolean;
declare function IsPedDeadOrDying(ped: number, p1?: boolean): boolean;
declare function IsPedInVehicle(ped: number, vehicle: number, atGetIn?: boolean): boolean;
declare function GetVehiclePedIsIn(ped: number, lastVehicle?: boolean): number;
/** Does nothing in SixM. */
declare function SetEntityAsMissionEntity(entity: number, p1: boolean, p2: boolean): void;
/** Does nothing in SixM. */
declare function SetEntityAsNoLongerNeeded(entity: number): void;
// Health and armour.
declare function SetEntityHealth(entity: number, health: number): void;
declare function GetEntityMaxHealth(entity: number): number;
declare function GetPedArmour(ped: number): number;
declare function SetPedArmour(ped: number, amount: number): void;
declare function AddArmourToPed(ped: number, amount: number): void;
// Weapons.
declare function GiveWeaponToPed(ped: number, weapon: number | string, ammo: number, isHidden: boolean, equipNow: boolean): void;
declare function RemoveWeaponFromPed(ped: number, weapon: number | string): void;
declare function RemoveAllPedWeapons(ped: number, p1?: boolean): void;
/** This player's own rounds; 0 for other peds. */
declare function GetAmmoInPedWeapon(ped: number, weapon: number | string): number;
declare function HasPedGotWeapon(ped: number, weapon: number | string, p2?: boolean): boolean;
declare function GetSelectedPedWeapon(ped: number): number;
/** [has a weapon, its hash]. */
declare function GetCurrentPedWeapon(ped: number, p1?: boolean): [boolean, number];
declare function SetCurrentPedWeapon(ped: number, weapon: number | string, equipNow: boolean): void;
// Models.
declare function RequestModel(model: ModelHash): void;
declare function HasModelLoaded(model: ModelHash): boolean;
declare function IsModelValid(model: ModelHash): boolean;
declare function IsModelInCdimage(model: ModelHash): boolean;
declare function IsModelAVehicle(model: ModelHash): boolean;
declare function IsModelAPed(model: ModelHash): boolean;
declare function SetModelAsNoLongerNeeded(model: ModelHash): void;
declare function GetHashKey(name: string): number;
// Spawning.
declare function CreateVehicle(model: ModelHash, x: number, y: number, z: number, heading: number, isNetwork: boolean, netMissionEntity: boolean): number;
declare function CreatePed(pedType: number, model: ModelHash, x: number, y: number, z: number, heading: number, isNetwork: boolean, bScriptHostPed: boolean): number;
declare function DeleteEntity(entity: number): void;
declare function DeleteVehicle(vehicle: number): void;
declare function DeletePed(ped: number): void;
// Vehicles. TaskEnterVehicle flag 16 warps.
declare function SetPedIntoVehicle(ped: number, vehicle: number, seat?: number): void;
declare function TaskWarpPedIntoVehicle(ped: number, vehicle: number, seat?: number): void;
declare function TaskEnterVehicle(ped: number, vehicle: number, timeout: number, seat: number, speed: number, flag: number, p6: number): void;
// Clock.
declare function GetClockHours(): number;
declare function GetClockMinutes(): number;
declare function GetClockSeconds(): number;
declare function SetClockTime(hour: number, minute: number, second: number): void;
declare function NetworkOverrideClockTime(hour: number, minute: number, second: number): void;
declare function NetworkClearClockTimeOverride(): void;
// Weather.
declare function SetWeatherTypeNow(weatherType: string): void;
/** SixM v0.2: population. Multipliers last one frame (0..1); clearing removes the game's own NPCs and cars. */
declare function SetPedDensityMultiplierThisFrame(multiplier: number): void;
declare function SetScenarioPedDensityMultiplierThisFrame(multiplier: number, multiplier2: number): void;
declare function SetVehicleDensityMultiplierThisFrame(multiplier: number): void;
declare function SetRandomVehicleDensityMultiplierThisFrame(multiplier: number): void;
declare function SetParkedVehicleDensityMultiplierThisFrame(multiplier: number): void;
declare function ClearArea(x: number, y: number, z: number, radius: number, p4?: boolean, ignoreCopCars?: boolean, ignoreObjects?: boolean, p7?: boolean): void;
declare function ClearAreaOfEverything(x: number, y: number, z: number, radius: number, p4?: boolean, p5?: boolean, p6?: boolean, p7?: boolean): void;
declare function ClearAreaOfPeds(x: number, y: number, z: number, radius: number, flags?: number): void;
declare function ClearAreaOfVehicles(x: number, y: number, z: number, radius: number, p4?: boolean, p5?: boolean, p6?: boolean, p7?: boolean, p8?: boolean, p9?: boolean, p10?: number): void;
/** Scenario types are names (WORLD_HUMAN_SMOKING ...) or their GetHashKey. */
declare function SetScenarioTypeEnabled(scenarioType: string | number, toggle: boolean): void;
declare function IsScenarioTypeEnabled(scenarioType: string | number): boolean;
declare function ResetScenarioTypesEnabled(): void;
/** Not mapped on GTA VI build 1.0.2.1: logs once and does nothing; IsScenarioGroupEnabled is always true. */
declare function SetScenarioGroupEnabled(scenarioGroup: string, toggle: boolean): void;
declare function IsScenarioGroupEnabled(scenarioGroup: string): boolean;
declare function SetWeatherTypeNowPersist(weatherType: string): void;
declare function SetWeatherTypePersist(weatherType: string): void;
declare function SetOverrideWeather(weatherType: string): void;
declare function SetWeatherTypeOverTime(weatherType: string, time?: number): void;
declare function ClearOverrideWeather(): void;
declare function ClearWeatherTypePersist(): void;
declare function GetPrevWeatherTypeHashName(): number;
declare function GetNextWeatherTypeHashName(): number;
/** [previous weather hash, next weather hash, progress 0..1]. */
declare function GetWeatherTypeTransition(): [number, number, number];
// Text: notifications (the notice chip) and help text (the top-left box).
declare function BeginTextCommandThefeedPost(text: string): void;
declare function EndTextCommandThefeedPostTicker(blink: boolean, showInBrief: boolean): number;
declare function SetNotificationTextEntry(text: string): void;
declare function DrawNotification(blink: boolean, showInBrief: boolean): number;
declare function ThefeedRemoveItem(notification: number): void;
declare function BeginTextCommandDisplayHelp(text: string): void;
declare function EndTextCommandDisplayHelp(p0: number, loop: boolean, beep: boolean, duration: number): void;
declare function DisplayHelpTextThisFrame(label: string, p1: boolean): void;
declare function DisplayHelpTextFromStringLabel(p0: number, loop: boolean, beep: boolean, shape: number): void;
declare function SetTextComponentFormat(text: string): void;
declare function AddTextComponentString(text: string): void;
declare function AddTextComponentSubstringPlayerName(text: string): void;
declare function AddTextComponentSubstringTextLabel(label: string): void;
declare function AddTextComponentSubstringKeyboardDisplay(text: string): void;
declare function AddTextComponentSubstringWebsite(text: string): void;
declare function AddTextComponentInteger(value: number): void;
declare function AddTextComponentFloat(value: number, decimalPlaces: number): void;
declare function AddTextEntry(entryKey: string, entryText: string): void;
declare function AddTextEntryByHash(entryKey: number, entryText: string): void;
declare function GetLabelText(labelName: string): string;

// Subtitles (the bottom of the screen; a new one replaces the last).
declare function BeginTextCommandPrint(text: string): void;
declare function EndTextCommandPrint(duration: number, drawImmediately: boolean): void;
declare function SetTextEntry_2(text: string): void;
declare function DrawSubtitleTimed(time: number, p1: boolean): void;
declare function ClearPrints(): void;
// SixM v0.5: the on-screen text box. One at a time; only the resource that asked reads its status and text.
/** `windowTitle` is a label from AddTextEntry or the text itself; keyboardType 2 shows dots; at most 256 characters. */
declare function DisplayOnscreenKeyboard(keyboardType: number, windowTitle: string, description: string, defaultText: string, defaultConcat1: string, defaultConcat2: string, defaultConcat3: string, maxInputLength: number): void;
/** The same with more default text, for at most 500 characters. */
declare function DisplayOnscreenKeyboardWithLongerInitialString(keyboardType: number, windowTitle: string, description: string, defaultText: string, defaultConcat1: string, defaultConcat2: string, defaultConcat3: string, defaultConcat4: string, defaultConcat5: string, defaultConcat6: string, defaultConcat7: string, maxInputLength: number): void;
/** -1 never asked, 0 typing, 1 accepted, 2 cancelled, 3 refused. */
declare function UpdateOnscreenKeyboard(): number;
/** What the player typed, once UpdateOnscreenKeyboard returns 1. */
declare function GetOnscreenKeyboardResult(): string | null;
declare function CancelOnscreenKeyboard(): void;
declare function ForceCloseTextInputBox(): void;
/** The game's language: 0 en-US, 1 fr-FR, 2 de-DE, 3 it-IT, 4 es-ES, 5 pt-BR, 6 pl-PL, 7 ru-RU, 8 ko-KR, 9 zh-TW, 10 ja-JP, 11 es-MX, 12 zh-CN. */
declare function GetCurrentLanguage(): number;
/** Windows' display language, by the same numbers. */
declare function LocalizationGetSystemLanguage(): number;

// Map blips. Handles from 65536 up; sprites and colours are FiveM's numbers. Removed when the resource stops.
declare function AddBlipForCoord(x: number, y: number, z: number): number;
declare function AddBlipForEntity(entity: number): number;
declare function AddBlipForRadius(x: number, y: number, z: number, radius: number): number;
declare function RemoveBlip(blip: number): void;
// SixM v0.2 (protocol 12): IPLs, interiors and the door system, on this player's game only.
declare function RequestIpl(iplName: string): void;
declare function RemoveIpl(iplName: string): void;
declare function IsIplActive(iplName: string): boolean;
declare function GetInteriorAtCoords(x: number, y: number, z: number): number;
declare function ActivateInteriorEntitySet(interior: number, entitySetName: string): void;
declare function DeactivateInteriorEntitySet(interior: number, entitySetName: string): void;
declare function IsInteriorEntitySetActive(interior: number, entitySetName: string): boolean;
declare function RefreshInterior(interior: number): void;
declare function AddDoorToSystem(doorHash: number | string, modelHash: number | string, x: number, y: number, z: number, p5?: boolean, scriptDoor?: boolean, isLocal?: boolean): void;
declare function RemoveDoorFromSystem(doorHash: number | string, p1?: unknown): void;
declare function DoorSystemSetDoorState(doorHash: number | string, state: number, requestDoor?: boolean, forceUpdate?: boolean): void;
declare function DoorSystemSetOpenRatio(doorHash: number | string, ajar: number, requestDoor?: boolean, forceUpdate?: boolean): void;
declare function DoorSystemGetDoorState(doorHash: number | string): number;
declare function DoorSystemGetOpenRatio(doorHash: number | string): number;
declare function IsDoorRegisteredWithSystem(doorHash: number | string): boolean;
declare function DoesBlipExist(blip: number): boolean;
declare function GetBlipFromEntity(entity: number): number;
declare function SetBlipSprite(blip: number, spriteId: number): void;
declare function GetBlipSprite(blip: number): number;
declare function SetBlipColour(blip: number, color: number): void;
declare function GetBlipColour(blip: number): number;
declare function SetBlipScale(blip: number, scale: number): void;
declare function SetBlipAlpha(blip: number, alpha: number): void;
declare function GetBlipAlpha(blip: number): number;
declare function SetBlipAsShortRange(blip: number, toggle: boolean): void;
declare function IsBlipShortRange(blip: number): boolean;
declare function SetBlipRoute(blip: number, enabled: boolean): void;
declare function SetBlipRouteColour(blip: number, colour: number): void;
declare function DoesBlipHaveGpsRoute(blip: number): boolean;
declare function SetBlipFlashes(blip: number, toggle: boolean): void;
declare function IsBlipFlashing(blip: number): boolean;
declare function SetBlipDisplay(blip: number, displayId: number): void;
declare function SetBlipCoords(blip: number, posX: number, posY: number, posZ: number): void;
declare function GetBlipCoords(blip: number): Vector3;
declare function GetBlipInfoIdCoord(blip: number): Vector3;
declare function BeginTextCommandSetBlipName(textLabel: string): void;
declare function EndTextCommandSetBlipName(blip: number): void;
declare function SetBlipHighDetail(blip: number, toggle: boolean): void;
declare function SetBlipCategory(blip: number, index: number): void;
declare function SetBlipPriority(blip: number, priority: number): void;
// Drawing, one frame at a time (call from setTick). Screen positions are 0..1 from the top left.
declare function SetTextFont(fontType: number): void;
declare function SetTextScale(scale: number, size: number): void;
declare function SetTextColour(red: number, green: number, blue: number, alpha: number): void;
declare function SetTextColor(red: number, green: number, blue: number, alpha: number): void;
declare function SetTextCentre(align: boolean): void;
declare function SetTextRightJustify(toggle: boolean): void;
/** 0 centre, 1 left, 2 right. */
declare function SetTextJustification(justifyType: number): void;
declare function SetTextWrap(start: number, end: number): void;
declare function SetTextOutline(): void;
declare function SetTextDropShadow(): void;
declare function SetTextDropshadow(distance?: number, r?: number, g?: number, b?: number, a?: number): void;
declare function SetTextEdge(p0: number, r: number, g: number, b: number, a: number): void;
declare function SetTextProportional(p0: boolean): void;
declare function SetTextLeading(p0: boolean): void;
declare function BeginTextCommandDisplayText(text: string): void;
declare function SetTextEntry(text: string): void;
declare function EndTextCommandDisplayText(x: number, y: number, p2?: number): void;
declare function DrawText(x: number, y: number): void;
/** Later text and rectangles are placed relative to this world point on screen, until ClearDrawOrigin. */
declare function SetDrawOrigin(x: number, y: number, z: number, p3: number): void;
declare function ClearDrawOrigin(): void;
/** Fades the screen to black over duration milliseconds. It comes back when this resource stops. */
declare function DoScreenFadeOut(duration: number): void;
declare function DoScreenFadeIn(duration: number): void;
declare function IsScreenFadedOut(): boolean;
declare function IsScreenFadingOut(): boolean;
declare function IsScreenFadedIn(): boolean;
declare function IsScreenFadingIn(): boolean;
declare function DrawRect(x: number, y: number, width: number, height: number, r: number, g: number, b: number, a: number): void;
declare function DrawMarker(type: number, posX: number, posY: number, posZ: number, dirX: number, dirY: number, dirZ: number, rotX: number, rotY: number, rotZ: number, scaleX: number, scaleY: number, scaleZ: number, red: number, green: number, blue: number, alpha: number, bobUpAndDown: boolean, faceCamera: boolean, p19: number, rotate: boolean, textureDict: string | null, textureName: string | null, drawOnEnts: boolean): void;
// Checkpoints and gamer tags. SixM draws them every frame until they are taken away or the resource stops.
/** Types as in FiveM's reference. reserved is what types 44 to 46 show. 0 past the limit (128 a resource). */
declare function CreateCheckpoint(type: number, posX1: number, posY1: number, posZ1: number, posX2: number, posY2: number, posZ2: number, diameter: number, red: number, green: number, blue: number, alpha: number, reserved: number): number;
declare function DeleteCheckpoint(checkpoint: number): void;
/** The cylinder's height with the player within radius of its middle, and further away. */
declare function SetCheckpointCylinderHeight(checkpoint: number, nearHeight: number, farHeight: number, radius: number): void;
declare function SetCheckpointRgba(checkpoint: number, red: number, green: number, blue: number, alpha: number): void;
declare function SetCheckpointIconRgba(checkpoint: number, red: number, green: number, blue: number, alpha: number): void;
declare function SetCheckpointRgba2(checkpoint: number, red: number, green: number, blue: number, alpha: number): void;
/** 1.0 is about 2 metres over the checkpoint. */
declare function SetCheckpointIconHeight(checkpoint: number, multiplier: number): void;
declare function SetCheckpointScale(checkpoint: number, multiplier: number): void;
declare function SetCheckpointIconScale(checkpoint: number, scale: number): void;
/** A tag over any ped, its name showing. -1 if there is no such ped or past the limit (256 a resource). */
declare function CreateFakeMpGamerTag(ped: number, username: string, crewIsPrivate: boolean, crewIsRockstar: boolean, crewName: string, crewRank: number): number;
declare function CreateMpGamerTag(ped: number, username: string, crewIsPrivate: boolean, crewIsRockstar: boolean, crewName: string, crewRank: number): number;
/** A player's tag, with nothing visible yet. Its id is the player's. */
declare function CreateMpGamerTagWithCrewColor(player: number, username: string, crewIsPrivate: boolean, crewIsRockstar: boolean, crewName: string, crewRank: number, crewR: number, crewG: number, crewB: number): number;
declare function CreateMpGamerTagColor(player: number, username: string, crewIsPrivate: boolean, crewIsRockstar: boolean, crewName: string, crewRank: number, crewR: number, crewG: number, crewB: number): number;
declare function SetMpGamerTagColor(player: number, username: string, crewIsPrivate: boolean, crewIsRockstar: boolean, crewName: string, crewRank: number, crewR: number, crewG: number, crewB: number): number;
declare function CreateMpGamerTagForNetPlayer(player: number, username: string, crewIsPrivate: boolean, crewIsRockstar: boolean, crewName: string, crewRank: number, crewR: number, crewG: number, crewB: number): number;
declare function RemoveMpGamerTag(gamerTagId: number): void;
declare function IsMpGamerTagActive(gamerTagId: number): boolean;
declare function IsMpGamerTagFree(gamerTagId: number): boolean;
/** Always true: there is nothing to load. */
declare function IsMpGamerTagMovieActive(): boolean;
/** Always false: names are there at once. */
declare function IsUpdatingMpGamerTagNameAndCrewDetails(player: number): boolean;
declare function SetMpGamerTagName(gamerTagId: number, name: string): void;
declare function SetMpGamerTagBigText(gamerTagId: number, text: string): void;
declare function SetMpGamerTagChatting(gamerTagId: number, text: string): void;
/** Components: 0 name, 1 crew, 2 health and armour, 3 big text, 4 talking, 7 wanted level, 16 typing... See scripting.md. */
declare function SetMpGamerTagColour(gamerTagId: number, component: number, hudColorIndex: number): void;
declare function SetMpGamerTagAlpha(gamerTagId: number, component: number, alpha: number): void;
declare function SetMpGamerTagVisibility(gamerTagId: number, component: number, toggle: boolean): void;
declare function SetMpGamerTagVisibilityAll(gamerTagId: number, toggle: boolean): void;
declare function SetMpGamerTagHealthBarColour(gamerTagId: number, hudColorIndex: number): void;
declare function SetMpGamerTagHealthBarColor(gamerTagId: number, hudColorIndex: number): void;
declare function SetMpGamerTagDisablePlayerHealthSync(gamerTagId: number, toggle: boolean): void;
declare function SetMpGamerTagOverridePlayerHealth(gamerTagId: number, health: number, maximumHealth: number): void;
declare function SetMpGamerTagUseVehicleHealth(gamerTagId: number, toggle: boolean): void;
declare function SetMpGamerTagWantedLevel(gamerTagId: number, level: number): void;
declare function SetMpGamerTagMpBagLargeCount(gamerTagId: number, count: number): void;
/** Metres from the camera, for every tag; 100 until a script says. */
declare function SetMpGamerTagsVisibleDistance(distance: number): void;
/** Accepted for compatibility: no effect in SixM. */
declare function SetMpGamerTagsUseVehicleBehavior(enabled: boolean): void;
/** [on screen, x, y] (0..1). */
declare function GetScreenCoordFromWorldCoord(worldX: number, worldY: number, worldZ: number): [boolean, number, number];
declare function World3dToScreen2d(worldX: number, worldY: number, worldZ: number): [boolean, number, number];
// Key mappings: players rebind them in F8 > Settings > Server key bindings. '+cmd' runs '-cmd' on release.
declare function RegisterKeyMapping(commandString: string, description: string, defaultMapper: string, defaultParameter: string): void;
// FiveM's numbered controls, by the key each has on a PC keyboard (38 is E). A number without a key is never pressed.
declare function IsControlPressed(padIndex: number, control: number): boolean;
declare function IsControlJustPressed(padIndex: number, control: number): boolean;
declare function IsControlReleased(padIndex: number, control: number): boolean;
declare function IsControlJustReleased(padIndex: number, control: number): boolean;
/** These read the key even while the control is turned off (DisableControlAction); the four above count it as up. */
declare function IsDisabledControlPressed(padIndex: number, control: number): boolean;
declare function IsDisabledControlJustPressed(padIndex: number, control: number): boolean;
declare function IsDisabledControlReleased(padIndex: number, control: number): boolean;
declare function IsDisabledControlJustReleased(padIndex: number, control: number): boolean;
/** False while the control is turned off in this frame. */
declare function IsControlEnabled(padIndex: number, control: number): boolean;
/** Turns a control off for this frame: call it every frame. padIndex 0 is the player, 1 the camera, 2 menus. */
declare function DisableControlAction(padIndex: number, control: number, disableRelatedActions?: boolean): void;
/** Undoes this frame's DisableControlAction, or excepts the control from DisableAllControlActions. */
declare function EnableControlAction(padIndex: number, control: number, enableRelatedActions?: boolean): void;
/** Turns every control of a group off for this frame. */
declare function DisableAllControlActions(padIndex: number): void;
declare function GetDistanceBetweenCoords(x1: number, y1: number, z1: number, x2: number, y2: number, z2: number, useZ: boolean): number;
declare function Vdist(x1: number, y1: number, z1: number, x2: number, y2: number, z2: number): number;
/** The distance squared. */
declare function Vdist2(x1: number, y1: number, z1: number, x2: number, y2: number, z2: number): number;
// SixM v0.5: browser UI (FiveM's NUI). The resource's ui_page opens when it starts; messages arrive as
// `message` events on its window; it calls back with fetch(`https://${GetParentResourceName()}/name`, ...).
/** A JSON message to this resource's page. */
declare function SendNUIMessage(message: unknown): boolean;
/** The same, from JSON text. */
declare function SendNuiMessage(jsonString: string): boolean;
/** Answers the page's fetch to https://<resource>/<callbackType> with cb(result). */
declare function RegisterNUICallback(callbackType: string, callback: (data: any, cb: (result?: unknown) => void) => void): void;
declare function RegisterNuiCallback(callbackType: string, callback: (data: any, cb: (result?: unknown) => void) => void): void;
/** Lets '__cfx_nui:<callbackType>' event handlers answer the page. */
declare function RegisterNuiCallbackType(callbackType: string): void;
/** Gives this resource's page the keyboard and/or the mouse cursor; (false, false) gives them back to the game. */
declare function SetNuiFocus(hasFocus: boolean, hasCursor: boolean): void;
/** While the page has focus, the game keeps its own input too. */
declare function SetNuiFocusKeepInput(keepInput: boolean): void;
declare function IsNuiFocused(): boolean;
declare function IsNuiFocusKeepingInput(): boolean;
/** The mouse cursor in pixels from the game window's top left corner; [0, 0] when it can't be read. */
declare function GetNuiCursorPosition(): [number, number];
/** A JSON message to the loading screen. */
declare function SendLoadingScreenMessage(jsonString: string): boolean;
/** SixM only: whether this resource's loading screen has loaded. Undefined or null when it has none open. */
declare function SixMIsLoadingScreenReady(): boolean | null | undefined;
/** Closes a `loadscreen_manual_shutdown 'yes'` loading screen. */
declare function ShutdownLoadingScreenNui(): void;
/** Does nothing: the game's own loading screen is over before scripts run. */
declare function ShutdownLoadingScreen(): void;
/** Nothing to do: SetEntityCoords moves the player by the game's long teleport, which loads the place itself. */
declare function RequestCollisionAtCoord(x: number, y: number, z: number): void;
declare function HasCollisionLoadedAroundEntity(entity: number): boolean;
declare function HaveAllStreamingRequestsCompleted(ped: number): boolean;
declare function NetworkSetLocalPlayerSyncLookAt(toggle: boolean): void;
/** Moves the player there. The game brings a dead player back by itself. */
declare function NetworkResurrectLocalPlayer(x: number, y: number, z: number, heading: number, ...rest: any[]): void;
/** Without control, every control of the player is off until it is given back or this resource stops. */
declare function SetPlayerControl(player: number, toggle: boolean, flags?: number): void;
declare function IsPlayerControlOn(player: number): boolean;
/** Always false: not read from the game yet. */
declare function IsPauseMenuActive(): boolean;
/** Always -1 (none): not read from the game yet. */
declare function GetPedParachuteState(ped: number): number;
// These do nothing yet, and say so once in the log. They are here so that frameworks which call them load.
declare function SetEntityCollision(entity: number, toggle: boolean, keepPhysics?: boolean): void;
declare function SetHudComponentSize(id: number, x: number, y: number): void;
declare function SetHudComponentPosition(id: number, x: number, y: number): void;
declare function DisplayAmmoThisFrame(display: boolean): void;
declare function SetAudioFlag(flagName: string, toggle: boolean): void;
declare function SetUserRadioControlEnabled(toggle: boolean): void;
declare function SetVehRadioStation(vehicle: number, radioStation: string): void;
declare function SetPlayerTargetingMode(targetMode: number): void;
declare function SetPlayerHealthRechargeMultiplier(player: number, regenRate: number): void;
declare function SetPedConfigFlag(ped: number, flagId: number, value: boolean): void;
declare function ToggleUsePickupsForPlayer(player: number, pickupHash: number, toggle: boolean): void;
declare function DisablePlayerVehicleRewards(player: number): void;
declare function SetDefaultVehicleNumberPlateTextPattern(plateIndex: number, pattern: string): void;
declare function SetAmbientVehicleRangeMultiplierThisFrame(value: number): void;
declare function SetRichPresence(presenceState: string): void;
declare function SetDiscordAppId(appId: string): void;
declare function SetDiscordRichPresenceAsset(assetName: string): void;
declare function SetDiscordRichPresenceAssetText(text: string): void;
declare function SetDiscordRichPresenceAction(index: number, label: string, url: string): void;
/** Does nothing but say so once: the server decides whether players can hurt each other. */
declare function NetworkSetFriendlyFireOption(toggle: boolean): void;
/** As NetworkSetFriendlyFireOption. */
declare function SetCanAttackFriendly(ped: number, toggle: boolean, p2?: boolean): void;
// SixM v0.5: in-world pages (FiveM's DUI). A page opens at its own size and shows on a runtime texture; draw it
// each frame with DrawSpritePoly (in the world) or DrawSprite (on the screen). Pages close when the resource stops.
/** Opens a page: https://, http://, nui://<this resource>/file.html or https://cfx-nui-<this resource>/file.html, 1 to 2048 pixels a side. 0 if it can't (see the log). */
declare function CreateDui(url: string, width: number, height: number): number;
declare function DestroyDui(duiObject: number): void;
/** The page finished loading. */
declare function IsDuiAvailable(duiObject: number): boolean;
/** What CreateRuntimeTextureFromDuiHandle takes. */
declare function GetDuiHandle(duiObject: number): string;
/** Opens another address in the page's place; its textures follow. */
declare function SetDuiUrl(duiObject: number, url: string): void;
/** A JSON message to the page: a `message` event on its window. Kept until the page loads. */
declare function SendDuiMessage(duiObject: number, jsonString: string): void;
/** Mouse input for the page, in its own pixels. */
declare function SendDuiMouseMove(duiObject: number, x: number, y: number): void;
declare function SendDuiMouseDown(duiObject: number, button: 'left' | 'middle' | 'right'): void;
declare function SendDuiMouseUp(duiObject: number, button: 'left' | 'middle' | 'right'): void;
declare function SendDuiMouseWheel(duiObject: number, deltaY: number, deltaX: number): void;
/** A texture dictionary for textures made at run time. */
declare function CreateRuntimeTxd(name: string): number;
/** Names a page's picture for draws. 0 if it can't (see the log). */
declare function CreateRuntimeTextureFromDuiHandle(txd: number, txn: string, duiHandle: string): number;
declare function RequestStreamedTextureDict(textureDict: string, p1?: boolean): void;
/** True for runtime dictionaries. The game's own textures aren't reachable yet. */
declare function HasStreamedTextureDictLoaded(textureDict: string): boolean;
declare function SetStreamedTextureDictAsNoLongerNeeded(textureDict: string): void;
/** Not possible in GTA VI yet: logs that once. Draw the page with DrawSpritePoly instead. */
declare function AddReplaceTexture(origTxd: string, origTxn: string, newTxd: string, newTxn: string): void;
declare function RemoveReplaceTexture(origTxd: string, origTxn: string): void;
/** An in-world page's texture on the screen, this frame: centre and size (0..1), turned by heading degrees. */
declare function DrawSprite(textureDict: string, textureName: string, screenX: number, screenY: number, width: number, height: number, heading: number, red: number, green: number, blue: number, alpha: number): void;
/** An in-world page's texture on a triangle in the world, this frame. It shows from the side its corners go round counter-clockwise; u and v (0..1) say where each corner is on the page. */
declare function DrawSpritePoly(x1: number, y1: number, z1: number, x2: number, y2: number, z2: number, x3: number, y3: number, z3: number, red: number, green: number, blue: number, alpha: number, textureDict: string, textureName: string, u1: number, v1: number, w1: number, u2: number, v2: number, w2: number, u3: number, v3: number, w3: number): void;
declare function DrawTexturedPoly(x1: number, y1: number, z1: number, x2: number, y2: number, z2: number, x3: number, y3: number, z3: number, red: number, green: number, blue: number, alpha: number, textureDict: string, textureName: string, u1: number, v1: number, w1: number, u2: number, v2: number, w2: number, u3: number, v3: number, w3: number): void;
/** Used by RegisterNuiCallback: answers callback request `request` with JSON text. */
declare function SixMNuiReplyJson(request: number, jsonText: string): boolean;

/** One thing a ped wears: a GTA VI item and its variant, as hashes. */
interface SixMOutfitItem { item: number; variant: number }
/** An item as scripts may write it: the hash, its name, or "0x..." in hexadecimal. Without a variant it gets the item's plain one. */
type SixMOutfitInput = Array<{ item: number | string; variant?: number | string }>;
/** What one of FiveM's clothing numbers stands for (docs/sixm/clothing.md). Leave texture or model out for any; no items means nothing is worn there. */
interface SixMClothingEntry { component?: number; prop?: number; drawable: number; texture?: number; model?: number | string; items: SixMOutfitInput }
// SixM (protocol 35): FiveM's clothing functions work through SixM.RegisterClothing. A number without an entry changes nothing and is logged once.
declare function SetPedComponentVariation(ped: number, componentId: number, drawableId: number, textureId: number, paletteId: number): void;
declare function GetPedDrawableVariation(ped: number, componentId: number): number;
declare function GetPedTextureVariation(ped: number, componentId: number): number;
/** Always 0: GTA VI's items have no palettes. */
declare function GetPedPaletteVariation(ped: number, componentId: number): number;
declare function SetPedPropIndex(ped: number, componentId: number, drawableId: number, textureId: number, attach: boolean): void;
/** -1 for none, and for items no entry names. */
declare function GetPedPropIndex(ped: number, componentId: number): number;
declare function GetPedPropTextureIndex(ped: number, componentId: number): number;
declare function ClearPedProp(ped: number, propId: number): void;
declare function ClearAllPedProps(ped: number): void;
/** Gives the ped its own clothes back, as SixM.ResetPedOutfit does. */
declare function SetPedDefaultComponentVariation(ped: number): void;
/** How many of these numbers have an entry, counted up from 0. */
declare function GetNumberOfPedDrawableVariations(ped: number, componentId: number): number;
declare function GetNumberOfPedTextureVariations(ped: number, componentId: number, drawableId: number): number;
declare function GetNumberOfPedPropDrawableVariations(ped: number, propId: number): number;
declare function GetNumberOfPedPropTextureVariations(ped: number, propId: number, drawableId: number): number;
declare function IsPedComponentVariationValid(ped: number, componentId: number, drawableId: number, textureId: number): boolean;

declare namespace SixM {
    /** SixM (protocol 38): the parts fitted to a vehicle, as the game's hashes; null while not known. */
    function GetVehicleParts(vehicle: number): number[] | null;
    /** SixM (protocol 38): fits exactly these parts. */
    function SetVehicleParts(vehicle: number, parts: number[]): void;
    /** SixM (protocol 38): a vehicle's damage, parts, plate, dents and fuel as plain data, for a garage to store. */
    function GetVehicleProperties(vehicle: number): SixMVehicleProperties | null;
    function SetVehicleProperties(vehicle: number, properties: SixMVehicleProperties): void;
    /** SixM (protocol 38): the slots a vehicle takes parts in and the hashes of what fits each; null while the game hasn't read them. */
    function GetVehicleModSlots(vehicle: number): { slot: number; options: number[] }[] | null;
    /** SixM: what this player's ped or a script-made ped wears, as plain data; null while it isn't known. */
    function GetPedOutfit(ped: number): SixMOutfitItem[] | null;
    /** For everyone without a submix of their own, players who join later too; -1 ends it. */
    function SetSubmixForEveryone(submix: number): void;
    /** SetMpGamerTagColour with a colour of your own. */
    function SetMpGamerTagRgb(gamerTagId: number, component: number, red: number, green: number, blue: number): void;
    /** SixM: dresses this player's ped or a script-made ped in exactly these items (at most 64). False when that can't be done; the log says why. */
    function SetPedOutfit(ped: number, outfit: SixMOutfitInput): boolean;
    /** SixM: whether a server script holds the player's outfit. Client scripts can't change it then. */
    function IsPedOutfitHeld(ped: number): boolean;
    /** SixM: puts one item on, over what is worn. */
    function AddPedOutfitItem(ped: number, item: number | string, variant?: number | string): boolean;
    function RemovePedOutfitItem(ped: number, item: number | string): boolean;
    /** SixM: gives back the clothes the ped had before scripts dressed it. */
    function ResetPedOutfit(ped: number): boolean;
    /** SixM: says what FiveM's component, drawable and texture numbers stand for in GTA VI. Replaces this resource's earlier entries. */
    function RegisterClothing(entries: SixMClothingEntry[]): void;
    /** How far a latent event of this side is: the slowest receiver's bytes, the payload's size and how many players still get it. Null once it is over (sent, cancelled or its receivers left). */
    function GetLatentEventProgress(id: number): { sent: number; total: number; players: number } | null;
    /** Stops one of this resource's latent events; receivers drop what they have. False if it was already over. */
    function CancelLatentEvent(id: number): boolean;
    /** A line in the game's chat box, seen by this player only. */
    function ChatLine(text: string): void;
    /** SixM v0.6: empties the chat box on this player's screen. */
    function ClearChat(): void;
    /** SixM v0.6: watch another player (server ID) through the camera; null or false stops. False where the game can't. */
    function SpectatePlayer(serverId: number | false | null): boolean;
    function StopSpectating(): boolean;
    /** SixM v0.2 (protocol 25): long guns carried on this player's back, for everyone (on unless a resource hides them). */
    function ShowBackWeapons(toggle: boolean): void;
    /** SixM v0.4: what a player's ped sits in, null on foot. `vehicle` is 0 for a car scripts have no handle for; `seat` is -1 for the driver. */
    function GetPedSeat(ped: number): { vehicle: number; seat?: number; model: number } | null;
    /** SixM v0.4: SixM's own name tags over other players (on unless a resource hides them). */
    function ShowNameTags(toggle: boolean): void;
    /** The server ID being watched, 0 for none. */
    function SpectatedPlayer(): number;
}

// SixM v0.3 (protocol 9): voice (docs/sixm/voice.md). Players are server IDs. The server decides who hears whom:
// targets reach players in this routing bucket; channels chosen here count only where the server allows client
// channels (its voice_client_channels, FiveM's sv_mumble).
/** 0 = normal (proximity) talking, 1 to 30 = a voice target. */
declare function MumbleSetVoiceTarget(id: number): void;
declare function MumbleGetVoiceTarget(): number;
declare function MumbleClearVoiceTarget(id: number): void;
declare function MumbleAddVoiceTargetPlayer(id: number, player: number): void;
declare function MumbleAddVoiceTargetPlayerByServerId(id: number, serverId: number): void;
declare function MumbleRemoveVoiceTargetPlayer(id: number, player: number): void;
declare function MumbleRemoveVoiceTargetPlayerByServerId(id: number, serverId: number): void;
declare function MumbleAddVoiceTargetChannel(id: number, channel: number): void;
declare function MumbleRemoveVoiceTargetChannel(id: number, channel: number): void;
declare function MumbleClearVoiceTargetPlayers(id: number): void;
declare function MumbleClearVoiceTargetChannels(id: number): void;
declare function MumbleSetVoiceChannel(channel: number): void;
declare function MumbleClearVoiceChannel(): void;
/** This player's own channel; -1 for anyone else (unknown on clients). */
declare function MumbleGetVoiceChannelFromServerId(serverId: number): number;
declare function MumbleAddVoiceChannelListen(channel: number): void;
declare function MumbleRemoveVoiceChannelListen(channel: number): void;
declare function MumbleDoesChannelExist(channel: number): boolean;
declare function MumbleIsVoiceChannelListen(channel: number): boolean;
/** How far this player is heard, in metres (0 to 1000; 0 = by nobody through proximity). Default 15. */
declare function MumbleSetTalkerProximity(distance: number): void;
declare function MumbleGetTalkerProximity(): number;
declare function MumbleSetAudioInputDistance(distance: number): void;
/** Where proximity voices fade out for this player; 0 = at each speaker's own range. */
declare function MumbleSetAudioOutputDistance(distance: number): void;
declare function MumbleGetAudioOutputDistance(): number;
/** 0.0 to 4.0; a negative volume clears the override. */
declare function MumbleSetVolumeOverride(player: number, volume: number): void;
declare function MumbleSetVolumeOverrideByServerId(serverId: number, volume: number): void;
declare function MumbleIsPlayerTalking(player: number): boolean;
declare function NetworkIsPlayerTalking(player: number): boolean;
declare function MumbleIsConnected(): boolean;
declare function MumbleSetActive(state: boolean): void;
declare function MumbleIsActive(): boolean;
declare function NetworkSetVoiceActive(state: boolean): void;
declare function NetworkSetTalkerProximity(distance: number): void;
declare function NetworkGetTalkerProximity(): number;
declare function NetworkSetVoiceChannel(channel: number): void;
declare function NetworkClearVoiceChannel(): void;
/** Accepted for compatibility: no effect in SixM. */
declare function MumbleSetAudioInputIntent(intent: number): void;
declare function MumbleSetServerAddress(address: string, port: number): void;
/** A bus players' voices can go through, by name; -1 past the limit (16 a resource). Silent until it has an output. */
declare function CreateAudioSubmix(name: string): number;
/** Puts a radio effect into slot 0 to 3. It is off until its parameter "enabled" or "default" is set to 1. */
declare function SetAudioSubmixEffectRadioFx(submixId: number, effectSlot: number): void;
/** paramHash is GetHashKey of default, enabled, freq_low, freq_hi, fudge, rm_mod_freq, rm_mix, o_freq_lo or o_freq_hi. */
declare function SetAudioSubmixEffectParamInt(submixId: number, effectSlot: number, paramHash: number, value: number): void;
declare function SetAudioSubmixEffectParamFloat(submixId: number, effectSlot: number, paramHash: number, value: number): void;
/** Output 0 is the speakers; another submix's id sends the sound on to that. */
declare function AddAudioSubmixOutput(submixId: number, outputSubmixId: number): void;
/** Volumes 0..1 for one output, counted from 0 in the order they were added. Only the front ones are heard. */
declare function SetAudioSubmixOutputVolumes(submixId: number, outputSlot: number, frontLeftVolume: number, frontRightVolume: number, rearLeftVolume: number, rearRightVolume: number, channel5Volume: number, channel6Volume: number): void;
/** Sends a player's voice through a submix; -1 ends it. */
declare function MumbleSetSubmixForServerId(serverId: number, submix: number): void;
/** SixM v0.6: hold an entity where it is; while held, SetEntityCoords moves it there at once. */
declare function FreezeEntityPosition(entity: number, toggle: boolean): void;
declare function IsEntityPositionFrozen(entity: number): boolean;
/** SixM: only `false` (stop) works; use SixM.SpectatePlayer to start. */
declare function NetworkSetInSpectatorMode(toggle: boolean, ped: number): void;
declare function NetworkIsInSpectatorMode(): boolean;
// SixM v0.2 (protocol 18): explosions, fires and particle effects. The game shows them at once and the server
// relays them (explosionEvent, fireEvent, ptFxEvent). Explosion types are GTA VI's own numbers.
declare function AddExplosion(x: number, y: number, z: number, explosionType: number, damageScale: number, isAudible: boolean, isInvisible: boolean, cameraShake: number, noDamage?: boolean): void;
declare function AddOwnedExplosion(ped: number, x: number, y: number, z: number, explosionType: number, damageScale: number, isAudible: boolean, isInvisible: boolean, cameraShake: number): void;
/** Returns a fire handle for RemoveScriptFire. The server shows the fire to everyone in the routing bucket. */
declare function StartScriptFire(x: number, y: number, z: number, maxChildren: number, isGasFire: boolean): number;
declare function RemoveScriptFire(fireHandle: number): void;
declare function StopFireInRange(x: number, y: number, z: number, radius: number): void;
/** SixM: counts the script fires SixM knows of, not the game's own. */
declare function GetNumberOfFiresInRange(x: number, y: number, z: number, radius: number): number;
declare function GetClosestFirePos(x: number, y: number, z: number): [boolean, Vector3];
declare function RequestNamedPtfxAsset(fxName: string): void;
declare function HasNamedPtfxAssetLoaded(fxName: string): boolean;
declare function RemoveNamedPtfxAsset(fxName: string): void;
declare function UseParticleFxAsset(name: string): void;
declare function UseParticleFxAssetNextCall(name: string): void;
declare function StartParticleFxNonLoopedAtCoord(effectName: string, x: number, y: number, z: number, xRot: number, yRot: number, zRot: number, scale: number, xAxis: boolean, yAxis: boolean, zAxis: boolean): boolean;
declare function StartNetworkedParticleFxNonLoopedAtCoord(effectName: string, x: number, y: number, z: number, xRot: number, yRot: number, zRot: number, scale: number, xAxis: boolean, yAxis: boolean, zAxis: boolean): boolean;
declare function StartParticleFxLoopedAtCoord(effectName: string, x: number, y: number, z: number, xRot: number, yRot: number, zRot: number, scale: number, xAxis: boolean, yAxis: boolean, zAxis: boolean): number;
declare function StartNetworkedParticleFxLoopedAtCoord(effectName: string, x: number, y: number, z: number, xRot: number, yRot: number, zRot: number, scale: number, xAxis: boolean, yAxis: boolean, zAxis: boolean): number;
declare function StartParticleFxNonLoopedOnEntity(effectName: string, entity: number, offsetX: number, offsetY: number, offsetZ: number, rotX: number, rotY: number, rotZ: number, scale: number, axisX: boolean, axisY: boolean, axisZ: boolean): boolean;
/** SixM: others see it only on the player's own ped (PlayerPedId). */
declare function StartNetworkedParticleFxNonLoopedOnEntity(effectName: string, entity: number, offsetX: number, offsetY: number, offsetZ: number, rotX: number, rotY: number, rotZ: number, scale: number, axisX: boolean, axisY: boolean, axisZ: boolean): boolean;
declare function StartParticleFxLoopedOnEntity(effectName: string, entity: number, xOffset: number, yOffset: number, zOffset: number, xRot: number, yRot: number, zRot: number, scale: number, xAxis: boolean, yAxis: boolean, zAxis: boolean): number;
declare function StartNetworkedParticleFxLoopedOnEntity(effectName: string, entity: number, xOffset: number, yOffset: number, zOffset: number, xRot: number, yRot: number, zRot: number, scale: number, xAxis: boolean, yAxis: boolean, zAxis: boolean): number;
/** SixM: bones aren't mapped for GTA VI yet; these play on the ped itself, at the offset. */
declare function StartParticleFxNonLoopedOnPedBone(effectName: string, ped: number, offsetX: number, offsetY: number, offsetZ: number, rotX: number, rotY: number, rotZ: number, boneIndex: number, scale: number, axisX: boolean, axisY: boolean, axisZ: boolean): boolean;
declare function StartNetworkedParticleFxNonLoopedOnPedBone(effectName: string, ped: number, offsetX: number, offsetY: number, offsetZ: number, rotX: number, rotY: number, rotZ: number, boneIndex: number, scale: number, axisX: boolean, axisY: boolean, axisZ: boolean): boolean;
declare function StartParticleFxLoopedOnPedBone(effectName: string, ped: number, xOffset: number, yOffset: number, zOffset: number, xRot: number, yRot: number, zRot: number, boneIndex: number, scale: number, xAxis: boolean, yAxis: boolean, zAxis: boolean): number;
declare function StartNetworkedParticleFxLoopedOnEntityBone(effectName: string, entity: number, xOffset: number, yOffset: number, zOffset: number, xRot: number, yRot: number, zRot: number, boneIndex: number, scale: number, xAxis: boolean, yAxis: boolean, zAxis: boolean): number;
declare function StopParticleFxLooped(ptfxHandle: number, p1: boolean): void;
declare function RemoveParticleFx(ptfxHandle: number, p1: boolean): void;
declare function DoesParticleFxLoopedExist(ptfxHandle: number): boolean;
/** SixM: accepted and ignored until GTA VI's effect colours are mapped. */
declare function SetParticleFxNonLoopedColour(r: number, g: number, b: number): void;
declare function SetParticleFxNonLoopedAlpha(alpha: number): void;
declare function SetParticleFxLoopedColour(ptfxHandle: number, r: number, g: number, b: number, p4: boolean): void;
declare function SetParticleFxLoopedAlpha(ptfxHandle: number, alpha: number): void;
declare function SetParticleFxLoopedScale(ptfxHandle: number, scale: number): void;
declare function SetParticleFxLoopedEvolution(ptfxHandle: number, propertyName: string, amount: number, noNetwork: boolean): void;

// SixM v0.2 (protocol 13): animations, scenarios, props and attachments. What a script does to the player's own
// ped, and props attached to it, every other player sees too.
declare function CreateObject(model: ModelHash, x: number, y: number, z: number, isNetwork: boolean, netMissionEntity: boolean, doorFlag: boolean): number;
declare function CreateObjectNoOffset(model: ModelHash, x: number, y: number, z: number, isNetwork: boolean, netMissionEntity: boolean, doorFlag: boolean): number;
declare function DeleteObject(object: number): void;
declare function RequestAnimDict(dict: string): void;
declare function HasAnimDictLoaded(dict: string): boolean;
declare function RemoveAnimDict(dict: string): void;
declare function DoesAnimDictExist(dict: string): boolean;
declare function TaskPlayAnim(ped: number, dict: string, name: string, blendIn: number, blendOut: number, duration: number, flag: number, playbackRate: number, lockX: boolean, lockY: boolean, lockZ: boolean): void;
declare function TaskPlayAnimAdvanced(ped: number, dict: string, name: string, posX: number, posY: number, posZ: number, rotX: number, rotY: number, rotZ: number, blendIn: number, blendOut: number, duration: number, flag: number, animTime: number, p14: number, p15: number): void;
declare function StopAnimTask(ped: number, dict: string, name: string, blendOut: number): void;
declare function IsEntityPlayingAnim(entity: number, dict: string, name: string, taskFlag: number): boolean;
declare function ClearPedTasks(ped: number): void;
declare function ClearPedTasksImmediately(ped: number): void;
declare function ClearPedSecondaryTask(ped: number): void;
declare function TaskStartScenarioInPlace(ped: number, name: string, timeToLeave: number, playEnterAnim: boolean): void;
declare function TaskStartScenarioAtPosition(ped: number, name: string, x: number, y: number, z: number, heading: number, duration: number, sittingScenario: boolean, teleport: boolean): void;
declare function IsPedUsingScenario(ped: number, name: string): boolean;
declare function IsPedUsingAnyScenario(ped: number): boolean;
/** SixM: a tagged bone id each game resolves to its own skeleton's index when it attaches. */
declare function GetPedBoneIndex(ped: number, boneId: number): number;
declare function AttachEntityToEntity(entity1: number, entity2: number, boneIndex: number, xPos: number, yPos: number, zPos: number, xRot: number, yRot: number, zRot: number, p9: boolean, useSoftPinning: boolean, collision: boolean, isPed: boolean, vertexIndex: number, fixedRot: boolean): void;
declare function DetachEntity(entity: number, dynamic: boolean, collision: boolean): void;
declare function GetEntityAttachedTo(entity: number): number;
declare function IsEntityAttached(entity: number): boolean;
declare function IsEntityAttachedToEntity(from: number, to: number): boolean;
// SixM v0.2 (protocol 17): wanted levels and police. The server's rules for this player's routing bucket come first:
// scripts can only lower the maximum or turn services off. Only the local player's level can be set here.
declare function GetPlayerWantedLevel(player: number): number;
declare function IsPlayerWantedLevelGreater(player: number, wantedLevel: number): boolean;
declare function SetPlayerWantedLevel(player: number, wantedLevel: number, delayedResponse: boolean): void;
declare function SetPlayerWantedLevelNoDrop(player: number, wantedLevel: number, delayedResponse: boolean): void;
declare function SetPlayerWantedLevelNow(player: number, delayedResponse: boolean): void;
declare function ClearPlayerWantedLevel(player: number): void;
declare function SetMaxWantedLevel(maxWantedLevel: number): void;
declare function GetMaxWantedLevel(): number;
/** FiveM's `ENABLE_DISPATCH_SERVICE`. */
declare function EnableDispatchService(dispatchService: number, toggle: boolean): void;
/** Alias of `EnableDispatchService`. */
declare function SetDispatchServiceActive(dispatchService: number, toggle: boolean): void;
/** SixM extra. */
declare function IsDispatchServiceActive(dispatchService: number): boolean;
// SixM v0.2 (protocol 11): boats, aircraft and trains. Changes reach other players through the vehicle's owner.
/** 0 deploy, 1 retract (moving), 2 deploy (moving), 3 retract. */
declare function ControlLandingGear(vehicle: number, state: number): void;
declare function GetLandingGearState(vehicle: number): number;
declare function SetHeliBladesFullSpeed(vehicle: number): void;
declare function SetHeliBladesSpeed(vehicle: number, speed: number): void;
declare function SetVehicleFlightNozzlePosition(vehicle: number, angle: number): void;
declare function GetVehicleFlightNozzlePosition(vehicle: number): number;
declare function SetBoatAnchor(vehicle: number, toggle: boolean): void;
declare function IsBoatAnchored(vehicle: number): boolean;
declare function SetVehicleEngineOn(vehicle: number, value: boolean, instantly: boolean, disableAutoStart: boolean): void;
declare function GetIsVehicleEngineRunning(vehicle: number): boolean;
// SixM v0.2 (protocol 25): siren, headlights and indicators. Headlights, indicators and a muted siren read as a script here set them.
declare function SetVehicleSiren(vehicle: number, toggle: boolean): void;
declare function IsVehicleSirenOn(vehicle: number): boolean;
/** The siren's lights without its sound. */
declare function SetVehicleHasMutedSirens(vehicle: number, toggle: boolean): void;
declare function IsVehicleSirenAudioOn(vehicle: number): boolean;
/** 0 up to the game, 1 off, 2 on. */
declare function SetVehicleLights(vehicle: number, state: number): void;
declare function SetVehicleFullbeam(vehicle: number, toggle: boolean): void;
/** Whether the vehicle is known, then lights and high beams as 1 or 0. */
declare function GetVehicleLightsState(vehicle: number): [boolean, number, number];
/** turnSignal: 1 left, 0 right. */
declare function SetVehicleIndicatorLights(vehicle: number, turnSignal: number, toggle: boolean): void;
/** 0 none, 1 left, 2 right, 3 both. */
declare function GetVehicleIndicatorLights(vehicle: number): number;
// SixM v0.2 (protocol 38): parts by slot, and how fast this player's car burns fuel.
/** Nothing to choose: GTA VI has no mod kits. */
declare function SetVehicleModKit(vehicle: number, modKit: number): void;
declare function GetVehicleModKit(vehicle: number): number;
/** modType is one of the car's slots (`SixM.GetVehicleModSlots`); FiveM's own numbers name none. */
declare function GetNumVehicleMods(vehicle: number, modType: number): number;
/** -1: none. */
declare function GetVehicleMod(vehicle: number, modType: number): number;
declare function SetVehicleMod(vehicle: number, modType: number, modIndex: number, customTires: boolean): void;
declare function RemoveVehicleMod(vehicle: number, modType: number): void;
/** On until a script turns it off: GTA VI burns fuel by itself. */
declare function SetFuelConsumptionState(state: boolean): void;
declare function GetFuelConsumptionState(): boolean;
declare function SetFuelConsumptionRateMultiplier(multiplier: number): void;
declare function GetFuelConsumptionRateMultiplier(): number;
declare function DoesVehicleUseFuel(vehicle: number): boolean;
/** Only 'fPetrolTankVolume' (litres); 0 for every other field. */
declare function GetVehicleHandlingFloat(vehicle: number, class_: string, fieldName: string): number;
/** Puts a vehicle back on its wheels where it is. */
declare function SetVehicleOnGroundProperly(vehicle: number): boolean;
/** 1 upright, 0 on its side, -1 upside down. */
declare function GetEntityUprightValue(entity: number): number;
declare function IsEntityUpsidedown(entity: number): boolean;
/** Whether it leans at most `angle` degrees. */
declare function IsEntityUpright(entity: number, angle: number): boolean;
declare function SetTrainSpeed(train: number, speed: number): void;
declare function SetTrainCruiseSpeed(train: number, speed: number): void;
declare function SetTrainStopsForStations(train: number, toggle: boolean): void;
declare function GetTrainCarriageIndex(train: number): number;
declare function IsThisModelAPlane(model: number | string): boolean;
declare function IsThisModelAHeli(model: number | string): boolean;
declare function IsThisModelABoat(model: number | string): boolean;
declare function IsThisModelATrain(model: number | string): boolean;
/** Not available yet on GTA VI: logs once and returns 0. */
declare function CreateMissionTrain(variation: number, x: number, y: number, z: number, direction: boolean): number;

// SixM v0.2 (protocol 15): game sounds. Ids come from GetSoundId, or -1 for a sound freed when it ends. With
// isNetwork set, coordinate and entity sounds are heard by players of the same routing bucket within range
// (0 = 60 m, at most 500 m) until StopSound, ReleaseSoundId, the sound's end or its resource's stop.
/** A free sound id (1-65535), or -1 when all 100 are taken. */
declare function GetSoundId(): number;
declare function ReleaseSoundId(soundId: number): void;
declare function StopSound(soundId: number): void;
declare function HasSoundFinished(soundId: number): boolean;
declare function SetVariableOnSound(soundId: number, variable: string, value: number): void;
declare function PlaySound(soundId: number, audioName: string, audioRef: string | number, p3?: boolean, p4?: number, p5?: boolean): void;
declare function PlaySoundFrontend(soundId: number, audioName: string, audioRef: string | number, p3?: boolean): void;
declare function PlaySoundFromCoord(soundId: number, audioName: string, x: number, y: number, z: number, audioRef: string | number, isNetwork: boolean, range: number, p8?: boolean): void;
declare function PlaySoundFromEntity(soundId: number, audioName: string, entity: number, audioRef: string | number, isNetwork: boolean, p5?: number): void;

// Network entities: what server scripts create, in this player's game while the player is near it.
/** This game's handle for a network ID; 0 while the entity isn't here (too far away, still loading, or gone). */
declare function NetworkGetEntityFromNetworkId(netId: number): number;
/** The network ID of an entity; 0 for one that only this game has. */
declare function NetworkGetNetworkIdFromEntity(entity: number): number;
declare function NetToVeh(netId: number): number;
declare function NetToPed(netId: number): number;
declare function NetToObj(netId: number): number;
declare function NetToEnt(netId: number): number;
declare function VehToNet(vehicle: number): number;
declare function PedToNet(ped: number): number;
declare function ObjToNet(object: number): number;
/** Whether the server has an entity with this network ID, here or far away. */
declare function NetworkDoesNetworkIdExist(netId: number): boolean;
/** Whether the entity with this network ID is in this game now. */
declare function NetworkDoesEntityExistWithNetworkId(netId: number): boolean;
declare function NetworkGetEntityIsNetworked(entity: number): boolean;
declare function NetworkGetEntityIsLocal(entity: number): boolean;
/** The player whose game decides where the entity is (-1: no such entity). */
declare function NetworkGetEntityOwner(entity: number): number;
declare function NetworkHasControlOfEntity(entity: number): boolean;
declare function NetworkHasControlOfNetworkId(netId: number): boolean;
/** The server gives control on its own (to who drives a vehicle, or is near it); this answers whether you have it now. */
declare function NetworkRequestControlOfEntity(entity: number): boolean;
declare function NetworkRequestControlOfNetworkId(netId: number): boolean;
/** A network entity's state bag. Its owner's writes reach everyone; `set(key, value, false)` stays in this game. */
declare function Entity(handle: number): { state: StateBag };
/** The entity of a bag named `entity:<network ID>`; 0 if it isn't here. */
declare function GetEntityFromStateBagName(bagName: string): number;
/** The player of a bag named `player:<server ID>`; 0 if there is none. */
declare function GetPlayerFromStateBagName(bagName: string): number;
