// An optional named provider: do not retain a result or treat it as authorization.
function readDisplayCatalog() {
    let snapshot;
    try {
        snapshot = exports['catalog-display-provider'].GetDisplayCatalog();
    } catch {
        return 'catalog unavailable';
    }
    if (snapshot === null || typeof snapshot !== 'object' || Array.isArray(snapshot) ||
        Object.keys(snapshot).length !== 3 || snapshot.schema !== 1 ||
        typeof snapshot.label !== 'string' || snapshot.label.length > 24 ||
        !/^[A-Za-z]/.test(snapshot.label) || /[^A-Za-z0-9 ]/.test(snapshot.label) ||
        !Number.isInteger(snapshot.intervalSeconds) ||
        snapshot.intervalSeconds < 1 || snapshot.intervalSeconds > 60) {
        return 'catalog unsupported';
    }
    return snapshot.label + ' / ' + snapshot.intervalSeconds + ' seconds';
}

RegisterCommand('catalog-display-status', (source, args) => {
    if (source !== 0 || args.length !== 0) return;
    console.log('display rehearsal: ' + readDisplayCatalog());
}, true);
