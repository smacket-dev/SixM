let out = 0;

async function spawnVehicle(model, spawn) {
    const hash = GetHashKey(model);
    RequestModel(hash);
    while (!HasModelLoaded(hash)) await Delay(0);
    const [x, y, z, heading] = spawn;
    const vehicle = CreateVehicle(hash, x, y, z, heading, true, false);
    SetModelAsNoLongerNeeded(hash);
    return vehicle;
}

onNet('garage:spawn', async (car, spawn) => {
    out = await spawnVehicle(car.model, spawn);
    SetPedIntoVehicle(PlayerPedId(), out, -1);
    SetResourceKvp('garage:last', JSON.stringify({ plate: car.plate, at: { x: spawn[0], y: spawn[1] } }));
    const last = JSON.parse(GetResourceKvpString('garage:last'));
    console.log(`out: ${last.plate} ${last.at.x.toFixed(1)}, heading ${spawn[3]}`);
});

RegisterCommand('garage', (source, args) => {
    const away = distance(GetEntityCoords(PlayerPedId()), Config.garage.coords);
    if (away > 10.0) return console.log(`too far: ${Math.floor(away)}`);
    if (out && DoesEntityExist(out)) {
        DeleteVehicle(out);
        out = 0;
        emitNet('garage:store', args[0]);
    } else {
        emitNet('garage:take', args[0]);
    }
}, false);
