// SixM: FiveM's C# event and export dictionaries, from its public documentation.
using System;
using System.Collections.Generic;
using System.Dynamic;
using System.Linq;
using CitizenFX.Core.Host;

namespace CitizenFX.Core
{
    /// <summary><c>EventHandlers["name"] += new Action&lt;string&gt;(OnName);</c>. As on FiveM, handlers also take the
    /// event from players' clients (no <c>RegisterNetEvent</c> needed); check what clients send.</summary>
    public sealed class EventHandlerDictionary
    {
        private readonly Dictionary<string, EventHandlerEntry> _entries = new();

        public EventHandlerEntry this[string eventName]
        {
            get
            {
                if (!_entries.TryGetValue(eventName, out var e)) _entries[eventName] = e = new EventHandlerEntry(eventName, true);
                return e;
            }
            set { _entries[eventName] = value; }
        }

        public void Add(string eventName, Delegate handler) => this[eventName].Add(handler);
        public void Remove(string eventName, Delegate handler) { if (_entries.TryGetValue(eventName, out var e)) e.Remove(handler); }
        public bool ContainsKey(string eventName) => _entries.ContainsKey(eventName);
        public IEnumerable<string> Keys => _entries.Keys;

        internal EventHandlerEntry Local(string eventName, bool net)
        {
            var key = net ? eventName : "\0local\0" + eventName;
            if (!_entries.TryGetValue(key, out var e)) _entries[key] = e = new EventHandlerEntry(eventName, net);
            return e;
        }

        internal void Clear()
        {
            foreach (var e in _entries.Values) e.Clear();
            _entries.Clear();
        }
    }

    /// <summary>A function another resource passed: call it with anything that can cross. It may wait there; then it
    /// returns null at once.</summary>
    public delegate object? CallbackDelegate(params object?[] args);

    /// <summary>The handlers of one event.</summary>
    public sealed class EventHandlerEntry
    {
        private readonly string _name;
        private readonly bool _net;
        private readonly List<Delegate> _handlers = new();
        private ulong? _id;

        internal EventHandlerEntry(string name, bool net) { _name = name; _net = net; }

        public static EventHandlerEntry operator +(EventHandlerEntry e, Delegate d) { e.Add(d); return e; }
        public static EventHandlerEntry operator -(EventHandlerEntry e, Delegate d) { e.Remove(d); return e; }

        public void Add(Delegate d)
        {
            if (d == null) throw new ArgumentNullException(nameof(d));
            _handlers.Add(d);
            if (_id != null) return;
            var what = $"event {_name}";
            var calls = new Dictionary<Delegate, Invoker>();
            Invoker all = (args, source) =>
            {
                // One failing handler doesn't stop the others.
                foreach (var h in _handlers.ToArray())
                {
                    if (!calls.TryGetValue(h, out var f)) calls[h] = f = Calls.Handler(Calls.For(h, what), what);
                    try { f(args, source); }
                    catch (Exception ex) { Runtime.Log($"{what}: {Runtime.Describe(ex)}", true); }
                }
                return null;
            };
            if (_name == "playerConnecting" && Runtime.IsServer) _id = Runtime.Register(Op.OnConnecting, all);
            else
            {
                if (_net) Runtime.Request(Op.RegisterNet, new object?[] { _name });
                _id = Runtime.Register(Op.On, all, _name);
            }
        }

        public void Remove(Delegate d)
        {
            int i = _handlers.FindLastIndex(h => h.Equals(d));
            if (i >= 0) _handlers.RemoveAt(i);
            if (_handlers.Count == 0) Clear();
        }

        internal void Clear()
        {
            _handlers.Clear();
            if (_id is ulong id) { _id = null; Runtime.Unregister(id); }
        }
    }

    /// <summary><c>Exports.Add("name", new Func&lt;int, int&gt;(x =&gt; x * 2))</c> offers a function; <c>Exports["other"].name(1)</c>
    /// calls another resource's export (Lua, JavaScript or C#). Values are copied; a function
    /// passed or returned can be called while its resource runs, as a <see cref="CallbackDelegate"/>.</summary>
    public sealed class ExportDictionary
    {
        private readonly Dictionary<string, ulong> _mine = new();

        public void Add(string name, Delegate fn)
        {
            if (fn == null) throw new ArgumentNullException(nameof(fn));
            _mine[name] = Runtime.Register(Op.Export, Calls.Export(Calls.For(fn, $"export {name}"), name), name);
        }

        internal void Add(string name, Invoker f) => _mine[name] = Runtime.Register(Op.Export, f, name);

        /// <summary>The exports of <paramref name="resource"/>, called as <c>dynamic</c>.</summary>
        public dynamic this[string resource] => new ResourceExports(resource);

        internal void Clear()
        {
            foreach (var id in _mine.Values) Runtime.Unregister(id);
            _mine.Clear();
        }

        /// <summary>Calls export <paramref name="name"/> of <paramref name="resource"/>; its first result (or null), or a
        /// Task of it if the export waits.</summary>
        public static object? Call(string resource, string name, params object?[] args)
        {
            var all = new List<object?> { resource, name };
            all.AddRange(args);
            return Functions.Called(Runtime.Request(Op.CallExport, all));
        }

        private sealed class ResourceExports : DynamicObject
        {
            private readonly string _res;
            public ResourceExports(string res) { _res = res; }
            public override bool TryInvokeMember(InvokeMemberBinder binder, object?[]? args, out object? result)
            {
                result = Call(_res, binder.Name, args ?? Array.Empty<object?>());
                return true;
            }
            public override bool TryGetMember(GetMemberBinder binder, out object? result)
            {
                result = new ExportFunction(_res, binder.Name);
                return true;
            }
            public override bool TryGetIndex(GetIndexBinder binder, object[] indexes, out object? result)
            {
                result = new ExportFunction(_res, indexes.FirstOrDefault()?.ToString() ?? "");
                return true;
            }
        }

        private sealed class ExportFunction : DynamicObject
        {
            private readonly string _res, _name;
            public ExportFunction(string res, string name) { _res = res; _name = name; }
            public override bool TryInvoke(InvokeBinder binder, object?[]? args, out object? result)
            {
                result = Call(_res, _name, args ?? Array.Empty<object?>());
                return true;
            }
        }
    }
}
