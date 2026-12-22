// SixM: natives are the resource's Lua-side natives, forwarded, so C#, Lua and JavaScript behave the same.
using System;
using System.Collections.Generic;
using CitizenFX.Core.Host;

namespace CitizenFX.Core.Native
{
    /// <summary>Calls natives by name. <see cref="API"/> has typed methods for every native; this reaches any.</summary>
    public static class Native
    {
        /// <summary>Calls native <paramref name="path"/> (<c>GetPlayerName</c>, <c>SixM.AuditLog</c>) and returns its first result.</summary>
        public static dynamic? Call(string path, params object?[] args) => Invoke<object>(path, args);

        /// <summary>Every native this resource can call.</summary>
        public static IReadOnlyList<string> Names
        {
            get
            {
                var l = new List<string>();
                foreach (var n in Runtime.Request(Op.Natives, Array.Empty<object?>())) if (n is string s) l.Add(s);
                return l;
            }
        }

        /// <summary>Calls native <paramref name="path"/>; its first result converted to <typeparamref name="T"/>.</summary>
        public static T Invoke<T>(string path, object?[] args)
        {
            var all = new List<object?>(args.Length + 1) { path };
            all.AddRange(args);
            var r = Runtime.Request(Op.Native, all);
            var v = r.Count > 0 ? r[0] : null;
            return (T)Calls.To(v, typeof(T))!;
        }

        public static void InvokeVoid(string path, object?[] args)
        {
            var all = new List<object?>(args.Length + 1) { path };
            all.AddRange(args);
            Runtime.Request(Op.Native, all);
        }

        public static object?[] Concat(object?[] fixedArgs, object?[]? rest)
        {
            if (rest == null || rest.Length == 0) return fixedArgs;
            var a = new object?[fixedArgs.Length + rest.Length];
            fixedArgs.CopyTo(a, 0);
            rest.CopyTo(a, fixedArgs.Length);
            return a;
        }
    }
}
