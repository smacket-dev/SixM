// SixM JavaScript and TypeScript typings: what server and client scripts both have.
// Written from FiveM's public JavaScript scripting documentation (docs.fivem.net) and SixM's own API;
// see docs/sixm/scripting.md#javascript. Reference it from a resource's tsconfig.json together with
// server.d.ts or client.d.ts:
//
//   { "compilerOptions": { "target": "ES2020", "lib": ["ES2020"], "types": [] },
//     "files": ["<sixm>/crates/sixm-js/types/server.d.ts", "server.ts"] }
//
// Values passed to events, exports, natives and state bags are copied: null, booleans, numbers,
// strings, arrays and plain objects. Functions cross to exports and local events (emit), as references. Promises can't
// cross, and neither can functions in network events, state bags and natives.

/** A value that can cross between resources, languages and the network. */
type SixMValue = null | undefined | boolean | number | string | SixMValue[] | { [key: string]: SixMValue };

/** `[x, y, z]`, as natives return vectors. `.x`, `.y` and `.z` read and write the same numbers. */
type Vector3 = [number, number, number] & { x: number; y: number; z: number };

/** A state bag: read and assign keys; `set(key, value, replicated)` controls replication. A read gives a copy: assign the
 * key again after changing an object or array. */
interface StateBag {
    [key: string]: any;
    /** null removes the key. An object or array takes 8 KiB at most, as sent. */
    set(key: string, value: SixMValue, replicated: boolean): void;
}

/** FiveM's `CitizenExports`: extend it to type other resources' exports. */
interface CitizenExports {
    /** Offers `fn` to other resources (Lua or JavaScript) as `exports.<this resource>.<name>`. */
    (name: string, fn: (...args: any[]) => any): void;
    [resource: string]: { [exportName: string]: (...args: any[]) => any };
}

declare var exports: CitizenExports;
/** The player who sent the event being handled ("" for local events), during the synchronous part of a handler. */
declare var source: number | string;
declare var global: typeof globalThis;
declare var GlobalState: StateBag;

declare var console: {
    log(...args: any[]): void;
    info(...args: any[]): void;
    debug(...args: any[]): void;
    trace(...args: any[]): void;
    warn(...args: any[]): void;
    /** Logged as a script error. */
    error(...args: any[]): void;
};

// Timers. Each callback runs on its own time budget (250 ms by default).
declare function setTimeout(fn: (...args: any[]) => void, ms?: number, ...args: any[]): number;
declare function setInterval(fn: (...args: any[]) => void, ms?: number, ...args: any[]): number;
declare function setImmediate(fn: (...args: any[]) => void, ...args: any[]): number;
declare function clearTimeout(id?: number): void;
declare function clearInterval(id?: number): void;
declare function clearImmediate(id?: number): void;
/** Runs `fn` every server or game frame; a tick returning a promise is not run again until it settles. */
declare function setTick(fn: () => void | Promise<void>): number;
declare function clearTick(id: number): void;
/** SixM: resolves after `ms` milliseconds (`await Wait(100)`). */
declare function Wait(ms: number): Promise<void>;
/** SixM: the same as `Wait`. */
declare function Delay(ms: number): Promise<void>;

// Events.
declare function on(eventName: string, callback: (...args: any[]) => void): void;
declare function addEventListener(eventName: string, callback: (...args: any[]) => void): void;
declare function AddEventHandler(eventName: string, callback: (...args: any[]) => void): void;
declare function removeEventListener(eventName: string, callback: (...args: any[]) => void): void;
declare function RemoveEventHandler(eventName: string, callback: (...args: any[]) => void): void;
/** Handles `eventName` when the other side sends it (only registered events are accepted from the network). */
declare function onNet(eventName: string, callback: (...args: any[]) => void): void;
declare function addNetEventListener(eventName: string, callback: (...args: any[]) => void): void;
declare function RegisterNetEvent(eventName: string, callback?: (...args: any[]) => void): void;
declare function emit(eventName: string, ...args: SixMValue[]): void;
declare function TriggerEvent(eventName: string, ...args: SixMValue[]): void;
declare function CancelEvent(): void;
declare function WasEventCanceled(): boolean;
/** Not in SixM yet: throws. */
declare function addRawEventListener(eventName: string, callback: (...args: any[]) => void): void;
declare function addRawEventHandler(eventName: string, callback: (...args: any[]) => void): void;

