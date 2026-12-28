// SixM: the managed side of a C# resource's process. The server sends one message at a time and
// waits; everything here runs on the one script thread while it waits, so scripts never race the
// server. Requests (natives, events, exports) go back to the server, which may call into this process
// again before it replies: messages nest strictly, like calls.
using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Runtime.Loader;
using System.Threading;
using System.Threading.Tasks;

namespace CitizenFX.Core.Host
{
    /// <summary>Where the code being run was called from.</summary>
    internal readonly struct CallSource
    {
        /// <summary>0: none (exports, commands, timers), 1: this side (""), 2: a player.</summary>
        public readonly byte Kind;
        public readonly uint Id;
        public CallSource(byte kind, uint id) { Kind = kind; Id = id; }
        public static readonly CallSource None = new CallSource(0, 0);
    }

    /// <summary>A function the server calls by id: a handler, an export, a command.</summary>
    internal delegate object? Invoker(List<object?> args, CallSource source);

    internal static class Runtime
    {
        public const uint Version = 5;

        private static Stream _in = Stream.Null;
        private static Stream _out = Stream.Null;
        private static int _mainThread;
        private static int _depth;
        private static bool _stopping;

        public static string ResourceName { get; private set; } = "";
        public static bool IsServer { get; private set; } = true;
        /// <summary>The server's clock (GetGameTimer), in milliseconds.</summary>
        public static long Now { get; private set; }
        public static int MaxTimers { get; private set; } = 10000;

        private static readonly Dictionary<ulong, Invoker> Funcs = new();
        private static readonly List<(long wake, long seq, TaskCompletionSource tcs)> Timers = new();
        private static long _timerSeq;
        private static readonly List<TickEntry> Ticks = new();
        private static readonly ConcurrentQueue<(SendOrPostCallback cb, object? state)> Posted = new();
        private static string _loadingDir = "";
        private static readonly List<BaseScript> Scripts = new();

        private sealed class TickEntry
        {
            public readonly Func<Task> Fn;
            public readonly object Owner;
            public Task? Running;
            public TickEntry(Func<Task> fn, object owner) { Fn = fn; Owner = owner; }
        }

        private sealed class ScriptContext : SynchronizationContext
        {
            public override void Post(SendOrPostCallback d, object? state) => Posted.Enqueue((d, state));
            public override void Send(SendOrPostCallback d, object? state)
            {
                if (OnScriptThread) d(state);
                else throw new InvalidOperationException("SixM: Send from another thread; use Post");
            }
            public override SynchronizationContext CreateCopy() => this;
        }

        public static bool OnScriptThread => Environment.CurrentManagedThreadId == _mainThread;

        public static int Run()
        {
            _mainThread = Environment.CurrentManagedThreadId;
            _in = Console.OpenStandardInput();
            _out = Console.OpenStandardOutput();
            // Standard output carries frames: script output goes to the server's log instead.
            Console.SetOut(new LogWriter(false));
            Console.SetError(new LogWriter(true));
            SynchronizationContext.SetSynchronizationContext(new ScriptContext());
            AssemblyLoadContext.Default.Resolving += Resolve;
            try
            {
                while (!_stopping)
                {
                    var body = FrameReader.Read(_in);
                    if (body == null) return 0;
                    Handle(body, top: true);
                }
                return 0;
            }
            catch (EndOfStreamException) { return 0; }
            catch (IOException) { return 0; }
        }

        // --- Messages from the server -------------------------------------------------------------

