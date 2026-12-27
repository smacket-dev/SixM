// SixM's `os`: only what says nothing about the server's machine or its owner.
const win = N.node.windows;
module.exports = {
    EOL: win ? '\r\n' : '\n',
    devNull: win ? '\\\\.\\nul' : '/dev/null',
    platform: () => (win ? 'win32' : 'linux'),
    type: () => (win ? 'Windows_NT' : 'Linux'),
    arch: () => N.node.arch,
    endianness: () => 'LE',
    release: () => '',
    version: () => '',
    hostname: () => 'localhost',
    homedir: () => H.root,
    tmpdir: () => H.root,
    uptime: () => globalThis.performance.now() / 1000,
    loadavg: () => [0, 0, 0],
    totalmem: () => 0,
    freemem: () => 0,
    cpus: () => [],
    networkInterfaces: () => ({}),
    userInfo: () => ({ uid: -1, gid: -1, username: 'sixm', homedir: H.root, shell: null }),
    constants: { signals: {}, errno: {} },
};
