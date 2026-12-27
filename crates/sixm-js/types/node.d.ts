// SixM JavaScript and TypeScript typings: `require` and SixM's versions of Node.js's built-in modules, for server
// scripts. Written from Node.js's public documentation (nodejs.org/api); docs/sixm/nodejs.md says what differs.
// Reference it beside server.d.ts. Leave it out if you use @types/node instead, which also declares what SixM lacks, or
// the "dom" library, which has some of the same names.
/// <reference path="./shared.d.ts" />

interface SixMRequire {
    (id: string): any;
    resolve(id: string, options?: { paths?: string[] }): string;
    cache: { [file: string]: any };
}
/** Loads a file or JSON of this resource, a package in its node_modules, or a built-in module. */
declare var require: SixMRequire;

type BufferEncoding = 'utf8' | 'utf-8' | 'latin1' | 'binary' | 'ascii' | 'utf16le' | 'utf-16le' | 'ucs2' | 'ucs-2' | 'hex' | 'base64' | 'base64url';
type NodeBytes = Uint8Array | string;
type NodeCallback<T> = (error: NodeError | null, value: T) => void;
interface NodeError extends Error { code?: string; errno?: number; syscall?: string; path?: string }

interface Buffer extends Uint8Array {
    toString(encoding?: BufferEncoding, start?: number, end?: number): string;
    toJSON(): { type: 'Buffer'; data: number[] };
    equals(other: Uint8Array): boolean;
    compare(other: Uint8Array, start?: number, end?: number, thisStart?: number, thisEnd?: number): number;
    /** Shares this buffer's memory, unlike a Uint8Array's `slice`. */
    slice(start?: number, end?: number): Buffer & { readonly buffer: ArrayBuffer };
    subarray(start?: number, end?: number): Buffer;
    write(text: string, encoding?: BufferEncoding): number;
    write(text: string, offset: number, encoding?: BufferEncoding): number;
    write(text: string, offset: number, length: number, encoding?: BufferEncoding): number;
    copy(target: Uint8Array, targetStart?: number, start?: number, end?: number): number;
    fill(value: NodeBytes | number, start?: number, end?: number, encoding?: BufferEncoding): this;
    indexOf(value: NodeBytes | number, from?: number, encoding?: BufferEncoding): number;
    lastIndexOf(value: NodeBytes | number, from?: number, encoding?: BufferEncoding): number;
    includes(value: NodeBytes | number, from?: number, encoding?: BufferEncoding): boolean;
    readInt8(offset?: number): number; readUInt8(offset?: number): number;
    readInt16LE(offset?: number): number; readInt16BE(offset?: number): number; readUInt16LE(offset?: number): number; readUInt16BE(offset?: number): number;
    readInt32LE(offset?: number): number; readInt32BE(offset?: number): number; readUInt32LE(offset?: number): number; readUInt32BE(offset?: number): number;
    readFloatLE(offset?: number): number; readFloatBE(offset?: number): number; readDoubleLE(offset?: number): number; readDoubleBE(offset?: number): number;
    readBigInt64LE(offset?: number): bigint; readBigInt64BE(offset?: number): bigint; readBigUInt64LE(offset?: number): bigint; readBigUInt64BE(offset?: number): bigint;
    readIntLE(offset: number, bytes: number): number; readIntBE(offset: number, bytes: number): number; readUIntLE(offset: number, bytes: number): number; readUIntBE(offset: number, bytes: number): number;
    writeInt8(value: number, offset?: number): number; writeUInt8(value: number, offset?: number): number;
    writeInt16LE(value: number, offset?: number): number; writeInt16BE(value: number, offset?: number): number; writeUInt16LE(value: number, offset?: number): number; writeUInt16BE(value: number, offset?: number): number;
    writeInt32LE(value: number, offset?: number): number; writeInt32BE(value: number, offset?: number): number; writeUInt32LE(value: number, offset?: number): number; writeUInt32BE(value: number, offset?: number): number;
    writeFloatLE(value: number, offset?: number): number; writeFloatBE(value: number, offset?: number): number; writeDoubleLE(value: number, offset?: number): number; writeDoubleBE(value: number, offset?: number): number;
    writeBigInt64LE(value: bigint, offset?: number): number; writeBigInt64BE(value: bigint, offset?: number): number; writeBigUInt64LE(value: bigint, offset?: number): number; writeBigUInt64BE(value: bigint, offset?: number): number;
    writeIntLE(value: number, offset: number, bytes: number): number; writeIntBE(value: number, offset: number, bytes: number): number; writeUIntLE(value: number, offset: number, bytes: number): number; writeUIntBE(value: number, offset: number, bytes: number): number;
    swap16(): this; swap32(): this; swap64(): this;
}
interface BufferConstructor {
    new (value: any, encoding?: BufferEncoding): Buffer;
    (value: any, encoding?: BufferEncoding): Buffer;
    prototype: Buffer;
    alloc(size: number, fill?: NodeBytes | number, encoding?: BufferEncoding): Buffer;
    allocUnsafe(size: number): Buffer;
    allocUnsafeSlow(size: number): Buffer;
    from(text: string, encoding?: BufferEncoding): Buffer;
    from(data: ArrayBuffer, offset?: number, length?: number): Buffer;
    from(data: ArrayLike<number> | { type: 'Buffer'; data: number[] }): Buffer;
    of(...bytes: number[]): Buffer;
    concat(list: readonly Uint8Array[], length?: number): Buffer;
    compare(a: Uint8Array, b: Uint8Array): -1 | 0 | 1;
    isBuffer(value: any): value is Buffer;
    isEncoding(encoding: string): encoding is BufferEncoding;
    byteLength(value: NodeBytes | ArrayBuffer, encoding?: BufferEncoding): number;
    poolSize: number;
}
declare var Buffer: BufferConstructor;
declare function atob(text: string): string;
declare function btoa(text: string): string;