        private static void Handle(byte[] body, bool top)
        {
            var r = new FrameReader(body);
            byte kind = r.U8();
            if (kind == Kind.Stop) { _stopping = true; return; }
            if (kind == Kind.Reply) throw new InvalidDataException("a reply with no request");
            _depth++;
            List<object?> results = new();
            string? error = null;
            try
            {
                switch (kind)
                {
                    case Kind.Init:
                        {
                            uint v = r.U32();
                            if (v != Version) throw new InvalidOperationException($"SixM's .NET host speaks version {Version}, the server {v}: install the SixM.DotNetHost that came with this server");
                            ResourceName = r.Text();
                            IsServer = r.Text() == "server";
                            Now = (long)r.U64();
                            r.U64(); // memory limit: the process's GC heap limit enforces it
                            MaxTimers = (int)Math.Min(r.U32(), int.MaxValue);
                            r.End();
                            break;
                        }
                    case Kind.Load:
                        {
                            Now = (long)r.U64();
                            var file = r.Text();
                            var bytes = r.Blob();
                            r.End();
                            Load(file, bytes);
                            break;
                        }
                    case Kind.Call:
                        {
                            Now = (long)r.U64();
                            ulong id = r.U64();
                            var src = new CallSource(r.U8(), r.U32());
                            var args = r.Values();
                            r.End();
                            if (!Funcs.TryGetValue(id, out var f)) throw new InvalidOperationException("it was removed");
                            var v = f(args, src);
                            if (v != null) results.Add(v);
                            break;
                        }
                    case Kind.CallRef:
                        {
                            Now = (long)r.U64();
                            ulong id = r.U64();
                            var args = r.Values();
                            r.End();
                            var v = Functions.Run(id, args);
                            if (v != null) results.Add(v);
                            break;
                        }
                    case Kind.CallNet:
                        {
                            Now = (long)r.U64();
                            ulong id = r.U64();
                            var src = new CallSource(r.U8(), r.U32());
                            ulong token = r.U64();
                            var args = r.Values();
                            r.End();
                            var (finished, v) = Functions.RunNet(id, args, src, token);
                            results.Add(finished);
                            if (v != null) results.Add(v);
                            break;
                        }
                    case Kind.Connecting:
                        {
                            Now = (long)r.U64();
                            ulong id = r.U64();
                            uint temp = r.U32();
                            var name = r.Text();
                            ulong token = r.U64();
                            r.End();
                            if (!Funcs.TryGetValue(id, out var f)) throw new InvalidOperationException("it was removed");
                            var deferrals = new Deferrals(token);
                            Action<string> kick = reason => deferrals.Act(3, reason ?? "");
                            f(new List<object?> { name, kick, deferrals }, new CallSource(2, temp));
                            break;
                        }
                    case Kind.Tick:
                        {
                            Now = (long)r.U64();
                            for (uint n = r.U32(); n > 0; n--) Functions.Forget(r.U64());
                            r.End();
                            RunTimers();
                            break;
                        }
                    case Kind.Collect:
                        {
                            bool start = r.U8() != 0;
                            r.End();
                            if (start)
                            {
                                _collectAfter = LastFull().Index;
                                // In the background: a blocking one can take longer than a call may.
                                GC.Collect(2, GCCollectionMode.Forced, blocking: false);
                            }
                            results.Add(CollectionFinished());
                            break;
                        }
                    default:
                        throw new InvalidDataException($"unknown message {kind}");
                }
            }
            catch (Exception e)
            {
                error = Describe(e);
            }
            finally
            {
                _depth--;
            }
            // Work the code queued (await continuations, async void bodies) runs now, on the same budget.
            if (_depth == 0) Drain();
            // Taken once: a function is let go once, even if the results can't be written and the frame is made again.
            var collected = Functions.TakeCollected();
            var w = new FrameWriter(error == null ? Kind.Done : Kind.Fail);
            Stats(w, collected);
            if (error == null)
            {
                try { w.Values(results); }
                catch (ArgumentException e)
                {
                    w = new FrameWriter(Kind.Fail);
                    Stats(w, collected);
                    w.Text("its result: " + e.Message);
                }
            }
            else w.Text(error);
            w.Send(_out);
        }

        /// <summary>The last full collection before the one the server asked for; -1: none is awaited.</summary>
        private static long _collectAfter = -1;
        /// <summary>What the collection the server asked for left, and until when that is reported.</summary>
        private static long _live;
        private static long _liveUntil = long.MinValue;
        private static bool _outOfMemory;

