// SixM: FiveM's BaseScript, written from its public C# documentation
// (docs.fivem.net/docs/scripting-manual/runtimes/csharp). Each class deriving from it in a resource's
// assembly is made once when the assembly loads.
using System;
using System.Collections.Generic;
using System.Reflection;
using System.Threading.Tasks;
using CitizenFX.Core.Host;
using CitizenFX.Core.Native;

namespace CitizenFX.Core
{
    public abstract class BaseScript
    {
        private readonly List<Func<Task>> _ticks = new();
        private readonly List<ulong> _commands = new();
        private bool _attached;

        /// <summary>This script's event handlers: <c>EventHandlers["name"] += new Action&lt;...&gt;(...)</c>.</summary>
        protected EventHandlerDictionary EventHandlers { get; } = new();
        /// <summary>Offers exports and calls other resources' exports.</summary>
        protected ExportDictionary Exports { get; } = new();
        /// <summary>The connected players.</summary>
        protected PlayerList Players { get; } = new();
        /// <summary>The global state bag.</summary>
        public static StateBag GlobalState { get; } = new("global");

        /// <summary>Runs every server frame. A handler whose Task hasn't finished isn't run again until it has.</summary>
        protected event Func<Task> Tick
        {
            add { _ticks.Add(value); Runtime.AddTick(value, this); }
            remove { _ticks.Remove(value); Runtime.RemoveTick(value); }
        }

        /// <summary>A Task that finishes after <paramref name="ms"/> milliseconds of server time.</summary>
        public static Task Delay(int ms) => Runtime.Delay(ms);

        /// <summary>Runs every handler of <paramref name="eventName"/> in every resource and language on this side.</summary>
        public static void TriggerEvent(string eventName, params object?[] args)
        {
            var all = new List<object?> { eventName };
            all.AddRange(args);
            Runtime.Request(Op.Emit, all);
        }

        /// <summary>Sends an event to every player's client.</summary>
        public static void TriggerClientEvent(string eventName, params object?[] args) => API.TriggerClientEvent(eventName, -1, args);

        /// <summary>Sends an event to one player's client.</summary>
        public static void TriggerClientEvent(Player player, string eventName, params object?[] args) => API.TriggerClientEvent(eventName, player.Handle, args);

        /// <summary>Sends a large event to every player little by little, <paramref name="bytesPerSecond"/> to each. Returns
        /// its id (FiveM's returns nothing).</summary>
        public static int TriggerLatentClientEvent(string eventName, int bytesPerSecond, params object?[] args) => API.TriggerLatentClientEvent(eventName, -1, bytesPerSecond, args);

        /// <summary>Sends a large event to one player little by little.</summary>
        public static int TriggerLatentClientEvent(Player player, string eventName, int bytesPerSecond, params object?[] args)
            => API.TriggerLatentClientEvent(eventName, player.Handle, bytesPerSecond, args);

        /// <summary>Starts a script made outside the assembly loader (scripts in the assembly start themselves).</summary>
        public static void RegisterScript(BaseScript script) => Runtime.Attach(script);

        /// <summary>Removes every handler, tick, export and command of <paramref name="script"/>.</summary>
        public static void UnregisterScript(BaseScript script) => Runtime.Detach(script);

        internal void AttachAttributes()
        {
            if (_attached) return;
            _attached = true;
            const BindingFlags all = BindingFlags.Instance | BindingFlags.Static | BindingFlags.Public | BindingFlags.NonPublic;
            for (var t = GetType(); t != null && t != typeof(BaseScript); t = t.BaseType)
            {
                foreach (var m in t.GetMethods(all | BindingFlags.DeclaredOnly))
                {
                    var target = m.IsStatic ? null : this;
                    foreach (var a in m.GetCustomAttributes<EventHandlerAttribute>())
                    {
                        var d = MakeDelegate(m, target);
                        EventHandlers.Local(a.Name, a.Net).Add(d);
                    }
                    foreach (var a in m.GetCustomAttributes<CommandAttribute>())
                    {
                        var what = $"command /{a.Command}";
                        var f = Calls.Handler(Calls.For(m, target, what, sourceFirst: true), what);
                        _commands.Add(Runtime.Register(Op.RegisterCommand, f, a.Command, a.Restricted));
                    }
                    foreach (var a in m.GetCustomAttributes<ExportAttribute>())
                        Exports.Add(a.Export, Calls.Export(Calls.For(m, target, $"export {a.Export}"), a.Export));
                    if (m.IsDefined(typeof(TickAttribute)))
                    {
                        if (m.GetParameters().Length != 0) { Runtime.Log($"[Tick] {t.Name}.{m.Name} must take no parameters", true); continue; }
                        Func<Task> tick = () => m.Invoke(target, null) as Task ?? Task.CompletedTask;
                        Tick += tick;
                    }
                }
            }
        }

        private static Delegate MakeDelegate(MethodInfo m, object? target)
        {
            var types = new List<Type>();
            foreach (var p in m.GetParameters()) types.Add(p.ParameterType);
            types.Add(m.ReturnType);
            var dt = System.Linq.Expressions.Expression.GetDelegateType(types.ToArray());
            return m.IsStatic ? m.CreateDelegate(dt) : m.CreateDelegate(dt, target);
        }

        internal void DetachAll()
        {
            EventHandlers.Clear();
            Exports.Clear();
            foreach (var t in _ticks) Runtime.RemoveTick(t);
            _ticks.Clear();
            foreach (var c in _commands) Runtime.Unregister(c);
            _commands.Clear();
            _attached = false;
        }
    }
}