declare class URLSearchParams {
    constructor(init?: string | Record<string, any> | Iterable<[string, any]>);
    readonly size: number;
    append(name: string, value: any): void;
    delete(name: string, value?: any): void;
    get(name: string): string | null;
    getAll(name: string): string[];
    has(name: string, value?: any): boolean;
    set(name: string, value: any): void;
    sort(): void;
    forEach(callback: (value: string, name: string, params: URLSearchParams) => void): void;
    entries(): IterableIterator<[string, string]>;
    keys(): IterableIterator<string>;
    values(): IterableIterator<string>;
    [Symbol.iterator](): IterableIterator<[string, string]>;
    toString(): string;
}
declare class URL {
    constructor(url: string | URL, base?: string | URL);
    static canParse(url: string, base?: string): boolean;
    href: string; readonly origin: string; protocol: string; username: string; password: string; host: string;
    hostname: string; port: string; pathname: string; search: string; hash: string;
    readonly searchParams: URLSearchParams;
    toString(): string;
    toJSON(): string;
}
declare class TextEncoder {
    readonly encoding: string;
    encode(text?: string): Uint8Array;
    encodeInto(text: string, into: Uint8Array): { read: number; written: number };
}
declare class TextDecoder {
    constructor(label?: string, options?: { fatal?: boolean; ignoreBOM?: boolean });
    readonly encoding: string;
    decode(data?: Uint8Array | ArrayBuffer, options?: { stream?: boolean }): string;
}
/** Random values only. */
declare var crypto: { getRandomValues<T extends ArrayBufferView>(array: T): T; randomUUID(): string };

interface NodeProcess {
    title: string; version: string; versions: Record<string, string>; release: { name: string };
    platform: 'win32' | 'linux'; arch: string; pid: number; ppid: number;
    argv: string[]; argv0: string; execArgv: string[]; execPath: string;
    /** Empty: the server's own environment isn't shown. */
    env: Record<string, string | undefined>;
    config: object; features: object; report: object; exitCode?: number;
    /** Written to the server's log. */
    stdout: { isTTY: false; write(text: string): boolean }; stderr: { isTTY: false; write(text: string): boolean };
    /** This resource's folder. */
    cwd(): string;
    umask(): number; uptime(): number;
    hrtime: { (before?: [number, number]): [number, number]; bigint(): bigint };
    memoryUsage(): Record<string, number>;
    emitWarning(warning: string | Error): void;
    nextTick(callback: (...args: any[]) => void, ...args: any[]): void;
    on(event: string, listener: (...args: any[]) => void): this;
}
declare var process: NodeProcess;

declare module 'assert' {
    interface Assert {
        (value: any, message?: string | Error): asserts value;
        ok(value: any, message?: string | Error): asserts value;
        fail(message?: string | Error): never;
        equal(actual: any, expected: any, message?: string | Error): void; notEqual(actual: any, expected: any, message?: string | Error): void;
        strictEqual(actual: any, expected: any, message?: string | Error): void; notStrictEqual(actual: any, expected: any, message?: string | Error): void;
        deepEqual(actual: any, expected: any, message?: string | Error): void; notDeepEqual(actual: any, expected: any, message?: string | Error): void;
        deepStrictEqual(actual: any, expected: any, message?: string | Error): void; notDeepStrictEqual(actual: any, expected: any, message?: string | Error): void;
        match(text: string, pattern: RegExp, message?: string | Error): void; doesNotMatch(text: string, pattern: RegExp, message?: string | Error): void;
        throws(call: () => any, expected?: any, message?: string): void; doesNotThrow(call: () => any, message?: string): void;
        rejects(promise: Promise<any> | (() => Promise<any>), expected?: any, message?: string): Promise<void>;
        doesNotReject(promise: Promise<any> | (() => Promise<any>), message?: string): Promise<void>;
        ifError(value: any): void;
        AssertionError: new (options?: { message?: string; actual?: any; expected?: any; operator?: string }) => Error;
        strict: Assert;
    }
    namespace assert {}
    const assert: Assert;
    export = assert;
}
declare module 'assert/strict' {
    import m = require('assert');
    export = m;
}