// Commands and convars.
declare function RegisterCommand(name: string, handler: (source: number, args: string[], raw: string) => void, restricted: boolean): number;
/** Takes back a command of this resource, by the id `RegisterCommand` returned. */
declare function UnregisterCommand(id: number): void;
declare function ExecuteCommand(commandString: string): void;
declare function GetConvar(name: string, defaultValue: string): string;
declare function GetConvarInt(name: string, defaultValue: number): number;
declare function GetConvarFloat(name: string, defaultValue: number): number;
/** 'true' and '1' read as true, 'false' and '0' as false, anything else as `defaultValue`. */
declare function GetConvarBool(name: string, defaultValue: boolean): boolean;
/** Calls `handler` when a matching convar's value changes. `filter` is a name, a pattern such as 'hud:*', or null for all. Returns a cookie. */
declare function AddConvarChangeListener(filter: string | null, handler: (name: string, reserved: any) => void): number;
declare function RemoveConvarChangeListener(cookie: number): void;

// Resources.
declare function GetCurrentResourceName(): string;
declare function GetInvokingResource(): string | null;
/** Forgets a timeout of Lua's SetTimeout; JavaScript's own are clearTimeout's. */
declare function ClearTimeout(id: number): void;
/** Whether this script runs on the server. */
declare function IsDuplicityVersion(): boolean;
/** `gta6` on a client, `fxserver` on the server. */
declare function GetGameName(): string;
declare function GetResourceState(resourceName: string): 'started' | 'starting' | 'stopping' | 'stopped' | 'missing';
/** How many resources run on this side. */
declare function GetNumResources(): number;
/** The name of running resource `index`, counted from 0 in the order of names. */
declare function GetResourceByFindIndex(index: number): string | null;
declare function GetGameTimer(): number;
/** Starts an entry of its own in a `profiler` recording. It ends with ProfilerExitScope, or with the call it began in. */
declare function ProfilerEnterScope(scopeName: string): void;
declare function ProfilerExitScope(): void;
declare function ProfilerIsRecording(): boolean;

// State bags.
declare function Player(id: number | string): { state: StateBag };
declare function AddStateBagChangeHandler(
    key: string | null,
    bagName: string | null,
    handler: (bagName: string, key: string, value: any, reserved: number, replicated: boolean) => void,
): number;
declare function RemoveStateBagChangeHandler(cookie: number): void;

// Resource files (docs/sixm/assets.md): null for a missing file or a path leaving the resource.
declare function LoadResourceFile(resourceName: string, fileName: string): string | null;
// Server only (false on the client): writes into the calling resource's own folder. dataLength -1 writes all of data.
declare function SaveResourceFile(resourceName: string, fileName: string, data: string, dataLength?: number): boolean;

// Resource KVP (kept on disk across restarts).
declare function SetResourceKvp(key: string, value: string): void;
declare function SetResourceKvpNoSync(key: string, value: string): void;
declare function SetResourceKvpInt(key: string, value: number): void;
declare function SetResourceKvpIntNoSync(key: string, value: number): void;
declare function SetResourceKvpFloat(key: string, value: number): void;
declare function SetResourceKvpFloatNoSync(key: string, value: number): void;
declare function GetResourceKvpString(key: string): string | null;
declare function GetResourceKvpInt(key: string): number;
declare function GetResourceKvpFloat(key: string): number;
declare function DeleteResourceKvp(key: string): void;
declare function DeleteResourceKvpNoSync(key: string): void;
declare function FlushResourceKvp(): void;
declare function StartFindKvp(prefix: string): number;
declare function FindKvp(handle: number): string | null;
declare function EndFindKvp(handle: number): void;

