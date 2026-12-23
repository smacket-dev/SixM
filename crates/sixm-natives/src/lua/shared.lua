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
---@operator unm: vector2

---@class vector3
---@field [integer] number
---@field x number
---@field y number
---@field z number
---@operator add(vector3|number): vector3
---@operator sub(vector3|number): vector3
---@operator mul(vector3|number): vector3
---@operator div(vector3|number): vector3
---@operator unm: vector3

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
---@operator unm: vector4

---@return vector2
function vector2(x, y) end
---@return vector3
function vector3(x, y, z) end
---@return vector4
function vector4(x, y, z, w) end
vec2, vec3, vec4 = vector2, vector3, vector4

---SixM: a vector's length (`#v` is its number of components).
---@param v vector2|vector3|vector4
---@return number
function vector_length(v) end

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
---Pauses the calling thread (0: until the next tick).
---@param ms number
function Citizen.Wait(ms) end
---@param ms number
---@param fn fun()
function Citizen.SetTimeout(ms, fn) end
---@param text string
function Citizen.Trace(text) end

---@param fn fun()
function CreateThread(fn) end
---Pauses the calling thread (0: until the next tick).
---@param ms number
function Wait(ms) end
---@param ms number
---@param fn fun()
function SetTimeout(ms, fn) end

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
