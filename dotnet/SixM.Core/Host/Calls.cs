// SixM: calling C# delegates with values that came from other resources, and converting values to the
// types scripts ask for.
using System;
using System.Collections;
using System.Collections.Generic;
using System.Dynamic;
using System.Globalization;
using System.Linq;
using System.Reflection;
using System.Threading.Tasks;

namespace CitizenFX.Core.Host
{
    internal static class Calls
    {
        /// <summary>An invoker for <paramref name="d"/>: arguments are converted to its parameter types,
        /// a <c>[FromSource]</c> parameter gets the caller. With <paramref name="sourceFirst"/> (commands),
        /// the first argument is the caller.</summary>
        public static Invoker For(Delegate d, string what, bool sourceFirst = false)
            => For(d.Method, d.Target, what, sourceFirst, d);

        public static Invoker For(MethodInfo m, object? target, string what, bool sourceFirst = false, Delegate? d = null)
        {
            var ps = m.GetParameters();
            // Closed delegates over static methods have an extra first parameter.
            if (d != null && d.Method.IsStatic && d.Target != null && ps.Length > 0) ps = ps.Skip(1).ToArray();
            bool hasSourceParam = ps.Any(p => p.IsDefined(typeof(FromSourceAttribute), false));
            return (args, source) =>
            {
                var call = new object?[ps.Length];
                int next = 0;
                if (sourceFirst && hasSourceParam && args.Count > 0)
                {
                    uint id = args[0] is int i ? (uint)Math.Max(0, i) : 0u;
                    source = id > 0 ? new CallSource(2, id) : new CallSource(1, 0);
                    next = 1;
                }
                for (int i = 0; i < ps.Length; i++)
                {
                    var p = ps[i];
                    if (p.IsDefined(typeof(FromSourceAttribute), false)) { call[i] = FromSource(source, p.ParameterType); continue; }
                    if (i == ps.Length - 1 && p.IsDefined(typeof(ParamArrayAttribute), false))
                    {
                        var et = p.ParameterType.GetElementType()!;
                        var rest = Array.CreateInstance(et, Math.Max(0, args.Count - next));
                        for (int j = 0; next < args.Count; j++, next++) rest.SetValue(To(args[next], et), j);
                        call[i] = rest;
                        continue;
                    }
                    if (next < args.Count)
                    {
                        try { call[i] = To(args[next++], p.ParameterType); }
                        catch (InvalidCastException e) { throw new InvalidCastException($"{what}, parameter {p.Name}: {e.Message}"); }
                    }
                    else if (p.HasDefaultValue) call[i] = p.DefaultValue;
                    else call[i] = p.ParameterType.IsValueType ? Activator.CreateInstance(p.ParameterType) : null;
                }
                object? result;
                try { result = d != null ? d.DynamicInvoke(call) : m.Invoke(target, call); }
                catch (TargetInvocationException e) when (e.InnerException != null)
                {
                    System.Runtime.ExceptionServices.ExceptionDispatchInfo.Capture(e.InnerException).Throw();
                    throw;
                }
                return result;
            };
        }

        /// <summary>Handlers: a returned Task is watched for failure.</summary>
        public static Invoker Handler(Invoker f, string what) => (args, source) =>
        {
            var r = f(args, source);
            if (r is Task t) Runtime.Observe(t, what);
            return null;
        };

        /// <summary>Exports: a finished Task gives its result; one still running is an error (callers can't wait).</summary>
        public static Invoker Export(Invoker f, string name) => (args, source)
            => Result(f(args, source), $"export {name}", mayWait: false);

        /// <summary>What a function another resource called gives back: a finished Task's result. One still running is
        /// watched for failure, and is an error unless it may wait (then nothing goes back).</summary>
        public static object? Result(object? r, string what, bool mayWait)
        {
            if (r is not Task t) return r;
            if (!t.IsCompleted)
            {
                Runtime.Observe(t, what);
                return mayWait ? null : throw new InvalidOperationException("it returned a Task that hasn't finished; exports called from other resources must return a value");
            }
            if (t.IsFaulted) throw t.Exception!.InnerExceptions.Count == 1 ? t.Exception.InnerExceptions[0] : t.Exception;
            // An async Task method's Task is a Task<VoidTaskResult> underneath.
            var value = t.GetType().IsGenericType ? t.GetType().GetProperty("Result")?.GetValue(t) : null;
            return value?.GetType().Name == "VoidTaskResult" ? null : value;
        }

