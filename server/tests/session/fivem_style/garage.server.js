on('playerJoining', () => {
    Player(global.source).state.garage = { AB12: { model: Config.garage.model, plate: 'AB12', stored: true } };
});

function setStored(src, plate, stored) {
    const cars = Player(src).state.garage;
    const car = cars && cars[plate];
    if (!car || car.stored === stored) return null;
    car.stored = stored;
    Player(src).state.garage = cars;
    return car;
}

onNet('garage:take', (plate) => {
    const src = global.source;
    const car = setStored(src, plate, false);
    if (car) emitNet('garage:spawn', src, car, Config.garage.coords);
});

onNet('garage:store', (plate) => { setStored(global.source, plate, true); });
