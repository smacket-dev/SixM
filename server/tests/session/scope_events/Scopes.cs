using System;
using System.Collections.Generic;
using CitizenFX.Core;

namespace Scopes
{
    /// <summary>Prints the scope events it hears, as the Lua and JavaScript resources of the same test do.</summary>
    public class Watcher : BaseScript
    {
        public Watcher()
        {
            EventHandlers["playerEnteredScope"] += new Action<IDictionary<string, object>>(d => Debug.WriteLine($"cs in {(string)d["player"]} {(string)d["for"]}"));
            EventHandlers["playerLeftScope"] += new Action<dynamic>(d => Debug.WriteLine($"cs out {d.player} {((IDictionary<string, object>)d)["for"]}"));
        }
    }
}
