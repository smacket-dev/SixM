using System;
using System.Collections;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using CitizenFX.Core.Native;

namespace CitizenFX.Core
{
    /// <summary>A connected player, by server ID (<see cref="Handle"/>).</summary>
    public sealed class Player : IEquatable<Player>
    {
        /// <summary>The server ID, as a string (FiveM's form).</summary>
        public string Handle { get; }
        public Player(string handle) { Handle = handle; }
        public Player(int handle) : this(handle.ToString(CultureInfo.InvariantCulture)) { }
        public string Name => API.GetPlayerName(Handle) ?? "";
        public IdentifierCollection Identifiers => new IdentifierCollection(Handle);
        public StateBag State => new StateBag("player:" + Handle);
        /// <summary>The player's ped (a server script handle).</summary>
        public int Character => API.GetPlayerPed(Handle);
        public void Drop(string reason) => API.DropPlayer(Handle, reason);
        /// <summary>Sends an event to this player's client.</summary>
        public void TriggerEvent(string eventName, params object?[] args) => API.TriggerClientEvent(eventName, Handle, args);

        /// <summary>Sends a large event to this player little by little. Returns its id.</summary>
        public int TriggerLatentEvent(string eventName, int bytesPerSecond, params object?[] args) => API.TriggerLatentClientEvent(eventName, Handle, bytesPerSecond, args);
        public bool Equals(Player? o) => o != null && o.Handle == Handle;
        public override bool Equals(object? o) => o is Player p && Equals(p);
        public override int GetHashCode() => Handle.GetHashCode();
        public override string ToString() => Handle;
    }

    /// <summary>A player's identifiers; <c>Identifiers["license"]</c> is the value without its <c>license:</c> prefix.</summary>
    public sealed class IdentifierCollection : IEnumerable<string>
    {
        private readonly string _handle;
        internal IdentifierCollection(string handle) { _handle = handle; }
        public string? this[string type]
        {
            get
            {
                var id = API.GetPlayerIdentifierByType(_handle, type);
                var prefix = type + ":";
                return id != null && id.StartsWith(prefix, StringComparison.Ordinal) ? id.Substring(prefix.Length) : id;
            }
        }
        public IEnumerator<string> GetEnumerator() => ((IEnumerable<string>)(API.GetPlayerIdentifiers(_handle) ?? Array.Empty<string>())).GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();
    }

    /// <summary>The connected players.</summary>
    public sealed class PlayerList : IEnumerable<Player>
    {
        public Player? this[int serverId] => this.FirstOrDefault(p => p.Handle == serverId.ToString(CultureInfo.InvariantCulture));
        public Player? this[string name] => this.FirstOrDefault(p => p.Name == name);
        public IEnumerator<Player> GetEnumerator() => (API.GetPlayers() ?? Array.Empty<string>()).Select(h => new Player(h)).GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();
    }
}
