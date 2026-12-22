// Optional headless selector. It never starts resources or loads game assets.
const selections = new Map();

const isBucket = bucket => Number.isInteger(bucket) && bucket >= 0 && bucket <= 255;
const isResource = name => typeof name === 'string' && /^[A-Za-z0-9_.-]{1,64}$/.test(name);
const isType = name => typeof name === 'string' && /^[a-z0-9_-]{1,48}$/.test(name);

function pair(gameResource, mapResource) {
    if (!isResource(gameResource) || !isResource(mapResource) || gameResource === mapResource ||
        GetResourceState(gameResource) !== 'started' || GetResourceState(mapResource) !== 'started') return null;

    if (GetNumResourceMetadata(gameResource, 'sixm_game_type') !== 1) return null;
    const gameType = GetResourceMetadata(gameResource, 'sixm_game_type', 0);
    if (!isType(gameType)) return null;
    const count = GetNumResourceMetadata(mapResource, 'sixm_map_for');
    if (count < 1 || count > 32) return null;
    let matches = false;
    for (let i = 0; i < count; i++) {
        const type = GetResourceMetadata(mapResource, 'sixm_map_for', i);
        if (!isType(type)) return null;
        if (type === gameType) matches = true;
    }
    return matches ? { gameResource, mapResource, gameType } : null;
}

exports('select', (bucket, gameResource, mapResource) => {
    if (!isBucket(bucket)) return false;
    const selected = pair(gameResource, mapResource);
    if (selected === null) return false;
    selections.set(bucket, selected);
    return true;
});

exports('getSelection', bucket => {
    if (!isBucket(bucket)) return null;
    const selected = selections.get(bucket);
    if (!selected) return null;
    const current = pair(selected.gameResource, selected.mapResource);
    if (current === null || current.gameType !== selected.gameType) {
        selections.delete(bucket);
        return null;
    }
    return { ...selected };
});

exports('clear', bucket => isBucket(bucket) && selections.delete(bucket));

on('onResourceStop', name => {
    if (GetResourceState(name) !== 'stopping') return;
    for (const [bucket, selected] of selections) {
        if (name === selected.gameResource || name === selected.mapResource) selections.delete(bucket);
    }
});