declare module 'buffer' {
    const B: BufferConstructor;
    export { B as Buffer };
    export const SlowBuffer: (size: number) => Buffer;
    export const kMaxLength: number;
    export const kStringMaxLength: number;
    export const constants: { MAX_LENGTH: number; MAX_STRING_LENGTH: number };
    export const INSPECT_MAX_BYTES: number;
    export function atob(text: string): string;
    export function btoa(text: string): string;
}

declare module 'constants' {
    export const F_OK: number, R_OK: number, W_OK: number, X_OK: number, COPYFILE_EXCL: number, COPYFILE_FICLONE: number, COPYFILE_FICLONE_FORCE: number;
    export const O_RDONLY: number, O_WRONLY: number, O_RDWR: number, O_CREAT: number, O_EXCL: number, O_TRUNC: number, O_APPEND: number, O_SYNC: number;
    export const S_IFMT: number, S_IFREG: number, S_IFDIR: number, S_IFLNK: number;
}

declare module 'crypto' {
    import { Transform } from 'stream';
    export type Digest = 'hex' | 'base64' | 'base64url' | 'latin1' | 'binary';
    class Hash extends Transform {
        update(data: NodeBytes, encoding?: BufferEncoding): this;
        digest(): Buffer;
        digest(encoding: Digest): string;
        copy(): Hash;
    }
    export { Hash, Hash as Hmac };
    /** A secret key; SixM has no public-key cryptography. */
    export class KeyObject {
        readonly type: 'secret';
        readonly symmetricKeySize: number;
        export(): Buffer;
        equals(other: KeyObject): boolean;
    }
    export function createSecretKey(key: NodeBytes, encoding?: BufferEncoding): KeyObject;
    /** md5, sha1, sha224, sha256, sha384, sha512 or sha512-256. */
    export function createHash(algorithm: string): Hash;
    export function createHmac(algorithm: string, key: NodeBytes | KeyObject): Hash;
    export function hash(algorithm: string, data: NodeBytes, encoding?: Digest): string;
    export function getHashes(): string[];
    export function randomBytes(size: number): Buffer;
    export function randomBytes(size: number, callback: NodeCallback<Buffer>): void;
    export { randomBytes as pseudoRandomBytes };
    export function randomFillSync<T extends ArrayBufferView>(target: T, offset?: number, size?: number): T;
    export function randomFill<T extends ArrayBufferView>(target: T, callback: NodeCallback<T>): void;
    export function randomInt(max: number): number;
    export function randomInt(min: number, max: number): number;
    export function randomUUID(): string;
    export function timingSafeEqual(a: Uint8Array, b: Uint8Array): boolean;
    export function getRandomValues<T extends ArrayBufferView>(array: T): T;
    export const webcrypto: { getRandomValues<T extends ArrayBufferView>(array: T): T; randomUUID(): string };
    // These say that SixM doesn't have them: createCipheriv, createDecipheriv, createSign, createVerify, createDiffieHellman,
    // createECDH, createPrivateKey, createPublicKey, generateKeyPair, generateKeyPairSync, hkdf, hkdfSync, pbkdf2, pbkdf2Sync,
    // privateDecrypt, privateEncrypt, publicDecrypt, publicEncrypt, scrypt, scryptSync, sign, verify.
}

declare module 'events' {
    type Listener = (...args: any[]) => void;
    class EventEmitter {
        static EventEmitter: typeof EventEmitter;
        static defaultMaxListeners: number;
        static errorMonitor: symbol;
        static captureRejectionSymbol: symbol;
        static once(emitter: EventEmitter, event: string | symbol): Promise<any[]>;
        static on(emitter: EventEmitter, event: string | symbol): AsyncIterableIterator<any[]>;
        static listenerCount(emitter: EventEmitter, event: string | symbol): number;
        static setMaxListeners(count: number, ...emitters: EventEmitter[]): void;
        on(event: string | symbol, listener: Listener): this;
        addListener(event: string | symbol, listener: Listener): this;
        once(event: string | symbol, listener: Listener): this;
        prependListener(event: string | symbol, listener: Listener): this;
        prependOnceListener(event: string | symbol, listener: Listener): this;
        off(event: string | symbol, listener: Listener): this;
        removeListener(event: string | symbol, listener: Listener): this;
        removeAllListeners(event?: string | symbol): this;
        emit(event: string | symbol, ...args: any[]): boolean;
        listenerCount(event: string | symbol): number;
        listeners(event: string | symbol): Listener[];
        rawListeners(event: string | symbol): Listener[];
        eventNames(): (string | symbol)[];
        setMaxListeners(count: number): this;
        getMaxListeners(): number;
    }
    namespace EventEmitter {}
    export = EventEmitter;
}