        /// <summary>The last finished collection of the whole heap.</summary>
        private static GCMemoryInfo LastFull()
        {
            var background = GC.GetGCMemoryInfo(GCKind.Background);
            var blocking = GC.GetGCMemoryInfo(GCKind.FullBlocking);
            return background.Index > blocking.Index ? background : blocking;
        }

        /// <summary>Whether the collection the server asked for has finished.</summary>
        private static bool CollectionFinished()
        {
            if (_collectAfter < 0) return true;
            var last = LastFull();
            if (last.Index <= _collectAfter) return false;
            _collectAfter = -1;
            _live = last.HeapSizeBytes - last.FragmentedBytes;
            _liveUntil = Environment.TickCount64 + 500;
            return true;
        }

        /// <summary>
        /// The managed heap's size. Just after the server learned that its collection finished, it is what that
        /// left, so new garbage doesn't hide what was freed.
        /// </summary>
        private static long HeldMemory()
        {
            long held = GC.GetTotalMemory(false);
            return Environment.TickCount64 < _liveUntil ? Math.Min(_live, held) : held;
        }

        private static void Stats(FrameWriter w, List<ulong> collected)
        {
            w.U64((ulong)Math.Max(0, HeldMemory()));
            w.U32((uint)(Timers.Count + Ticks.Count + Posted.Count));
            long wake = -1;
            if (Ticks.Count > 0 || !Posted.IsEmpty) wake = Now;
            else if (Timers.Count > 0) wake = Timers.Min(t => t.wake);
            w.I64(wake);
            w.U8((byte)(_outOfMemory ? 1 : 0));
            _outOfMemory = false;
            w.U32((uint)collected.Count);
            foreach (var id in collected) w.U64(id);
        }

        public static string Describe(Exception e)
        {
            while (e is TargetInvocationException { InnerException: { } inner }) e = inner;
            if (e is AggregateException { InnerExceptions.Count: 1 } a) e = a.InnerExceptions[0];
            if (e is OutOfMemoryException)
            {
                _outOfMemory = true;
                return "out of memory (the resource's .NET heap is full)";
            }
            return e.ToString();
        }

        // --- Requests to the server ---------------------------------------------------------------

        /// <summary>Asks the server for something and serves its calls back until it replies.</summary>
        public static List<object?> Request(byte op, IReadOnlyList<object?> args, bool rawStrings = false)
        {
            if (!OnScriptThread)
                throw new InvalidOperationException("SixM APIs can be used only on the script thread (await back onto it instead of using Task.Run results directly)");
            if (_out == Stream.Null)
                throw new InvalidOperationException("SixM APIs can be used only inside a SixM server");
            var w = new FrameWriter(Kind.Request);
            w.U8(op);
            w.Values(args);
            w.Send(_out);
            while (true)
            {
                var body = FrameReader.Read(_in) ?? throw new EndOfStreamException("the server closed the pipe");
                if (body.Length > 0 && body[0] == Kind.Reply)
                {
                    var r = new FrameReader(body);
                    r.U8();
                    bool ok = r.U8() != 0;
                    if (!ok)
                    {
                        var msg = r.Text();
                        throw new SixMException(msg);
                    }
                    var vals = r.Values(rawStrings);
                    r.End();
                    return vals;
                }
                if (body.Length > 0 && body[0] == Kind.Stop) { _stopping = true; throw new EndOfStreamException("the resource is stopping"); }
                Handle(body, top: false);
            }
        }

        public static object? Request1(byte op, params object?[] args)
        {
            var r = Request(op, args);
            return r.Count > 0 ? r[0] : null;
        }

