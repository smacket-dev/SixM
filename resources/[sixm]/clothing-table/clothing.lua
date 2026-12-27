-- What FiveM's clothing numbers stand for on this server (docs/sixm/clothing.md). GTA VI has no component and drawable
-- numbers, so SetPedComponentVariation and SetPedPropIndex do nothing until you fill this in.
--
-- To find items: dress your character in the game, type /outfit, and copy the lines from the log.
--
-- component  0-11, or prop 0-13
-- drawable   the number scripts use
-- texture    leave it out for every texture
-- model      leave it out for every ped model
-- items      what is put on; {} for "nothing is worn there"

SixM.RegisterClothing({
    -- { component = 11, drawable = 15, items = {} },
    -- { component = 11, drawable = 5, items = { { item = 0x1234ABCD, variant = 0x44E21C90 } } },
    -- { component = 11, drawable = 5, texture = 1, items = { { item = 0x1234ABCD, variant = 0x5678ABCD } } },
    -- { prop = 0, drawable = 2, items = { { item = 0x2345ABCD } } },
})