declare module 'fs' {
    import { Readable, Writable } from 'stream';
    /** In this resource's folder unless it is a full path or `@resource/path`. */
    export type PathLike = string | Uint8Array | URL;
    export type Text = BufferEncoding | { encoding: BufferEncoding; flag?: string };
    export type WriteOptions = BufferEncoding | { encoding?: BufferEncoding; flag?: string };
    export type Done = (error: NodeError | null) => void;
    interface Kinds { isFile(): boolean; isDirectory(): boolean; isSymbolicLink(): boolean; isFIFO(): boolean; isSocket(): boolean; isBlockDevice(): boolean; isCharacterDevice(): boolean }
    export interface Stats extends Kinds { size: number; mode: number; ino: number; atimeMs: number; mtimeMs: number; ctimeMs: number; birthtimeMs: number; atime: Date; mtime: Date; ctime: Date; birthtime: Date }
    export const Stats: Function;
    export interface Dirent extends Kinds { name: string; parentPath: string }
    export const Dirent: Function;
    export interface Dir { path: string; readSync(): Dirent | null; closeSync(): void; read(): Promise<Dirent | null>; close(): Promise<void>; [Symbol.asyncIterator](): AsyncIterableIterator<Dirent> }
    export const Dir: Function;
    export function readFileSync(file: PathLike | number, options: Text): string;
    export function readFileSync(file: PathLike | number, options?: { flag?: string } | null): Buffer;
    export function writeFileSync(file: PathLike | number, data: NodeBytes, options?: WriteOptions): void;
    export function appendFileSync(file: PathLike | number, data: NodeBytes, options?: WriteOptions): void;
    export function existsSync(path: PathLike): boolean;
    export function accessSync(path: PathLike, mode?: number): void;
    export function statSync(path: PathLike): Stats;
    export function statSync(path: PathLike, options: { throwIfNoEntry: false }): Stats | undefined;
    export function lstatSync(path: PathLike): Stats;
    export function readdirSync(path: PathLike, options: { withFileTypes: true; recursive?: boolean }): Dirent[];
    export function readdirSync(path: PathLike, options?: { recursive?: boolean }): string[];
    export function opendirSync(path: PathLike): Dir;
    export function mkdirSync(path: PathLike, options?: { recursive?: boolean }): string | undefined;
    export function mkdtempSync(prefix: string): string;
    export function unlinkSync(path: PathLike): void;
    export function rmdirSync(path: PathLike, options?: { recursive?: boolean }): void;
    export function rmSync(path: PathLike, options?: { recursive?: boolean; force?: boolean }): void;
    export function renameSync(from: PathLike, to: PathLike): void;
    export function copyFileSync(from: PathLike, to: PathLike, mode?: number): void;
    export function cpSync(from: string, to: string, options?: { recursive?: boolean; force?: boolean; errorOnExist?: boolean; filter?(from: string, to: string): boolean }): void;
    export function realpathSync(path: PathLike): string;
    export function truncateSync(path: PathLike, length?: number): void;
    export function openSync(path: PathLike, flags?: string | number): number;
    export function closeSync(fd: number): void;
    export function fstatSync(fd: number): Stats;
    export function ftruncateSync(fd: number, length?: number): void;
    export function fsyncSync(fd: number): void;
    export function fdatasyncSync(fd: number): void;
    export function readSync(fd: number, buffer: ArrayBufferView, offset?: number, length?: number, position?: number | null): number;
    export function writeSync(fd: number, data: ArrayBufferView, offset?: number, length?: number, position?: number | null): number;
    export function writeSync(fd: number, text: string, position?: number | null, encoding?: BufferEncoding): number;
    /** These check the path and change nothing. */
    export function chmodSync(path: PathLike, mode: number): void; export function utimesSync(path: PathLike, accessed: any, modified: any): void; export function futimesSync(fd: number, accessed: any, modified: any): void;
    export function readFile(file: PathLike | number, options: Text, callback: NodeCallback<string>): void;
    export function readFile(file: PathLike | number, callback: NodeCallback<Buffer>): void;
    export function writeFile(file: PathLike | number, data: NodeBytes, callback: Done): void;
    export function writeFile(file: PathLike | number, data: NodeBytes, options: WriteOptions, callback: Done): void;
    export function appendFile(file: PathLike | number, data: NodeBytes, callback: Done): void;
    export function access(path: PathLike, callback: Done): void;
    export function access(path: PathLike, mode: number, callback: Done): void;
    export function stat(path: PathLike, callback: NodeCallback<Stats>): void;
    export function lstat(path: PathLike, callback: NodeCallback<Stats>): void;
    export function readdir(path: PathLike, callback: NodeCallback<string[]>): void;
    export function readdir(path: PathLike, options: { withFileTypes: true }, callback: NodeCallback<Dirent[]>): void;
    export function opendir(path: PathLike, callback: NodeCallback<Dir>): void;
    export function mkdir(path: PathLike, callback: Done): void;
    export function mkdir(path: PathLike, options: { recursive?: boolean }, callback: Done): void;
    export function mkdtemp(prefix: string, callback: NodeCallback<string>): void;
    export function unlink(path: PathLike, callback: Done): void;
    export function rmdir(path: PathLike, callback: Done): void;
    export function rm(path: PathLike, options: { recursive?: boolean; force?: boolean }, callback: Done): void;
    export function rename(from: PathLike, to: PathLike, callback: Done): void;
    export function copyFile(from: PathLike, to: PathLike, callback: Done): void;
    export function cp(from: string, to: string, options: { recursive?: boolean }, callback: Done): void;
    export function realpath(path: PathLike, callback: NodeCallback<string>): void;
    export function truncate(path: PathLike, length: number, callback: Done): void;
    export function open(path: PathLike, flags: string, callback: NodeCallback<number>): void;
    export function close(fd: number, callback: Done): void;
    export function fstat(fd: number, callback: NodeCallback<Stats>): void;
    export function ftruncate(fd: number, length: number, callback: Done): void;
    export function fsync(fd: number, callback: Done): void;
    export function fdatasync(fd: number, callback: Done): void;
    export function read(fd: number, buffer: ArrayBufferView, offset: number, length: number, position: number | null, callback: NodeCallback<number>): void;
    export function write(fd: number, data: ArrayBufferView | string, callback: NodeCallback<number>): void;
    export function chmod(path: PathLike, mode: number, callback: Done): void;
    export function utimes(path: PathLike, accessed: any, modified: any, callback: Done): void;
    export function futimes(fd: number, accessed: any, modified: any, callback: Done): void;
    export function exists(path: PathLike, callback: (there: boolean) => void): void;
    export function createReadStream(path: PathLike, options?: BufferEncoding | { encoding?: BufferEncoding; flags?: string; start?: number; end?: number; highWaterMark?: number }): Readable;
    export function createWriteStream(path: PathLike, options?: BufferEncoding | { encoding?: BufferEncoding; flags?: string; start?: number; highWaterMark?: number }): Writable;
    import * as promises from 'fs/promises';
    export { promises };
    export * from 'constants';
    import * as constants from 'constants';
    export { constants };
    // These say that SixM doesn't have them: watch, watchFile, unwatchFile, link, linkSync, symlink, symlinkSync, readlink,
    // readlinkSync, chown, chownSync, readv, readvSync, writev, writevSync.
}

