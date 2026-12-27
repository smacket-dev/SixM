// SixM's MySQL library for JavaScript server scripts: server_script '@oxmysql/lib/MySQL.js' in a resource's manifest.
// Original SixM code, with the functions oxmysql documents. Without a callback each gives a promise:
//   const rows = await MySQL.query(sql, params);
//   MySQL.query(sql, params, (rows) => {});

globalThis.MySQL = (() => {
    const ask = (kind) => (sql, params, cb) => {
        if (cb == null && typeof params === 'function') [params, cb] = [null, params];
        const transaction = kind === 'transaction';
        if (cb != null) {
            // An error goes to the log and cb doesn't run, but a transaction's cb gets false.
            SixM.DatabaseQuery(kind, sql, params, (value, err) => {
                if (transaction) cb(value === true);
                else if (err == null) cb(value);
            }, true);
            return undefined;
        }
        return new Promise((resolve, reject) => {
            SixM.DatabaseQuery(kind, sql, params, (value, err) => {
                if (transaction) resolve(value === true);
                else if (err == null) resolve(value);
                else reject(new Error(err));
            }, transaction);
        });
    };
    const out = {};
    for (const kind of ['query', 'single', 'scalar', 'insert', 'update', 'prepare', 'rawExecute', 'transaction']) {
        out[kind] = ask(kind);
    }
    out.ready = async (cb) => {
        while (SixM.DatabaseState() !== 'ready') await Wait(50);
        if (cb) cb();
    };
    out.startTransaction = () => {
        throw new Error('MySQL.startTransaction is not in SixM yet: use MySQL.transaction with a list of queries');
    };
    return out;
})();
