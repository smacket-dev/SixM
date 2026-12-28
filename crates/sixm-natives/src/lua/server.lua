-- SixM's Lua typings for server scripts (and shared scripts on the server).

---The state bag of an entity a server script created (its handle, not a network ID).
---@param handle number
---@return { state: StateBag }
function Entity(handle) end

---@param eventName string
---@param callback? fun(...)
---@return SixMEventHandler?
function RegisterServerEvent(eventName, callback) end

---What `playerConnecting` handlers get as their third argument: fun(name, setKickReason, deferrals).
---@class SixMDeferrals
---@field defer fun()
---@field update fun(text: string)
---@field presentCard fun(card: table|string, callback?: fun(data: table, rawData: string)) Shows an Adaptive Card (a table or JSON); the callback gets each answer.
---@field done fun(reason?: string)
---@field handover fun(data: table)

---@class SixMHttpOptions
---@field followLocation? boolean Follow redirects (default true).
---@field timeout? number SixM: milliseconds (default 15000, at most 30000).

---Sends a request in the background. `status` is 0 when no answer came, with the reason in `errorData`.
---@param url string
---@param callback fun(status: number, body: string?, headers: table<string, string>, errorData: string?)|nil
---@param method? string
---@param data? string
---@param headers? table<string, string|number>
---@param options? SixMHttpOptions
---@return number
function PerformHttpRequest(url, callback, method, data, headers, options) end
---PerformHttpRequest that waits inside the calling thread.
---@param url string
---@param method? string
---@param data? string
---@param headers? table<string, string|number>
---@param options? SixMHttpOptions
---@return number status
---@return string? body
---@return table<string, string> headers
---@return string? errorData
function PerformHttpRequestAwait(url, method, data, headers, options) end

---Used by the stock resource oxmysql; use its MySQL functions instead (docs/sixm/database.md).
---@param kind string query, single, scalar, insert, update, prepare, rawExecute or transaction
---@param sql string|table
---@param params? any
---@param callback? fun(value: any, error: string?)
---@param loud? boolean Errors go to the log.
---@param caller? string
---@return number
function SixM.DatabaseQuery(kind, sql, params, callback, loud, caller) end

---@class SixMHttpRequest
---@field method string
---@field path string The path after /<resource>, with the query string.
---@field headers table<string, string>
---@field address string
---@field body string
---@field setDataHandler fun(callback: fun(data: string))

---@class SixMHttpResponse
---@field writeHead fun(status: number, headers?: table<string, string|number>)
---@field setHeader fun(name: string, value: string|number)
---@field setStatus fun(status: number)
---@field write fun(data: string)
---@field send fun(data?: string)

---Serves http://127.0.0.1:<health_port>/<resource>/... when the server's http_handlers setting is on; nil stops.
---@param handler fun(req: SixMHttpRequest, res: SixMHttpResponse)|nil
function SetHttpHandler(handler) end

---SixM: commits 1-16 of the resource's own KVP strings at once; false deletes a key. Raises an error on refusal.
---@param changes { [1]: string, [2]: string|false }[]
---@return true
function SixMCommitResourceKvpBatch(changes) end

---TriggerClientEvent with arguments from msgpack.pack_args.
---@param eventName string
---@param target integer|string
---@param data string
---@param length? integer
function TriggerClientEventInternal(eventName, target, data, length) end
---@param eventName string
---@param target integer|string
---@param data string
---@param length integer
---@param bps integer
---@return integer
function TriggerLatentClientEventInternal(eventName, target, data, length, bps) end

-- Files (docs/sixm/files.md). `io` and `os` are Lua's own, for this resource's folder and `@resource/path`; these are FiveM's additions.

---The names in a folder: `for name in io.readdir('@' .. GetCurrentResourceName() .. '/data'):lines() do`. Close it when done.
---@param path string
---@return file*?
---@return string? error
---@return integer? code
function io.readdir(path) end
---Nanoseconds since the resource started, to measure time with.
---@return integer
function os.nanotime() end
---Microseconds since 1970.
---@return integer
function os.microtime() end
---Nanoseconds since the last call.
---@return integer
function os.deltatime() end
---The processor's time-stamp counter.
---@return integer
function os.rdtsc() end
---@return integer counter
---@return integer processor Always 0.
function os.rdtscp() end
