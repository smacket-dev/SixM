const accounts = new Map();

on('bank:getAccount', (src, cb) => {
    if (!accounts.has(src)) accounts.set(src, { money: 100 });
    const account = accounts.get(src);
    account.remove = (amount) => { account.money -= amount; };
    account.add = (amount) => { account.money += amount; };
    cb(account);
});

exports('addMoney', (src, amount, cb) => {
    emit('bank:getAccount', src, (account) => {
        account.add(amount);
        cb(account.money);
    });
});
