const callbacks = {};
let nextId = 0;

function triggerServerCallback(name, cb, ...args) {
    callbacks[++nextId] = cb;
    emitNet('core:callback', name, nextId, ...args);
}

onNet('core:callback', (id, ...args) => {
    const cb = callbacks[id];
    delete callbacks[id];
    if (cb) cb(...args);
});

function showHelp(text) {
    BeginTextCommandDisplayHelp('STRING');
    AddTextComponentSubstringPlayerName(text);
    EndTextCommandDisplayHelp(0, false, true, -1);
}

for (const shop of Config.shops) {
    const [x, y, z] = shop.coords;
    const blip = AddBlipForCoord(x, y, z);
    SetBlipSprite(blip, 52);
    BeginTextCommandSetBlipName('STRING');
    AddTextComponentSubstringPlayerName(shop.name);
    EndTextCommandSetBlipName(blip);
}

setTick(async () => {
    const coords = GetEntityCoords(PlayerPedId());
    let near = false;
    Config.shops.forEach((shop, i) => {
        const d = distance(coords, shop.coords);
        if (d >= 20.0) return;
        near = true;
        const [x, y, z] = shop.coords;
        DrawMarker(1, x, y, z - 1.0, 0, 0, 0, 0, 0, 0, 1.5, 1.5, 1.0, 0, 120, 255, 100, false, true, 2, false, null, null, false);
        if (d >= 1.5) return;
        showHelp('Press ~INPUT_CONTEXT~ to buy water');
        if (IsControlJustReleased(0, 38)) {
            triggerServerCallback('shop:buy', (ok, money, inventory) => {
                console.log(`bought ${ok}, ${money} left, ${inventory.water || 0} water, at ${inventory.at.length === 3 ? 'vector3' : typeof inventory.at}`);
            }, i + 1, { item: 'water', count: 2 }, coords);
        }
    });
    if (!near) await Delay(500);
});
