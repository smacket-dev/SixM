-- SixM's Lua typings for client scripts (and shared scripts on the client).

---The local player's state bag; replicated writes go to the server.
---@type { state: StateBag }
LocalPlayer = nil

---@param callbackType string
---@param callback fun(data: any, cb: fun(result?: any))
---@return SixMEventHandler
function RegisterNUICallback(callbackType, callback) end
---@param callbackType string
---@param callback fun(data: any, cb: fun(result?: any))
---@return SixMEventHandler
function RegisterNuiCallback(callbackType, callback) end

---The hash of a name, as GetHashKey.
---@param name string
---@return number
function joaat(name) end

---A network entity's state bag (this game's handle). Its owner's writes reach everyone; `state:set(key, value, false)`
---stays in this game.
---@param handle integer
---@return { state: StateBag }
function Entity(handle) end

---TriggerServerEvent with arguments from msgpack.pack_args.
---@param eventName string
---@param data string
---@param length? integer
function TriggerServerEventInternal(eventName, data, length) end
---@param eventName string
---@param data string
---@param length integer
---@param bps integer
---@return integer
function TriggerLatentServerEventInternal(eventName, data, length, bps) end
