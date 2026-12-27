using System;
using System.Collections.Generic;
using CitizenFX.Core;
using CitizenFX.Core.Native;

namespace Scopes
{
    /// <summary>Reads convars, and prints the scope events it hears, as the Lua and JavaScript resources of the same test do.</summary>
    public class Watcher : BaseScript
    {
        public Watcher()
        {
            API.RegisterCommand("cs-read", new Action<int, List<object>, string>((src, args, raw) => Debug.WriteLine($"cs reads {API.GetConvar((string)args[0], "nothing")}")), false);
            EventHandlers["playerEnteredScope"] += new Action<IDictionary<string, object>>(d => Debug.WriteLine($"cs in {(string)d["player"]} {(string)d["for"]}"));
            EventHandlers["playerLeftScope"] += new Action<dynamic>(d => Debug.WriteLine($"cs out {d.player} {((IDictionary<string, object>)d)["for"]}"));
        }
    }
}
