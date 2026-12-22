-- Historical rehearsal script: install as server.lua only in a stopped scratch host.
local PREFIX = 'venue-schema:'

RegisterCommand('schema-rehearsal-v1-seed', function(source, args)
    if source ~= 0 or #args ~= 0 then return end
    local ok, why = pcall(function()
        local handle = StartFindKvp(PREFIX)
        if handle < 0 then return 'storage unavailable' end
        local found, existing = pcall(FindKvp, handle)
        EndFindKvp(handle)
        if not found then return 'storage unavailable' end
        if existing then return 'seed refused: namespace not empty' end
        if not SixMCommitResourceKvpBatch({
            { PREFIX .. 'version', '1' },
            { PREFIX .. 'mode', 'open' },
            { PREFIX .. 'minutes', '7' },
        }) then return 'storage unavailable' end
        if GetResourceKvpString(PREFIX .. 'version') ~= '1'
            or GetResourceKvpString(PREFIX .. 'mode') ~= 'open'
            or GetResourceKvpString(PREFIX .. 'minutes') ~= '7' then
            return 'seed readback failed'
        end
        return 'v1 seed verified: open for 7 minutes'
    end)
    print('schema rehearsal: ' .. (ok and why or 'storage unavailable'))
end, true)
