-- SixM's Lua typings: what server and client scripts both have (docs/sixm/scripting.md).

---The player who sent the event being handled ('' for local events). Copy it before the first Wait.
---@type number|string
source = nil

---@class vector2
---@field [integer] number
---@field x number
---@field y number
---@operator add(vector2|number): vector2
---@operator sub(vector2|number): vector2
---@operator mul(vector2|number): vector2
---@operator div(vector2|number): vector2
---@operator idiv(vector2|number): vector2
---@operator mod(vector2|number): vector2
---@operator unm: vector2
---@operator len: number

---@class vector3
---@field [integer] number
---@field x number
---@field y number
---@field z number
---@operator add(vector3|number): vector3
---@operator sub(vector3|number): vector3
---@operator mul(vector3|number): vector3
---@operator div(vector3|number): vector3
---@operator idiv(vector3|number): vector3
---@operator mod(vector3|number): vector3
---@operator unm: vector3
---@operator len: number

---@class vector4
---@field [integer] number
---@field x number
---@field y number
---@field z number
---@field w number
---@operator add(vector4|number): vector4
---@operator sub(vector4|number): vector4
---@operator mul(vector4|number): vector4
---@operator div(vector4|number): vector4
---@operator idiv(vector4|number): vector4
---@operator mod(vector4|number): vector4
---@operator unm: vector4
---@operator len: number

---A rotation. The arithmetic of vectors, and `q * vector3` turns the vector. `w` comes first.
---@class quat
---@field [integer] number
---@field w number
---@field x number
---@field y number
---@field z number
---@field angle number degrees around `axis`
---@field axis vector3
---@operator add(quat): quat
---@operator sub(quat): quat
---@operator mul(quat): quat
---@operator mul(vector3): vector3
---@operator mul(number): quat
---@operator unm: quat
---@operator len: number

---Each takes its components, or vectors that have them: `vector4(coords, heading)`.
---@return vector2
function vector2(x, y) end
---@return vector3
function vector3(x, y, z) end
---@return vector4
function vector4(x, y, z, w) end
vec2, vec3, vec4 = vector2, vector3, vector4
---The vector of as many components as it gets, 1 to 4. One is the number itself.
---@return number|vector2|vector3|vector4
function vector(...) end
vec = vector
---@param x number
---@return number
function vector1(x) end
vec1 = vector1

---A quaternion from its four components, from degrees around an axis, or from one vector to another.
---@param w number
---@param x number
---@param y number
---@param z number
---@return quat
---@overload fun(degrees: number, axis: vector3): quat
---@overload fun(from: vector3, to: vector3): quat
function quat(w, x, y, z) end

---@param a vector2|vector3|vector4|quat
---@param b vector2|vector3|vector4|quat
---@return number
function dot(a, b) end
---@param a vector3
---@param b vector3
---@return vector3
---@overload fun(a: vector2, b: vector2): number
---@overload fun(a: quat, b: quat): quat
---@overload fun(a: quat, b: vector3): vector3
---@overload fun(a: vector3, b: quat): vector3
function cross(a, b) end
---The opposite rotation.
---@param q quat
---@return quat
function inv(q) end
---From x (a = 0) to y (a = 1) along the curve between them.
---@generic T
---@param x T
---@param y T
---@param a number
---@return T
function slerp(x, y, a) end
---The vector with a length of 1.
---@generic T
---@param v T
---@return T
function norm(v) end

---SixM: a vector's length, the same as `#v`.
---@param v vector2|vector3|vector4|quat
---@return number
function vector_length(v) end

---A player on record (docs/sixm/player-records.md). `source` is the server ID of one who is here. Times are Unix
---seconds, `playTime` is in seconds.
---@class SixMFoundPlayer
---@field identifier string
---@field name string
---@field source integer?
---@field lastVisit integer
---@field playTime integer
---@field notes integer
---@field warnings integer
---@field kicks integer
---@field bans integer
---@field banned boolean

---A note, warning, kick or ban. `expiration` is a ban's end, or false.
---@class SixMPlayerAction
---@field id string
---@field type 'note'|'warn'|'kick'|'ban'
---@field timestamp integer
---@field author string
---@field reason string
---@field expiration integer|false?
---@field confirmed boolean?
---@field revoked boolean
---@field revokedBy string?
---@field state string

---@class SixMPlayerRecord: SixMFoundPlayer
---@field names string[]
---@field firstVisit integer
---@field visits integer
---@field actions SixMPlayerAction[]

---One thing a ped wears: a GTA VI item and its variant, as hashes.
---@class SixMVehicleProperties # what SixM.GetVehicleProperties gives; SetVehicleProperties leaves alone what is missing
---@field model? number
---@field lockStatus? number
---@field doorsOpen? number[]
---@field doorsBroken? number[]
---@field windowsBroken? number[]
---@field windowsDown? number[]
---@field tyresBurst? number[]
---@field tyresCanBurst? boolean
---@field bodyHealth? number
---@field engineHealth? number
---@field tankHealth? number
---@field dirtLevel? number
---@field fuelLevel? number # litres
---@field fuelCapacity? number
---@field parts? number[] # the game's hashes
---@field plate? string
---@field dents? string # text only SetVehicleProperties reads

---@class SixMOutfitItem
---@field item integer
---@field variant integer

---An outfit as scripts may write it: each item as its hash, its name, or "0x..." in hexadecimal. Without a variant it
---gets the item's plain one.
---@alias SixMOutfitInput { item: number|string, variant?: number|string }[]

