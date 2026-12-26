const Config = {
    shops: [{ name: '24/7', coords: [100.0, 200.0, 5.0], items: { water: 5, bread: 8 } }],
    garage: { coords: [150.0, 200.0, 5.0, 90.0], model: 'buffalo' },
};
const distance = (a, b) => Math.hypot(a[0] - b[0], a[1] - b[1], a[2] - b[2]);