declare module 'fs/promises' {
    import { Dir, Dirent, PathLike, Stats, Text, WriteOptions } from 'fs';
    export interface FileHandle {
        readonly fd: number;
        read(buffer: ArrayBufferView, offset?: number, length?: number, position?: number | null): Promise<{ bytesRead: number; buffer: ArrayBufferView }>;
        write(data: ArrayBufferView | string): Promise<{ bytesWritten: number }>;
        readFile(options: Text): Promise<string>;
        readFile(): Promise<Buffer>;
        writeFile(data: NodeBytes, options?: WriteOptions): Promise<void>;
        appendFile(data: NodeBytes, options?: WriteOptions): Promise<void>;
        stat(): Promise<Stats>;
        truncate(length?: number): Promise<void>;
        sync(): Promise<void>;
        close(): Promise<void>;
    }
    import * as constants from 'constants';
    export { constants };
    export function open(path: PathLike, flags?: string): Promise<FileHandle>;
    export function readFile(file: PathLike, options: Text): Promise<string>;
    export function readFile(file: PathLike): Promise<Buffer>;
    export function writeFile(file: PathLike, data: NodeBytes, options?: WriteOptions): Promise<void>;
    export function appendFile(file: PathLike, data: NodeBytes, options?: WriteOptions): Promise<void>;
    export function access(path: PathLike, mode?: number): Promise<void>;
    export function stat(path: PathLike): Promise<Stats>;
    export function lstat(path: PathLike): Promise<Stats>;
    export function readdir(path: PathLike, options: { withFileTypes: true; recursive?: boolean }): Promise<Dirent[]>;
    export function readdir(path: PathLike, options?: { recursive?: boolean }): Promise<string[]>;
    export function opendir(path: PathLike): Promise<Dir>;
    export function mkdir(path: PathLike, options?: { recursive?: boolean }): Promise<string | undefined>;
    export function mkdtemp(prefix: string): Promise<string>;
    export function unlink(path: PathLike): Promise<void>;
    export function rmdir(path: PathLike): Promise<void>;
    export function rm(path: PathLike, options?: { recursive?: boolean; force?: boolean }): Promise<void>;
    export function rename(from: PathLike, to: PathLike): Promise<void>;
    export function copyFile(from: PathLike, to: PathLike, mode?: number): Promise<void>;
    export function cp(from: string, to: string, options?: { recursive?: boolean; force?: boolean }): Promise<void>;
    export function realpath(path: PathLike): Promise<string>;
    export function truncate(path: PathLike, length?: number): Promise<void>;
    export function chmod(path: PathLike, mode: number): Promise<void>;
    export function utimes(path: PathLike, accessed: any, modified: any): Promise<void>;
}

