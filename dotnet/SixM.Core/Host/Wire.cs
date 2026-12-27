// SixM: the managed end of the pipe protocol in crates/sixm-dotnet/src/wire.rs (read that first).
// Frames are a little-endian u32 body length and the body; values are tagged.
using System;
using System.Collections;
using System.Collections.Generic;
using System.Dynamic;
using System.IO;
using System.Reflection;
using System.Text;
using System.Threading.Tasks;

namespace CitizenFX.Core.Host
{
    internal static class Kind
    {
        public const byte Init = 1, Load = 2, Call = 3, Tick = 4, Reply = 5, Connecting = 6, Stop = 7, Collect = 8, CallRef = 9, CallNet = 10;
        public const byte Done = 20, Fail = 21, Request = 22, Log = 23;
    }

    internal static class Op
    {
        public const byte On = 1, Off = 2, RegisterNet = 3, Emit = 4, Export = 5, CallExport = 6, RegisterCommand = 7,
            StateGet = 8, StateSet = 9, AddStateHandler = 10, Natives = 11, Native = 12, OnConnecting = 13,
            ConnectingAction = 14, LoadFile = 15, AddConvarHandler = 16, CallRef = 17, CallRemote = 18, Answer = 19, Await = 20;
    }

    /// <summary>Writes one frame body.</summary>
    internal sealed class FrameWriter
    {
        public const int MaxDepth = 32;
        public const int MaxEntries = 65536;
        private readonly MemoryStream _b = new MemoryStream();
        private int _entries = MaxEntries;
        private readonly List<ulong> _given = new();

        public FrameWriter(byte kind) => _b.WriteByte(kind);

        public FrameWriter U8(byte v) { _b.WriteByte(v); return this; }
        public FrameWriter U32(uint v) { Span<byte> s = stackalloc byte[4]; System.Buffers.Binary.BinaryPrimitives.WriteUInt32LittleEndian(s, v); _b.Write(s); return this; }
        public FrameWriter U64(ulong v) { Span<byte> s = stackalloc byte[8]; System.Buffers.Binary.BinaryPrimitives.WriteUInt64LittleEndian(s, v); _b.Write(s); return this; }
        public FrameWriter I64(long v) => U64(unchecked((ulong)v));
        public FrameWriter Blob(byte[] v) { U32((uint)v.Length); _b.Write(v, 0, v.Length); return this; }
        public FrameWriter Text(string s) => Blob(Encoding.UTF8.GetBytes(s));

        public FrameWriter Values(IReadOnlyList<object?> vs)
        {
            U32((uint)vs.Count);
            for (int i = 0; i < vs.Count; i++)
            {
                try { Value(vs[i], 0); }
                catch (Exception e)
                {
                    // The frame isn't sent, so nobody will hold its functions.
                    foreach (var id in _given) Functions.Forget(id);
                    if (e is ArgumentException) throw new ArgumentException($"argument {i + 1}: {e.Message}", e);
                    throw;
                }
            }
            return this;
        }

        private FrameWriter F32(float v) { Span<byte> s = stackalloc byte[8]; System.Buffers.Binary.BinaryPrimitives.WriteDoubleLittleEndian(s, v); _b.Write(s); return this; }

        private void Take()
        {
            if (_entries-- <= 0) throw new ArgumentException($"values hold more than {MaxEntries} entries in all");
        }

