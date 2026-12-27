// SixM: natives that take C# delegates, written by hand. The rest are generated (API.g.cs).
using System;
using System.Collections.Generic;
using CitizenFX.Core.Host;

namespace CitizenFX.Core.Native
{
    public static partial class API
    {
        /// <summary>Registers <c>/name</c>; <paramref name="handler"/> gets <c>(int source, List&lt;object&gt; args, string raw)</c>
        /// (source 0 for the server console), or a <c>[FromSource] Player</c> first. Returns the id for
        /// <see cref="UnregisterCommand"/>.</summary>
        public static int RegisterCommand(string commandName, Delegate handler, bool restricted)
        {
            var what = $"command /{commandName}";
            var id = Runtime.Register(Op.RegisterCommand, Calls.Handler(Calls.For(handler, what, sourceFirst: true), what), commandName, restricted);
            return unchecked((int)id);
        }

        public static void UnregisterCommand(int commandId) => Runtime.Unregister(unchecked((ulong)(uint)commandId));

        /// <summary>Calls <paramref name="handler"/> <c>(string bagName, string key, dynamic value, int reserved, bool replicated)</c>
        /// when a matching state bag key changes (null matches any). Returns the cookie for <see cref="RemoveStateBagChangeHandler"/>.</summary>
        public static int AddStateBagChangeHandler(string? keyFilter, string? bagFilter, Delegate handler)
        {
            var what = "state bag handler";
            var id = Runtime.Register(Op.AddStateHandler, Calls.Handler(Calls.For(handler, what), what), keyFilter, bagFilter);
            return unchecked((int)id);
        }

        public static void RemoveStateBagChangeHandler(int cookie) => Runtime.Unregister(unchecked((ulong)(uint)cookie));

        /// <summary>Calls <paramref name="handler"/> <c>(string name, dynamic reserved)</c> when a matching convar's value
        /// changes. The filter is a name, a pattern such as <c>hud:*</c>, or null for every convar. Returns the cookie for
        /// <see cref="RemoveConvarChangeListener"/>.</summary>
        public static int AddConvarChangeListener(string? filter, Delegate handler)
        {
            var what = "convar change listener";
            var id = Runtime.Register(Op.AddConvarHandler, Calls.Handler(Calls.For(handler, what), what), filter);
            return unchecked((int)id);
        }

        public static void RemoveConvarChangeListener(int cookie) => Runtime.Unregister(unchecked((ulong)(uint)cookie));

        /// <summary>Sends an event to player <paramref name="target"/> (a server ID), or to everyone with -1.</summary>
        public static void TriggerClientEvent(string eventName, object target, params object?[] args)
            => Native.InvokeVoid("TriggerClientEvent", Native.Concat(new object?[] { eventName, target }, args));

        /// <summary>Sends up to 4 MiB of arguments little by little, <paramref name="bytesPerSecond"/> to each player (0 or
        /// less: 25000). Returns the event's id, for <see cref="SixM.GetLatentEventProgress"/> and <see cref="SixM.CancelLatentEvent"/>.</summary>
        public static int TriggerLatentClientEvent(string eventName, object target, int bytesPerSecond, params object?[] args)
            => Native.Invoke<int>("TriggerLatentClientEvent", Native.Concat(new object?[] { eventName, target, bytesPerSecond }, args));

        /// <summary>Runs every handler of the event on this side (as <see cref="BaseScript.TriggerEvent"/>).</summary>
        public static void TriggerEvent(string eventName, params object?[] args) => BaseScript.TriggerEvent(eventName, args);
    }
}