declare module 'http' {
    import { Readable, Writable } from 'stream';
    export interface RequestOptions {
        protocol?: string; host?: string; hostname?: string; port?: number | string; path?: string; method?: string; auth?: string;
        headers?: Record<string, string | number | string[] | undefined>; timeout?: number; agent?: any;
    }
    export class IncomingMessage extends Readable {
        statusCode: number; statusMessage: string; httpVersion: string; headers: Record<string, any>; rawHeaders: string[]; complete: boolean;
    }
    export class ClientRequest extends Writable {
        method: string; path: string; host: string; protocol: string;
        setHeader(name: string, value: string | number | string[]): this;
        getHeader(name: string): any;
        getHeaders(): Record<string, any>;
        hasHeader(name: string): boolean;
        removeHeader(name: string): void;
        setTimeout(ms: number, callback?: () => void): this;
        abort(): void;
    }
    export class Agent { constructor(options?: object); destroy(): void }
    export const globalAgent: Agent;
    type Answer = (response: IncomingMessage) => void;
    /** Goes the way PerformHttpRequest does, with the same limits. A redirect comes as the answer. */
    export function request(options: RequestOptions | string | URL, callback?: Answer): ClientRequest;
    export function request(url: string | URL, options: RequestOptions, callback?: Answer): ClientRequest;
    export function get(options: RequestOptions | string | URL, callback?: Answer): ClientRequest;
    export function get(url: string | URL, options: RequestOptions, callback?: Answer): ClientRequest;
    export const STATUS_CODES: Record<number, string>;
    export const METHODS: string[];
    export const maxHeaderSize: number;
    // These say to use SetHttpHandler: createServer, Server.
}
declare module 'https' {
    export * from 'http';
}

declare module 'module' {
    class Module {
        static Module: typeof Module;
        static _cache: object;
        static builtinModules: string[];
        static isBuiltin(name: string): boolean;
        static createRequire(file: string | URL): SixMRequire;
    }
    namespace Module {}
    export = Module;
}

/** Only these; sockets say that SixM doesn't have them: Socket, Stream, Server, connect, createConnection, createServer. */
declare module 'net' {
    export function isIP(text: string): 0 | 4 | 6;
    export function isIPv4(text: string): boolean;
    export function isIPv6(text: string): boolean;
    // Not here: Socket, Stream, Server, connect, createConnection, createServer.
}

/** Says little on purpose: a script isn't told about the server's machine. */
declare module 'os' {
    export const EOL: string;
    export const devNull: string;
    export function platform(): string; export function type(): string; export function arch(): string; export function endianness(): string;
    export function release(): string; export function version(): string; export function hostname(): string; export function homedir(): string;
    export function tmpdir(): string; export function uptime(): number; export function loadavg(): number[];
    export function totalmem(): number; export function freemem(): number; export function cpus(): object[];
    export function networkInterfaces(): object; export function userInfo(): object;
    export const constants: object;
}

declare module 'path' {
    namespace path {
        interface ParsedPath { root: string; dir: string; base: string; ext: string; name: string }
        interface PlatformPath {
            readonly sep: string;
            readonly delimiter: string;
            isAbsolute(path: string): boolean;
            normalize(path: string): string;
            join(...paths: string[]): string;
            resolve(...paths: string[]): string;
            relative(from: string, to: string): string;
            toNamespacedPath(path: string): string;
            dirname(path: string): string;
            basename(path: string, suffix?: string): string;
            extname(path: string): string;
            parse(path: string): ParsedPath;
            format(path: Partial<ParsedPath>): string;
            readonly posix: PlatformPath;
            readonly win32: PlatformPath;
        }
    }
    const path: path.PlatformPath;
    export = path;
}
declare module 'path/posix' {
    import m = require('path');
    export = m;
}
declare module 'path/win32' {
    import m = require('path');
    export = m;
}

declare module 'perf_hooks' {
    export const performance: { now(): number };
}

/** The global `process`. Not here, as they say so when called: chdir, exit, abort, kill, dlopen, binding. */
declare module 'process' {
    // title version versions release platform arch pid ppid argv argv0 execArgv execPath env config features exitCode stdout stderr
    // cwd umask report uptime hrtime memoryUsage emitWarning nextTick; refused: chdir exit abort kill dlopen binding
    export = process;
}