        public static void Log(string text, bool error)
        {
            if (!OnScriptThread || _out == Stream.Null)
            {
                // Other threads can't use the pipe: their output waits for the script thread.
                Posted.Enqueue((_ => Log(text, error), null));
                return;
            }
            var w = new FrameWriter(Kind.Log);
            w.U8(error ? (byte)1 : (byte)0).Text(text);
            w.Send(_out);
        }

        // --- Functions the server calls -----------------------------------------------------------

        public static ulong Register(byte op, Invoker f, params object?[] args)
        {
            var id = System.Convert.ToUInt64(Request1(op, args));
            Funcs[id] = f;
            return id;
        }

        public static void Unregister(ulong id)
        {
            Funcs.Remove(id);
            Request(Op.Off, new object?[] { (long)id });
        }

        // --- Timers, ticks and continuations -------------------------------------------------------

        /// <summary>Has <paramref name="job"/> run on the script thread soon.</summary>
        public static void Post(Action job) => Posted.Enqueue((_ => job(), null));

        public static Task Delay(int ms)
        {
            if (!OnScriptThread) return Task.Delay(Math.Max(0, ms));
            if (Timers.Count >= MaxTimers) throw new InvalidOperationException($"more than {MaxTimers} timers are waiting");
            var tcs = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            Timers.Add((Now + Math.Max(0, ms), ++_timerSeq, tcs));
            return tcs.Task;
        }

        public static void AddTick(Func<Task> fn, object owner) => Ticks.Add(new TickEntry(fn, owner));

        public static void RemoveTick(Func<Task> fn)
        {
            int i = Ticks.FindIndex(t => t.Fn == fn);
            if (i >= 0) Ticks.RemoveAt(i);
        }

        private static void RunTimers()
        {
            var due = Timers.Where(t => t.wake <= Now).OrderBy(t => t.wake).ThenBy(t => t.seq).ToList();
            Timers.RemoveAll(t => t.wake <= Now);
            foreach (var t in due) t.tcs.TrySetResult();
            // A tick whose last Task hasn't finished doesn't run again until it does.
            foreach (var t in Ticks.ToArray())
            {
                if (t.Running is { IsCompleted: false }) continue;
                try
                {
                    var task = t.Fn();
                    t.Running = task;
                    if (task != null) Observe(task, "tick");
                }
                catch (Exception e) { Log("tick: " + Describe(e), true); }
            }
        }

        /// <summary>Logs a task's failure when it ends.</summary>
        public static void Observe(Task task, string what)
        {
            if (task.IsCompleted)
            {
                if (task.IsFaulted) Log($"{what}: {Describe(task.Exception!)}", true);
                return;
            }
            task.ContinueWith(t => { if (t.IsFaulted) Log($"{what}: {Describe(t.Exception!)}", true); },
                CancellationToken.None, TaskContinuationOptions.ExecuteSynchronously, TaskScheduler.Default);
        }

        private static void Drain()
        {
            while (Posted.TryDequeue(out var job))
            {
                _depth++;
                try { job.cb(job.state); }
                catch (Exception e) { Log("unhandled error: " + Describe(e), true); }
                finally { _depth--; }
            }
        }

        // --- Assemblies ---------------------------------------------------------------------------

        private static void Load(string file, byte[] bytes)
        {
            var dir = file.Replace('\\', '/');
            int slash = dir.LastIndexOf('/');
            _loadingDir = slash >= 0 ? dir.Substring(0, slash + 1) : "";
            var asm = AssemblyLoadContext.Default.LoadFromStream(new MemoryStream(bytes));
            Type[] types;
            try { types = asm.GetTypes(); }
            catch (ReflectionTypeLoadException e)
            {
                var why = string.Join("; ", e.LoaderExceptions.Where(x => x != null).Select(x => x!.Message).Distinct());
                throw new InvalidOperationException($"can't load its types: {why}");
            }
            int made = 0;
            foreach (var t in types.Where(t => !t.IsAbstract && typeof(BaseScript).IsAssignableFrom(t)))
            {
                var ctor = t.GetConstructor(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic, Type.EmptyTypes);
                if (ctor == null) { Log($"{file}: {t.FullName} has no parameterless constructor, so it wasn't started", true); continue; }
                try
                {
                    var s = (BaseScript)ctor.Invoke(null);
                    BaseScript.RegisterScript(s);
                    made++;
                }
                catch (Exception e) { Log($"{file}: {t.FullName}: {Describe(e)}", true); }
            }
            if (made == 0 && !types.Any(t => typeof(BaseScript).IsAssignableFrom(t)))
                Log($"{file}: no class derives from BaseScript, so nothing runs", false);
        }