---What one of FiveM's clothing numbers stands for (docs/sixm/clothing.md). Leave texture or model out for any; no items
---means nothing is worn there.
---@class SixMClothingEntry
---@field component? integer
---@field prop? integer
---@field drawable integer
---@field texture? integer
---@field model? number|string
---@field items SixMOutfitInput

---Read and assign keys; `bag:set(key, value, replicated)` controls replication.
---@class StateBag
---@field [string] any
local StateBag = {}
---@param key string
---@param value any
---@param replicated? boolean
function StateBag:set(key, value, replicated) end

---@type StateBag
GlobalState = nil

---Offers functions with `exports('name', fn)`; calls them with `exports.resource:name(...)`.
---@class SixMExports
---@field [string] any
---@overload fun(name: string, fn: function)
exports = {}

Citizen = {}
---@param fn fun()
function Citizen.CreateThread(fn) end
---As CreateThread, but the thread runs up to its first Wait before this returns.
---@param fn fun()
function Citizen.CreateThreadNow(fn) end
---Pauses the calling thread (0: until the next tick).
---@param ms number
function Citizen.Wait(ms) end
---@param ms number
---@param fn fun()
---@return integer id for ClearTimeout
function Citizen.SetTimeout(ms, fn) end
---@param id integer
function Citizen.ClearTimeout(id) end
---Pauses the calling thread until the promise is settled. Returns its value, or raises its reason.
---@param p SixMPromise
---@return any
function Citizen.Await(p) end
---@param text string
function Citizen.Trace(text) end

---@param fn fun()
function CreateThread(fn) end
---As CreateThread, but the thread runs up to its first Wait before this returns.
---@param fn fun()
function CreateThreadNow(fn) end
---Pauses the calling thread (0: until the next tick).
---@param ms number
function Wait(ms) end
---@param ms number
---@param fn fun()
---@return integer id for ClearTimeout
function SetTimeout(ms, fn) end
---@param id integer
function ClearTimeout(id) end

---A value that comes later: what calling a function of the other side gives.
---@class SixMPromise
---@field state integer 0 until it is settled, then 3 (resolved) or 4 (rejected)
---@field value any
local SixMPromise = {}
---@param value? any
---@return SixMPromise
function SixMPromise:resolve(value) end
---@param reason? any
---@return SixMPromise
function SixMPromise:reject(reason) end
---@param done? fun(value: any): any
---@param failed? fun(reason: any): any
---@return SixMPromise
function SixMPromise:next(done, failed) end

promise = {}
---@return SixMPromise
function promise.new() end
---@param list SixMPromise[]
---@return SixMPromise
function promise.all(list) end
---@param list SixMPromise[]
---@return SixMPromise
function promise.first(list) end
---@param list any[]
---@param fn fun(item: any): SixMPromise
---@return SixMPromise
function promise.map(list, fn) end

---The hash of a name, as GetHashKey. FiveM's `name` in backticks gives the same number.
---@param name string
---@return integer
function joaat(name) end
---MessagePack, as events carry it. Functions can't be packed.
msgpack = {}
---@param value any
---@return string
function msgpack.pack(value) end
---An event's arguments, for TriggerClientEventInternal and the like.
---@param ... any
---@return string
function msgpack.pack_args(...) end
---@param data string
---@return any
function msgpack.unpack(data) end
---TriggerEvent with arguments from msgpack.pack_args.
---@param eventName string
---@param data string
---@param length? integer
function TriggerEventInternal(eventName, data, length) end
---A copy of the table and its metatable; tables in it stay shared.
---@generic T: table
---@param t T
---@return T
function table.clone(t) end
---Empties the table.
---@generic T: table
---@param t T
---@return T
function table.wipe(t) end
---An empty table (Lua makes room as it fills).
---@return table
function table.create(items, pairs) end
---@return 'empty'|'array'|'hash'|'mixed'|nil
function table.type(t) end

---@class SixMEventHandler
---@field name string

---@param eventName string
---@param callback fun(...)
---@return SixMEventHandler
function AddEventHandler(eventName, callback) end
---Takes what AddEventHandler returned.
---@param handler SixMEventHandler
function RemoveEventHandler(handler) end
---Lets the other side send `eventName`, and handles it when a callback is given.
---@param eventName string
---@param callback? fun(...)
---@return SixMEventHandler?
function RegisterNetEvent(eventName, callback) end
---SixM: returns true if a handler called CancelEvent.
---@param eventName string
---@param ... any
---@return boolean
function TriggerEvent(eventName, ...) end

---@param name string
---@param handler fun(source: number, args: string[], raw: string)
---@param restricted? boolean
---@return number id for `UnregisterCommand`
function RegisterCommand(name, handler, restricted) end

---A player's state bag.
---@param id number|string
---@return { state: StateBag }
function Player(id) end

---@param key string?
---@param bagName string?
---@param handler fun(bagName: string, key: string, value: any, reserved: number, replicated: boolean)
---@return number
function AddStateBagChangeHandler(key, bagName, handler) end

---Calls `handler` when a matching convar's value changes. `filter` is a name, a pattern such as 'hud:*', or nil for all.
---@param filter string?
---@param handler fun(name: string, reserved: any)
---@return number cookie
function AddConvarChangeListener(filter, handler) end

json = {}
---@param value any
---@return string
function json.encode(value) end
---@param text string
---@return any
function json.decode(text) end

SixM = {}