declare module 'punycode' {
    export const version: string;
    export const ucs2: { decode(text: string): number[]; encode(points: number[]): string };
    export function encode(text: string): string;
    export function decode(text: string): string;
    export function toASCII(name: string): string;
    export function toUnicode(name: string): string;
}

declare module 'querystring' {
    export function stringify(query: Record<string, any>, separator?: string, equals?: string): string;
    export function parse(text: string, separator?: string, equals?: string, options?: { maxKeys?: number }): Record<string, string | string[]>;
    export function escape(text: string): string;
    export function unescape(text: string): string;
    export function unescapeBuffer(text: string): Buffer;
    export { parse as decode, stringify as encode };
}

declare module 'stream' {
    import EventEmitter = require('events');
    class internal extends EventEmitter {
        pipe<T>(to: T, options?: { end?: boolean }): T;
    }
    namespace internal {
        class Stream extends internal {}
        type Done = (error?: Error | null) => void;
        interface ReadableOptions { highWaterMark?: number; encoding?: BufferEncoding; objectMode?: boolean; read?(this: Readable, size: number): void; destroy?(error: Error | null, done: Done): void }
        interface WritableOptions { highWaterMark?: number; objectMode?: boolean; decodeStrings?: boolean; write?(this: Writable, chunk: any, encoding: string, done: Done): void; final?(this: Writable, done: Done): void; destroy?(error: Error | null, done: Done): void }
        interface TransformOptions extends ReadableOptions, Omit<WritableOptions, 'destroy'> { transform?(this: Transform, chunk: any, encoding: string, done: (error?: Error | null, chunk?: any) => void): void; flush?(this: Transform, done: (error?: Error | null, chunk?: any) => void): void }
        class Readable extends Stream {
            constructor(options?: ReadableOptions);
            static from(items: Iterable<any> | AsyncIterable<any>, options?: ReadableOptions): Readable;
            readable: boolean; destroyed: boolean;
            read(size?: number): any;
            push(chunk: any, encoding?: BufferEncoding): boolean;
            unshift(chunk: any): boolean;
            pause(): this; resume(): this; isPaused(): boolean;
            setEncoding(encoding: BufferEncoding): this;
            unpipe(to?: any): this;
            destroy(error?: Error): this;
            [Symbol.asyncIterator](): AsyncIterableIterator<any>;
        }
        class Writable extends Stream {
            constructor(options?: WritableOptions);
            writable: boolean; destroyed: boolean;
            write(chunk: any, callback?: Done): boolean;
            write(chunk: any, encoding: BufferEncoding, callback?: Done): boolean;
            end(callback?: () => void): this;
            end(chunk: any, callback?: () => void): this;
            cork(): void; uncork(): void;
            destroy(error?: Error): this;
        }
        class Duplex extends Readable {
            constructor(options?: ReadableOptions & WritableOptions);
            writable: boolean;
            write(chunk: any, callback?: Done): boolean;
            write(chunk: any, encoding: BufferEncoding, callback?: Done): boolean;
            end(chunk?: any, callback?: () => void): this;
            cork(): void; uncork(): void;
        }
        class Transform extends Duplex { constructor(options?: TransformOptions) }
        class PassThrough extends Transform {}
        function finished(stream: Stream, callback: Done): () => void;
        function pipeline(...streams: any[]): any;
        const promises: { finished(stream: Stream): Promise<void>; pipeline(...streams: any[]): Promise<void> };
    }
    export = internal;
}
declare module 'stream/promises' {
    import { Stream } from 'stream';
    export function finished(stream: Stream): Promise<void>;
    export function pipeline(...streams: any[]): Promise<void>;
}

declare module 'string_decoder' {
    export class StringDecoder {
        constructor(encoding?: BufferEncoding);
        readonly encoding: string;
        write(data: Uint8Array): string;
        end(data?: Uint8Array): string;
    }
}

declare module 'timers' {
    export interface Timeout { ref(): this; unref(): this; hasRef(): boolean; refresh(): this; close(): this }
    export function setTimeout(callback: (...args: any[]) => void, ms?: number, ...args: any[]): Timeout;
    export function setInterval(callback: (...args: any[]) => void, ms?: number, ...args: any[]): Timeout;
    export function setImmediate(callback: (...args: any[]) => void, ...args: any[]): Timeout;
    export function clearTimeout(timer: Timeout | number | undefined): void;
    export function clearInterval(timer: Timeout | number | undefined): void;
    export function clearImmediate(timer: Timeout | number | undefined): void;
    import * as promises from 'timers/promises';
    export { promises };
}
declare module 'timers/promises' {
    export function setTimeout<T = void>(ms?: number, value?: T): Promise<T>;
    export function setImmediate<T = void>(value?: T): Promise<T>;
    export function setInterval<T = void>(ms?: number, value?: T): AsyncIterableIterator<T>;
    export const scheduler: { wait(ms: number): Promise<void>; yield(): Promise<void> };
}

