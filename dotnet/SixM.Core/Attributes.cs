// SixM: the attributes of FiveM's C# API (docs.fivem.net/docs/scripting-manual/runtimes/csharp), from
// its documentation only.
using System;

namespace CitizenFX.Core
{
    /// <summary>Handles an event: <c>[EventHandler("name")] void OnName(...)</c> in a <see cref="BaseScript"/>.</summary>
    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public sealed class EventHandlerAttribute : Attribute
    {
        public string Name { get; }
        /// <summary>Whether players' clients may send this event too. As on FiveM, C# handlers accept network
        /// events without <c>RegisterNetEvent</c>, so check what clients send; set <c>Net = false</c> to keep an
        /// event local to the server.</summary>
        public bool Net { get; set; } = true;
        public EventHandlerAttribute(string name) { Name = name; }
    }

    /// <summary>Runs the method every server frame: <c>[Tick] async Task OnTick() { ... await Delay(100); }</c>.</summary>
    [AttributeUsage(AttributeTargets.Method)]
    public sealed class TickAttribute : Attribute { }

    /// <summary>Registers a console and chat command: <c>[Command("name")] void Name(int source, List&lt;object&gt; args, string raw)</c>.</summary>
    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public sealed class CommandAttribute : Attribute
    {
        public string Command { get; }
        /// <summary>Only principals allowed <c>command.&lt;name&gt;</c> may run it.</summary>
        public bool Restricted { get; set; }
        public CommandAttribute(string command) { Command = command; }
    }

    /// <summary>Offers the method to other resources (Lua, JavaScript, C#) as <c>exports.&lt;resource&gt;.&lt;name&gt;</c>.</summary>
    [AttributeUsage(AttributeTargets.Method, AllowMultiple = true)]
    public sealed class ExportAttribute : Attribute
    {
        public string Export { get; }
        public ExportAttribute(string export) { Export = export; }
    }

    /// <summary>The parameter gets the event's sender: a <see cref="Player"/>, or its server ID as <c>int</c> or <c>string</c>.</summary>
    [AttributeUsage(AttributeTargets.Parameter)]
    public sealed class FromSourceAttribute : Attribute { }

    /// <summary>An error the SixM server reported for a request (a native, an export, an event).</summary>
    public sealed class SixMException : Exception
    {
        public SixMException(string message) : base(message) { }
    }
}
