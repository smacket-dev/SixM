using System;
using CitizenFX.Core.Native;

namespace CitizenFX.Core
{
    /// <summary>A vehicle, ped or object, by its server script handle.</summary>
    public sealed class Entity : IEquatable<Entity>
    {
        public int Handle { get; }
        private Entity(int handle) { Handle = handle; }
        /// <summary>The entity with this handle, or null for 0. It may not exist (any more): see <see cref="Exists"/>.</summary>
        public static Entity? FromHandle(int handle) => handle == 0 ? null : new Entity(handle);
        public static Entity? FromNetworkId(int networkId) => FromHandle(API.NetworkGetEntityFromNetworkId(networkId));
        public bool Exists() => API.DoesEntityExist(Handle);
        public int NetworkId => API.NetworkGetNetworkIdFromEntity(Handle);
        public int Model => API.GetEntityModel(Handle);
        public Vector3 Position { get => API.GetEntityCoords(Handle); set => API.SetEntityCoords(Handle, value.X, value.Y, value.Z); }
        public float Heading { get => API.GetEntityHeading(Handle); set => API.SetEntityHeading(Handle, value); }
        /// <summary>The entity's state bag, as Lua's <c>Entity(handle).state</c>.</summary>
        public StateBag State => new StateBag("entity:" + Handle.ToString(System.Globalization.CultureInfo.InvariantCulture));
        public void Delete() => API.DeleteEntity(Handle);
        public bool Equals(Entity? o) => o != null && o.Handle == Handle;
        public override bool Equals(object? o) => o is Entity e && Equals(e);
        public override int GetHashCode() => Handle;
        public override string ToString() => Handle.ToString(System.Globalization.CultureInfo.InvariantCulture);
    }
}