declare module 'tty' {
    export function isatty(fd: number): false;
}

declare module 'url' {
    const U: typeof URL;
    const P: typeof URLSearchParams;
    export { U as URL, P as URLSearchParams };
    export interface Url {
        protocol: string | null; slashes: boolean | null; auth: string | null; host: string | null; port: string | null; hostname: string | null;
        hash: string | null; search: string | null; query: any; pathname: string | null; path: string | null; href: string;
    }
    export const Url: Function;
    export function parse(url: string, query?: boolean, slashes?: boolean): Url;
    export function format(url: string | URL | Partial<Url>, options?: { auth?: boolean; fragment?: boolean; search?: boolean; unicode?: boolean }): string;
    export function resolve(from: string, to: string): string;
    export function fileURLToPath(url: string | URL): string;
    export function pathToFileURL(path: string): URL;
    export function urlToHttpOptions(url: URL): object;
    export function domainToASCII(name: string): string;
    export function domainToUnicode(name: string): string;
}

declare module 'util' {
    export interface InspectOptions { depth?: number | null; showHidden?: boolean; maxArrayLength?: number | null; maxStringLength?: number; breakLength?: number; compact?: boolean | number; sorted?: boolean; customInspect?: boolean }
    export const inspect: { (value: any, options?: InspectOptions): string; custom: symbol };
    export function format(...values: any[]): string;
    export function formatWithOptions(options: InspectOptions, ...values: any[]): string;
    export function promisify(call: (...args: any[]) => any): (...args: any[]) => Promise<any>;
    export function callbackify(call: (...args: any[]) => Promise<any>): (...args: any[]) => void;
    export function deprecate<T extends Function>(call: T, message: string, code?: string): T;
    export function debuglog(section: string): (...values: any[]) => void;
    export { debuglog as debug };
    export function inherits(child: Function, parent: Function): void;
    import * as types from 'util/types';
    export { types };
    const E: typeof TextEncoder;
    const D: typeof TextDecoder;
    export { E as TextEncoder, D as TextDecoder };
    export function isDeepStrictEqual(a: any, b: any): boolean;
    export function stripVTControlCharacters(text: string): string;
    export function toUSVString(text: string): string;
    /** Old tests of a value's type; use typeof and instanceof. */
    type Is = (value: any) => boolean;
    export const isArray: Is, isBoolean: Is, isNull: Is, isNullOrUndefined: Is, isNumber: Is, isString: Is, isSymbol: Is, isUndefined: Is, isRegExp: Is, isObject: Is;
    export const isDate: Is, isError: Is, isFunction: Is, isPrimitive: Is, isBuffer: Is;
}
declare module 'util/types' {
    type Is = (value: any) => boolean;
    export const isDate: Is, isRegExp: Is, isNativeError: Is, isPromise: Is, isMap: Is, isSet: Is, isWeakMap: Is, isWeakSet: Is, isArrayBuffer: Is, isAnyArrayBuffer: Is;
    export const isSharedArrayBuffer: Is, isArrayBufferView: Is, isTypedArray: Is, isUint8Array: Is, isDataView: Is, isAsyncFunction: Is, isGeneratorFunction: Is;
    export const isGeneratorObject: Is, isBoxedPrimitive: Is, isNumberObject: Is, isStringObject: Is, isBooleanObject: Is, isMapIterator: Is, isSetIterator: Is, isProxy: Is;
}
declare module 'sys' {
    export * from 'util';
}

// With `node:` before the name too.
declare module 'node:assert' { import m = require('assert'); export = m; }
declare module 'node:assert/strict' { import m = require('assert'); export = m; }
declare module 'node:buffer' { export * from 'buffer'; }
declare module 'node:crypto' { export * from 'crypto'; }
declare module 'node:events' { import m = require('events'); export = m; }
declare module 'node:fs' { export * from 'fs'; }
declare module 'node:fs/promises' { export * from 'fs/promises'; }
declare module 'node:http' { export * from 'http'; }
declare module 'node:https' { export * from 'https'; }
declare module 'node:module' { import m = require('module'); export = m; }
declare module 'node:net' { export * from 'net'; }
declare module 'node:os' { export * from 'os'; }
declare module 'node:path' { import m = require('path'); export = m; }
declare module 'node:perf_hooks' { export * from 'perf_hooks'; }
declare module 'node:process' { export = process; }
declare module 'node:querystring' { export * from 'querystring'; }
declare module 'node:stream' { import m = require('stream'); export = m; }
declare module 'node:stream/promises' { export * from 'stream/promises'; }
declare module 'node:string_decoder' { export * from 'string_decoder'; }
declare module 'node:timers' { export * from 'timers'; }
declare module 'node:timers/promises' { export * from 'timers/promises'; }
declare module 'node:url' { export * from 'url'; }
declare module 'node:util' { export * from 'util'; }