// Entities (both sides).
declare function DoesEntityExist(entity: number): boolean;
declare function GetEntityCoords(entity: number): Vector3;
declare function GetEntityHeading(entity: number): number;
declare function GetEntityModel(entity: number): number;
declare function GetPlayerName(player: number | string): string | null;
declare function GetPlayerPed(player: number | string): number;

// SixM v0.2 (protocol 38): vehicles' locks, damage, plates and fuel (both sides). Doors, windows and tyres count from 0.
// A client's changes reach others when this player owns the vehicle.
/** FiveM's door lock status: 0 none, 1 unlocked, 2 locked, and so on. */
declare function SetVehicleDoorsLocked(vehicle: number, doorLockStatus: number): void;
declare function GetVehicleDoorLockStatus(vehicle: number): number;
declare function SetVehicleDoorOpen(vehicle: number, doorIndex: number, loose: boolean, openInstantly: boolean): void;
declare function SetVehicleDoorShut(vehicle: number, doorIndex: number, closeInstantly: boolean): void;
declare function SetVehicleDoorBroken(vehicle: number, doorIndex: number, deleteDoor: boolean): void;
/** 0 shut, 7 open. */
declare function GetVehicleDoorStatus(vehicle: number, doorIndex: number): number;
declare function IsVehicleDoorDamaged(vehicle: number, doorIndex: number): boolean;
declare function RollDownWindow(vehicle: number, windowIndex: number): void;
declare function RollUpWindow(vehicle: number, windowIndex: number): void;
declare function SmashVehicleWindow(vehicle: number, windowIndex: number): void;
declare function RemoveVehicleWindow(vehicle: number, windowIndex: number): void;
declare function IsVehicleWindowIntact(vehicle: number, windowIndex: number): boolean;
declare function SetVehicleTyreBurst(vehicle: number, index: number, onRim: boolean, damage: number): void;
declare function SetVehicleTyreFixed(vehicle: number, tyreIndex: number): void;
declare function IsVehicleTyreBurst(vehicle: number, wheelID: number, completely: boolean): boolean;
declare function SetVehicleTyresCanBurst(vehicle: number, toggle: boolean): void;
declare function GetVehicleTyresCanBurst(vehicle: number): boolean;
/** 0 to 1000. */
declare function SetVehicleBodyHealth(vehicle: number, value: number): void;
declare function GetVehicleBodyHealth(vehicle: number): number;
/** 0 to 1000; FiveM's values below 0 count as 0. */
declare function SetVehicleEngineHealth(vehicle: number, health: number): void;
declare function GetVehicleEngineHealth(vehicle: number): number;
declare function SetVehiclePetrolTankHealth(vehicle: number, health: number): void;
declare function GetVehiclePetrolTankHealth(vehicle: number): number;
/** 0 to 15. */
declare function SetVehicleDirtLevel(vehicle: number, dirtLevel: number): void;
declare function GetVehicleDirtLevel(vehicle: number): number;
declare function SetVehicleFixed(vehicle: number): void;
/** Takes the dents out and nothing else. */
declare function SetVehicleDeformationFixed(vehicle: number): void;
/** Eight capital letters, digits or spaces. */
declare function SetVehicleNumberPlateText(vehicle: number, plateText: string): void;
declare function GetVehicleNumberPlateText(vehicle: number): string | null;
/** Litres. */
declare function SetVehicleFuelLevel(vehicle: number, level: number): void;
declare function GetVehicleFuelLevel(vehicle: number): number;

/** SixM: a vehicle as plain data. What `SetVehicleProperties` isn't given stays as it is. */
interface SixMVehicleProperties {
    model?: number;
    lockStatus?: number;
    /** Door numbers, and so on. */
    doorsOpen?: number[];
    doorsBroken?: number[];
    windowsBroken?: number[];
    windowsDown?: number[];
    tyresBurst?: number[];
    tyresCanBurst?: boolean;
    bodyHealth?: number;
    engineHealth?: number;
    tankHealth?: number;
    dirtLevel?: number;
    /** Litres. */
    fuelLevel?: number;
    fuelCapacity?: number;
    /** The game's hashes of what is fitted. */
    parts?: number[];
    plate?: string;
    /** Text only `SetVehicleProperties` reads. */
    dents?: string;
}