        /// <summary>Copies a C# value: null, booleans, numbers, strings, byte arrays, vectors, players,
        /// delegates (called back here), dictionaries, lists and plain objects (their public properties). Tasks
        /// can't cross.</summary>
        public void Value(object? v, int depth)
        {
            switch (v)
            {
                case null: U8(0); return;
                case bool b: U8(b ? (byte)2 : (byte)1); return;
                case int or long or short or sbyte or byte or ushort or uint:
                    U8(3); I64(System.Convert.ToInt64(v)); return;
                case ulong ul: U8(3); I64(unchecked((long)ul)); return;
                case float or double or decimal:
                    {
                        U8(4);
                        Span<byte> s = stackalloc byte[8];
                        System.Buffers.Binary.BinaryPrimitives.WriteDoubleLittleEndian(s, System.Convert.ToDouble(v));
                        _b.Write(s);
                        return;
                    }
                case string str: U8(5); Text(str); return;
                case char c: U8(5); Text(c.ToString()); return;
                case byte[] bytes: U8(5); Blob(bytes); return;
                case Enum e: U8(3); I64(System.Convert.ToInt64(e)); return;
                case Vector2 v2: U8(7).U8(2).F32(v2.X).F32(v2.Y); return;
                case Vector3 v3: U8(7).U8(3).F32(v3.X).F32(v3.Y).F32(v3.Z); return;
                case Vector4 v4: U8(7).U8(4).F32(v4.X).F32(v4.Y).F32(v4.Z).F32(v4.W); return;
                case Quaternion q: U8(7).U8(5).F32(q.X).F32(q.Y).F32(q.Z).F32(q.W); return;
                case Entity en: U8(3); I64(en.Handle); return;
                case Player p: U8(3); I64(long.TryParse(p.Handle, out var h) ? h : 0); return;
                case Delegate d when Functions.HostId(d) is ulong host: U8(8).U8(1).U64(host); return;
                case Delegate d:
                    {
                        var (id, isNew) = Functions.Give(d);
                        if (isNew) _given.Add(id);
                        U8(8).U8(0).U64(id);
                        return;
                    }
                case Task: throw new ArgumentException("a Task can't be passed to another resource (await it first)");
            }
            if (depth >= MaxDepth) throw new ArgumentException($"values nest deeper than {MaxDepth} levels (or refer to themselves)");
            if (v is IDictionary<string, object?> sd)
            {
                var items = new List<object?>();
                foreach (var kv in sd) { items.Add(kv.Key); items.Add(kv.Value); }
                Pairs(items, depth);
                return;
            }
            if (v is IDictionary map)
            {
                var items = new List<object?>();
                foreach (DictionaryEntry kv in map) { items.Add(kv.Key); items.Add(kv.Value); }
                Pairs(items, depth);
                return;
            }
            if (v is IEnumerable list)
            {
                var items = new List<object?>();
                long i = 1;
                foreach (var x in list) { items.Add(i++); items.Add(x); }
                Pairs(items, depth);
                return;
            }
            var t = v.GetType();
            if (t.IsPrimitive || t.IsPointer) throw new ArgumentException($"a {t.Name} can't be passed to another resource");
            // Plain objects (anonymous types too): their public readable properties.
            var props = new List<object?>();
            foreach (var p in t.GetProperties(BindingFlags.Public | BindingFlags.Instance))
            {
                if (!p.CanRead || p.GetIndexParameters().Length != 0) continue;
                props.Add(p.Name);
                props.Add(p.GetValue(v));
            }
            foreach (var f in t.GetFields(BindingFlags.Public | BindingFlags.Instance))
            {
                props.Add(f.Name);
                props.Add(f.GetValue(v));
            }
            Pairs(props, depth);
        }

        private void Pairs(IReadOnlyList<object?> kv, int depth)
        {
            // Nil values are left out, as Lua tables can't hold them.
            int n = 0;
            for (int i = 0; i + 1 < kv.Count; i += 2) if (kv[i] != null && kv[i + 1] != null) n++;
            U8(6); U32((uint)n);
            for (int i = 0; i + 1 < kv.Count; i += 2)
            {
                if (kv[i] == null || kv[i + 1] == null) continue;
                Take();
                Value(kv[i], depth + 1);
                Value(kv[i + 1], depth + 1);
            }
        }

        public void Send(Stream s)
        {
            var body = _b.ToArray();
            Span<byte> len = stackalloc byte[4];
            System.Buffers.Binary.BinaryPrimitives.WriteUInt32LittleEndian(len, (uint)body.Length);
            s.Write(len);
            s.Write(body, 0, body.Length);
            s.Flush();
        }
    }

    /// <summary>Reads one frame body.</summary>
    internal sealed class FrameReader
    {
        public const int MaxFrame = 32 * 1024 * 1024;
        private readonly byte[] _b;
        private int _at;

        public FrameReader(byte[] b) { _b = b; }

        public static byte[]? Read(Stream s)
        {
            var len = new byte[4];
            if (!Fill(s, len)) return null;
            int n = (int)System.Buffers.Binary.BinaryPrimitives.ReadUInt32LittleEndian(len);
            if (n <= 0 || n > MaxFrame) throw new InvalidDataException($"a frame of {n} bytes");
            var body = new byte[n];
            if (!Fill(s, body)) throw new EndOfStreamException("the server closed the pipe inside a frame");
            return body;
        }

        private static bool Fill(Stream s, byte[] buf)
        {
            int got = 0;
            while (got < buf.Length)
            {
                int r = s.Read(buf, got, buf.Length - got);
                if (r == 0) { if (got == 0) return false; throw new EndOfStreamException("the server closed the pipe inside a frame"); }
                got += r;
            }
            return true;
        }

