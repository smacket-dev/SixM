// Live server-only snapshot, not a persistent player identity or admission service.
exports('getBucketRoster', bucket => {
    if (!Number.isInteger(bucket) || bucket < 0 || bucket > 255) {
        throw new RangeError('Expected an integer routing bucket from 0 to 255');
    }
    return getPlayers().map(Number)
        .filter(id => Number.isInteger(id) && id > 0 && id <= 255 && GetPlayerRoutingBucket(id) === bucket)
        .sort((a, b) => a - b);
});
