// SixM: functions passed between resources. A delegate given to another resource stays here under a number the
// others call it by; another resource's function is held by the server's id for it. Whoever holds one lets it
// go by garbage collection: the server says which of ours nobody holds with each tick, we say which of theirs
// were collected with each answer.
using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Linq;
using System.Linq.Expressions;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Threading;

namespace CitizenFX.Core.Host
{
    internal static class Functions
    {
        private static readonly Dictionary<ulong, Delegate> Mine = new();
        /// <summary>And back, so the same function keeps its number while others hold it.</summary>
        private static readonly Dictionary<Delegate, ulong> Numbers = new();
        private static ulong _next;
        private static readonly ConcurrentQueue<ulong> Collected = new();
        private static int _held;
        /// <summary>Delegates of other types made from another resource's function.</summary>
        private static readonly ConditionalWeakTable<Delegate, HostFunction> Converted = new();

        /// <summary>Another resource's function.</summary>
        internal sealed class HostFunction
        {
            public readonly ulong Id;
            public readonly CallbackDelegate Callback;
            public HostFunction(ulong id) { Id = id; Callback = Call; }
            ~HostFunction() { Interlocked.Decrement(ref _held); Collected.Enqueue(Id); }

            private object? Call(params object?[] args)
            {
                var all = new List<object?>(args.Length + 1) { Callback };
                all.AddRange(args);
                var r = Runtime.Request(Op.CallRef, all);
                return r.Count > 0 ? r[0] : null;
            }
        }

        /// <summary>The number others call <paramref name="d"/> by from now on, and whether it is new.</summary>
        public static (ulong Id, bool New) Give(Delegate d)
        {
            if (Numbers.TryGetValue(d, out var known)) return (known, false);
            Mine[++_next] = d;
            Numbers[d] = _next;
            return (_next, true);
        }

        public static void Forget(ulong id)
        {
            if (Mine.Remove(id, out var d)) Numbers.Remove(d);
        }

        public static Delegate Own(ulong id) => Mine.TryGetValue(id, out var d) ? d : throw new InvalidOperationException("the function was let go");

        public static CallbackDelegate Hold(ulong id)
        {
            // They are small, so the collector may not see a reason to run while the server keeps them all.
            if (Interlocked.Increment(ref _held) % 1024 == 0) GC.Collect(1, GCCollectionMode.Forced, blocking: true);
            return new HostFunction(id).Callback;
        }

        /// <summary>The server's id of the function <paramref name="d"/> calls, if it is another resource's.</summary>
        public static ulong? HostId(Delegate d)
            => d.Target is HostFunction f ? f.Id : Converted.TryGetValue(d, out var c) ? c.Id : null;

        /// <summary>Those of other resources collected since the last call.</summary>
        public static List<ulong> TakeCollected()
        {
            var l = new List<ulong>();
            while (Collected.TryDequeue(out var id)) l.Add(id);
            return l;
        }

        /// <summary>Calls function <paramref name="id"/> of ours for another resource. One that returns a Task still
        /// running carries on, and the caller gets nothing back.</summary>
        public static object? Run(ulong id, List<object?> args)
            => Calls.Result(Calls.For(Own(id), "callback")(args, CallSource.None), "callback", mayWait: true);

        /// <summary><paramref name="d"/> as delegate type <paramref name="t"/>, converting what goes in and out.</summary>
        public static Delegate As(Delegate d, Type t)
        {
            if (t.IsInstanceOfType(d)) return d;
            var invoke = t.GetMethod("Invoke") ?? throw new InvalidCastException($"can't make a {t.Name}");
            var ps = invoke.GetParameters().Select(p => Expression.Parameter(p.ParameterType, p.Name)).ToArray();
            if (ps.Any(p => p.IsByRef)) throw new InvalidCastException($"can't make a {t.Name}: it takes a parameter by reference");
            var call = d as CallbackDelegate ?? Dynamic(d);
            Expression args = ps.Length == 1 && invoke.GetParameters()[0].IsDefined(typeof(ParamArrayAttribute), false) && ps[0].Type == typeof(object[])
                ? ps[0]
                : Expression.NewArrayInit(typeof(object), ps.Select(p => Expression.Convert(p, typeof(object))));
            Expression body = Expression.Invoke(Expression.Constant(call), args);
            if (invoke.ReturnType != typeof(void))
            {
                var to = typeof(Calls).GetMethod(nameof(Calls.To), BindingFlags.Static | BindingFlags.Public)!;
                body = Expression.Convert(Expression.Call(to, body, Expression.Constant(invoke.ReturnType)), invoke.ReturnType);
            }
            var made = Expression.Lambda(t, body, ps).Compile();
            if (d.Target is HostFunction h) Converted.Add(made, h);
            else if (Converted.TryGetValue(d, out var c)) Converted.Add(made, c);
            return made;
        }

        private static CallbackDelegate Dynamic(Delegate d)
        {
            var f = Calls.For(d, "callback");
            return args => f(new List<object?>(args), CallSource.None);
        }
    }
}
