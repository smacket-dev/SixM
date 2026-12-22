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
