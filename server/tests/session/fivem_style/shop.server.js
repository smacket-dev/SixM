const callbacks = {};
const registerServerCallback = (name, cb) => { callbacks[name] = cb; };

onNet('core:callback', (name, id, ...args) => {
    const src = global.source;
    if (callbacks[name]) callbacks[name](src, (...r) => emitNet('core:callback', src, id, ...r), ...args);
});

registerServerCallback('shop:buy', (src, cb, index, order, coords) => {
    const shop = Config.shops[index - 1];
    if (!shop || distance(GetEntityCoords(GetPlayerPed(src)), shop.coords) > 5.0 || distance(coords, shop.coords) > 5.0) return cb(false);
    const state = Player(src).state;
    const price = shop.items[order.item] * order.count;
    emit('bank:getAccount', src, (account) => {
        if (account.money < price) return cb(false, account.money, {});
        account.remove(price);
        const inventory = state.inventory || {};
        inventory[order.item] = (inventory[order.item] || 0) + order.count;
        inventory.at = coords;
        state.set('inventory', inventory, true);
        cb(true, account.money, inventory);
    });
});