        private static object? FromSource(CallSource s, Type t)
        {
            if (t == typeof(Player)) return s.Kind == 2 ? new Player(s.Id.ToString(CultureInfo.InvariantCulture)) : null;
            if (t == typeof(int)) return s.Kind == 2 ? (int)s.Id : 0;
            if (t == typeof(uint)) return s.Kind == 2 ? s.Id : 0u;
            if (t == typeof(long)) return s.Kind == 2 ? (long)s.Id : 0L;
            if (t == typeof(string) || t == typeof(object)) return s.Kind == 2 ? s.Id.ToString(CultureInfo.InvariantCulture) : "";
            throw new InvalidCastException($"[FromSource] takes Player, int or string, not {t.Name}");
        }

        /// <summary>Converts a copied value to <paramref name="t"/>.</summary>
        public static object? To(object? v, Type t)
        {
            if (t == typeof(object)) return v;
            var nullable = Nullable.GetUnderlyingType(t);
            if (v == null) return t.IsValueType && nullable == null ? Activator.CreateInstance(t) : null;
            if (nullable != null) t = nullable;
            if (t.IsInstanceOfType(v) && !(v is IList && t.IsArray)) return v;
            if (v is Delegate fn) return typeof(Delegate).IsAssignableFrom(t) ? Functions.As(fn, t) : throw Bad(v, t);
            if (Components(v) is { } parts && t != typeof(string))
            {
                // A vector for one of another size, or as a list or dictionary of its components.
                if (typeof(IDictionary<string, object?>).IsAssignableFrom(t) || (t.IsGenericType && t.GetGenericTypeDefinition() is var gd && (gd == typeof(Dictionary<,>) || gd == typeof(IReadOnlyDictionary<,>))))
                {
                    IDictionary<string, object?> named = new ExpandoObject();
                    for (int i = 0; i < parts.Count; i++) named["xyzw"[i].ToString()] = parts[i];
                    v = named;
                }
                else v = parts;
                if (t.IsInstanceOfType(v) && !t.IsArray) return v;
            }
            if (t == typeof(string))
                return v switch
                {
                    byte[] b => System.Text.Encoding.UTF8.GetString(b),
                    IFormattable f => f.ToString(null, CultureInfo.InvariantCulture),
                    bool b => b ? "true" : "false",
                    _ => v.ToString(),
                };
            if (t == typeof(bool))
                return v switch { int i => i != 0, long l => l != 0, double d => d != 0, string s => s == "true" || s == "1", _ => throw Bad(v, t) };
            if (t.IsEnum) return Enum.ToObject(t, To(v, Enum.GetUnderlyingType(t))!);
            if (IsNumber(t))
            {
                if (v is string s)
                {
                    if (!double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out var parsed)) throw Bad(v, t);
                    v = parsed;
                }
                if (v is bool bv) v = bv ? 1 : 0;
                if (v is int or long)
                {
                    long l = System.Convert.ToInt64(v, CultureInfo.InvariantCulture);
                    return Type.GetTypeCode(t) switch
                    {
                        TypeCode.Int32 => unchecked((int)l),
                        TypeCode.UInt32 => unchecked((uint)l),
                        TypeCode.Int64 => l,
                        TypeCode.UInt64 => unchecked((ulong)l),
                        TypeCode.Int16 => unchecked((short)l),
                        TypeCode.UInt16 => unchecked((ushort)l),
                        TypeCode.Byte => unchecked((byte)l),
                        TypeCode.SByte => unchecked((sbyte)l),
                        TypeCode.Single => (float)l,
                        TypeCode.Double => (double)l,
                        TypeCode.Decimal => (decimal)l,
                        _ => throw Bad(v, t),
                    };
                }
                if (v is double d)
                {
                    return Type.GetTypeCode(t) switch
                    {
                        TypeCode.Single => (float)d,
                        TypeCode.Double => d,
                        TypeCode.Decimal => (decimal)d,
                        _ => System.Convert.ChangeType(Math.Truncate(d), t, CultureInfo.InvariantCulture),
                    };
                }
                throw Bad(v, t);
            }
            if (t == typeof(Vector3) || t == typeof(Vector2) || t == typeof(Vector4) || t == typeof(Quaternion))
            {
                float C(string k, int i)
                {
                    if (v is IDictionary<string, object?> d && d.TryGetValue(k, out var x) && x != null) return (float)To(x, typeof(float))!;
                    if (v is IList l && i < l.Count && l[i] != null) return (float)To(l[i], typeof(float))!;
                    return 0f;
                }
                if (v is not IDictionary<string, object?> && v is not IList) throw Bad(v, t);
                if (t == typeof(Vector3)) return new Vector3(C("x", 0), C("y", 1), C("z", 2));
                if (t == typeof(Vector2)) return new Vector2(C("x", 0), C("y", 1));
                if (t == typeof(Quaternion)) return new Quaternion(C("x", 0), C("y", 1), C("z", 2), C("w", 3));
                return new Vector4(C("x", 0), C("y", 1), C("z", 2), C("w", 3));
            }
            if (t == typeof(Player))
                return new Player(System.Convert.ToString(v, CultureInfo.InvariantCulture) ?? "0");
            if (t == typeof(Entity)) return Entity.FromHandle((int)To(v, typeof(int))!);
            if (t == typeof(byte[]) && v is string str) return System.Text.Encoding.UTF8.GetBytes(str);
            if (t.IsArray && v is IList list)
            {
                var et = t.GetElementType()!;
                var a = Array.CreateInstance(et, list.Count);
                for (int i = 0; i < list.Count; i++) a.SetValue(To(list[i], et), i);
                return a;
            }
            if (t.IsGenericType && v is IList src)
            {
                var g = t.GetGenericTypeDefinition();
                if (g == typeof(List<>) || g == typeof(IList<>) || g == typeof(IEnumerable<>) || g == typeof(IReadOnlyList<>) || g == typeof(ICollection<>) || g == typeof(IReadOnlyCollection<>))
                {
                    var et = t.GetGenericArguments()[0];
                    var l = (IList)Activator.CreateInstance(typeof(List<>).MakeGenericType(et))!;
                    foreach (var x in src) l.Add(To(x, et));
                    return l;
                }
            }
            if (t.IsGenericType && (v is IDictionary<string, object?> || v is IList { Count: 0 }))
            {
                var g = t.GetGenericTypeDefinition();
                if (g == typeof(Dictionary<,>) || g == typeof(IDictionary<,>) || g == typeof(IReadOnlyDictionary<,>))
                {
                    var ga = t.GetGenericArguments();
                    var dict = (IDictionary)Activator.CreateInstance(typeof(Dictionary<,>).MakeGenericType(ga))!;
                    if (v is IDictionary<string, object?> sd)
                        foreach (var kv in sd) dict[To(kv.Key, ga[0])!] = To(kv.Value, ga[1]);
                    return dict;
                }
            }
            if (t == typeof(ExpandoObject) && v is IList { Count: 0 }) return new ExpandoObject();
            throw Bad(v, t);
        }

        private static List<object?>? Components(object v) => v switch
        {
            Vector2 a => new() { a.X, a.Y },
            Vector3 a => new() { a.X, a.Y, a.Z },
            Vector4 a => new() { a.X, a.Y, a.Z, a.W },
            Quaternion a => new() { a.X, a.Y, a.Z, a.W },
            _ => null,
        };

        private static bool IsNumber(Type t) => Type.GetTypeCode(t) is TypeCode.Int32 or TypeCode.UInt32 or TypeCode.Int64
            or TypeCode.UInt64 or TypeCode.Int16 or TypeCode.UInt16 or TypeCode.Byte or TypeCode.SByte or TypeCode.Single
            or TypeCode.Double or TypeCode.Decimal;

        private static InvalidCastException Bad(object v, Type t) => new InvalidCastException($"can't convert {Describe(v)} to {t.Name}");

        private static string Describe(object v) => v switch
        {
            IList => "a list",
            Delegate => "a function",
            IDictionary<string, object?> => "a table",
            _ => $"{v.GetType().Name} {v}",
        };
    }
}
