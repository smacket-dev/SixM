-- Fictional author-owned data only. Exports return synchronously.
local SCHEMA = 1
local LABEL = 'Workshop'
local INTERVAL_SECONDS = 12
local catalog = { schema = SCHEMA, label = LABEL, intervalSeconds = INTERVAL_SECONDS }

exports('GetDisplayCatalog', function()
    -- SixM copies this value at the resource boundary; callers do not get this table.
    return catalog
end)