        internal static void Attach(BaseScript s)
        {
            if (Scripts.Contains(s)) return;
            Scripts.Add(s);
            s.AttachAttributes();
        }

        internal static void Detach(BaseScript s)
        {
            if (!Scripts.Remove(s)) return;
            s.DetachAll();
            Ticks.RemoveAll(t => ReferenceEquals(t.Owner, s));
        }

        /// <summary>Assemblies a resource's assembly references: SixM.Core itself (also for assemblies built
        /// against FiveM's CitizenFX.Core names), else <c>Name.dll</c> beside the loading file.</summary>
        private static Assembly? Resolve(AssemblyLoadContext ctx, AssemblyName name)
        {
            if (name.Name is "SixM.Core" or "CitizenFX.Core" or "CitizenFX.Core.Server")
                return typeof(BaseScript).Assembly;
            if (!OnScriptThread || string.IsNullOrEmpty(name.Name)) return null;
            try
            {
                var r = Request(Op.LoadFile, new object?[] { _loadingDir + name.Name + ".dll" }, rawStrings: true);
                if (r.Count > 0 && r[0] is byte[] b) return ctx.LoadFromStream(new MemoryStream(b));
            }
            catch (SixMException) { }
            return null;
        }
    }

    /// <summary>FiveM's <c>deferrals</c> for <c>playerConnecting</c>; call it as <c>dynamic</c>.</summary>
    public sealed class Deferrals
    {
        private readonly ulong _token;
        internal Deferrals(ulong token) { _token = token; }
        internal void Act(int kind, object? arg) => Runtime.Request(Op.ConnectingAction, new object?[] { (long)_token, kind, arg });
        public void defer() => Act(0, null);
        public void update(string message) => Act(1, message);
        public void done(string? failureReason = null) => Act(2, failureReason);
        public void handover(object data) => Act(4, data);
        /// <summary>Shows an Adaptive Card: JSON, or an object or dictionary of it. <c>callback(data, rawData)</c> gets each
        /// answer as an <c>IDictionary&lt;string, object&gt;</c> (also <c>dynamic</c>) and as the JSON the player sent.</summary>
        public void presentCard(object card, Delegate? callback = null) =>
            Runtime.Request(Op.ConnectingAction, new object?[] { (long)_token, 5, card, callback });
        public void Defer() => defer();
        public void Update(string message) => update(message);
        public void Done(string? failureReason = null) => done(failureReason);
        public void Handover(object data) => handover(data);
        public void PresentCard(object card, Delegate? callback = null) => presentCard(card, callback);
    }

    /// <summary>Console output, sent to the server's log under the resource's name.</summary>
    internal sealed class LogWriter : TextWriter
    {
        private readonly bool _error;
        private readonly System.Text.StringBuilder _line = new();
        public LogWriter(bool error) { _error = error; }
        public override System.Text.Encoding Encoding => System.Text.Encoding.UTF8;
        public override void Write(char value)
        {
            lock (_line)
            {
                if (value == '\n') { var s = _line.ToString().TrimEnd('\r'); _line.Clear(); Runtime.Log(s, _error); }
                else _line.Append(value);
            }
        }
        public override void Write(string? value)
        {
            if (value == null) return;
            foreach (var c in value) Write(c);
        }
        public override void WriteLine(string? value) { Write(value); Write('\n'); }
    }
}