        private ReadOnlySpan<byte> Take(int n)
        {
            if (n < 0 || _at + n > _b.Length) throw new InvalidDataException("a frame ended early");
            var s = new ReadOnlySpan<byte>(_b, _at, n);
            _at += n;
            return s;
        }

        public byte U8() => Take(1)[0];
        public uint U32() => System.Buffers.Binary.BinaryPrimitives.ReadUInt32LittleEndian(Take(4));
        public ulong U64() => System.Buffers.Binary.BinaryPrimitives.ReadUInt64LittleEndian(Take(8));
        public long I64() => System.Buffers.Binary.BinaryPrimitives.ReadInt64LittleEndian(Take(8));
        public byte[] Blob() => Take((int)U32()).ToArray();
        public string Text() => Encoding.UTF8.GetString(Blob());
        private float F() => (float)System.Buffers.Binary.BinaryPrimitives.ReadDoubleLittleEndian(Take(8));

        public List<object?> Values(bool rawStrings = false)
        {
            uint n = U32();
            var l = new List<object?>((int)Math.Min(n, 1024));
            for (uint i = 0; i < n; i++) l.Add(Value(rawStrings));
            return l;
        }

        private static readonly UTF8Encoding Strict = new UTF8Encoding(false, true);

        /// <summary>Strings are <c>string</c> (or <c>byte[]</c> if not UTF-8), whole numbers <c>int</c> when
        /// they fit (else <c>long</c>), other numbers <c>double</c>. Tables keyed exactly 1..n (and empty
        /// ones) are <c>List&lt;object&gt;</c>; others are <c>ExpandoObject</c>s with string keys, so
        /// <c>dynamic</c> reads their fields. Vectors are <c>Vector2</c>, <c>Vector3</c>, <c>Vector4</c> or
        /// <c>Quaternion</c>, functions <c>CallbackDelegate</c> (this resource's own come back as they were).</summary>
        public object? Value(bool rawStrings = false)
        {
            switch (U8())
            {
                case 0: return null;
                case 1: return false;
                case 2: return true;
                case 3: { long l = I64(); return l >= int.MinValue && l <= int.MaxValue ? (object)(int)l : l; }
                case 4: return System.Buffers.Binary.BinaryPrimitives.ReadDoubleLittleEndian(Take(8));
                case 5:
                    {
                        var b = Blob();
                        if (rawStrings) return b;
                        try { return Strict.GetString(b); } catch (DecoderFallbackException) { return b; }
                    }
                case 6:
                    {
                        uint n = U32();
                        var keys = new List<object>();
                        var vals = new List<object?>();
                        for (uint i = 0; i < n; i++)
                        {
                            var k = Value() ?? throw new InvalidDataException("a table key is nil");
                            keys.Add(k);
                            vals.Add(Value());
                        }
                        bool array = true;
                        var slots = new object?[keys.Count];
                        var filled = new bool[keys.Count];
                        for (int i = 0; i < keys.Count && array; i++)
                        {
                            if (keys[i] is int k && k >= 1 && k <= keys.Count && !filled[k - 1]) { slots[k - 1] = vals[i]; filled[k - 1] = true; }
                            else array = false;
                        }
                        if (array) return new List<object?>(slots);
                        var o = new ExpandoObject();
                        var d = (IDictionary<string, object?>)o;
                        for (int i = 0; i < keys.Count; i++)
                        {
                            var key = keys[i] switch
                            {
                                string s => s,
                                byte[] bs => Encoding.UTF8.GetString(bs),
                                bool bo => bo ? "true" : "false",
                                IFormattable f => f.ToString(null, System.Globalization.CultureInfo.InvariantCulture),
                                var x => x.ToString() ?? "",
                            };
                            d[key] = vals[i];
                        }
                        return o;
                    }
                case 7:
                    {
                        byte kind = U8();
                        float x = F(), y = F();
                        switch (kind)
                        {
                            case 2: return new Vector2(x, y);
                            case 3: return new Vector3(x, y, F());
                            case 4: return new Vector4(x, y, F(), F());
                            case 5: return new Quaternion(x, y, F(), F());
                            default: throw new InvalidDataException("unknown vector kind");
                        }
                    }
                case 8:
                    {
                        byte whose = U8();
                        ulong id = U64();
                        return whose == 0 ? Functions.Own(id) : Functions.Hold(id, remote: whose == 2);
                    }
                default: throw new InvalidDataException("unknown value tag");
            }
        }

        public void End()
        {
            if (_at != _b.Length) throw new InvalidDataException("a frame has bytes left over");
        }
    }
}
