let job = null;
let blip = 0;

AddStateBagChangeHandler('job', null, (bagName, key, value) => {
    if (GetPlayerFromStateBagName(bagName) !== PlayerId()) return;
    if (blip) RemoveBlip(blip);
    blip = 0;
    job = value;
    if (!job) return;
    blip = AddBlipForCoord(...job.pos);
    SetBlipRoute(blip, true);
    console.log(`next stop: ${job.label} ${job.pos.length === 3 ? 'vector3' : typeof job.pos}`);
});

setTick(async () => {
    if (!job) return Delay(500);
    DrawMarker(1, ...job.pos, 0, 0, 0, 0, 0, 0, 2.0, 2.0, 1.0, 255, 200, 0, 120, false, false, 2, false, null, null, false);
    if (distance(GetEntityCoords(PlayerPedId()), job.pos) < 3.0) {
        emitNet('job:arrived', job.id);
        job = null;
    }
});

onNet('job:paid', (amount, total) => console.log(`paid ${amount}, now ${total}`));
