const stops = [
    { id: 1, label: 'Docks', pos: [300.0, 200.0, 5.0], pay: 40 },
    { id: 2, label: 'Airport', pos: [400.0, 210.0, 5.0], pay: 60 },
];
GlobalState.jobStops = stops;

onNet('job:arrived', (id) => {
    const src = global.source;
    const { state } = Player(src);
    const stop = state.job;
    if (!stop || stop.id !== id) return;
    if (distance(GetEntityCoords(GetPlayerPed(src)), stop.pos) > 10.0) return;
    exports[GetCurrentResourceName()].addMoney(src, stop.pay, (total) => emitNet('job:paid', src, stop.pay, total));
    state.job = stops[id] || null;
});

on('job:begin', (src) => { Player(src).state.job = stops[0]; });
