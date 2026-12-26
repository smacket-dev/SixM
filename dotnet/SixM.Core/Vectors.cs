using System;
using System.Globalization;

namespace CitizenFX.Core
{
    /// <summary>A position or direction. Natives return these. Events, exports and state bags keep them: Lua gets a
    /// <c>vector3</c>, JavaScript an array.</summary>
    public struct Vector3 : IEquatable<Vector3>
    {
        public float X, Y, Z;
        public Vector3(float x, float y, float z) { X = x; Y = y; Z = z; }
        public static Vector3 Zero => default;
        public float Length() => MathF.Sqrt(X * X + Y * Y + Z * Z);
        public float LengthSquared() => X * X + Y * Y + Z * Z;
        public static float Distance(Vector3 a, Vector3 b) => (a - b).Length();
        public static float DistanceSquared(Vector3 a, Vector3 b) => (a - b).LengthSquared();
        public float DistanceToSquared(Vector3 o) => DistanceSquared(this, o);
        public Vector3 Normalized { get { var l = Length(); return l > 0 ? this / l : this; } }
        public static Vector3 operator +(Vector3 a, Vector3 b) => new(a.X + b.X, a.Y + b.Y, a.Z + b.Z);
        public static Vector3 operator -(Vector3 a, Vector3 b) => new(a.X - b.X, a.Y - b.Y, a.Z - b.Z);
        public static Vector3 operator -(Vector3 a) => new(-a.X, -a.Y, -a.Z);
        public static Vector3 operator *(Vector3 a, float s) => new(a.X * s, a.Y * s, a.Z * s);
        public static Vector3 operator *(float s, Vector3 a) => a * s;
        public static Vector3 operator /(Vector3 a, float s) => new(a.X / s, a.Y / s, a.Z / s);
        public static bool operator ==(Vector3 a, Vector3 b) => a.Equals(b);
        public static bool operator !=(Vector3 a, Vector3 b) => !a.Equals(b);
        public bool Equals(Vector3 o) => X == o.X && Y == o.Y && Z == o.Z;
        public override bool Equals(object? o) => o is Vector3 v && Equals(v);
        public override int GetHashCode() => HashCode.Combine(X, Y, Z);
        public override string ToString() => string.Format(CultureInfo.InvariantCulture, "X:{0} Y:{1} Z:{2}", X, Y, Z);
    }

    public struct Vector2 : IEquatable<Vector2>
    {
        public float X, Y;
        public Vector2(float x, float y) { X = x; Y = y; }
        public static Vector2 Zero => default;
        public float Length() => MathF.Sqrt(X * X + Y * Y);
        public float LengthSquared() => X * X + Y * Y;
        public static float Distance(Vector2 a, Vector2 b) => (a - b).Length();
        public static Vector2 operator +(Vector2 a, Vector2 b) => new(a.X + b.X, a.Y + b.Y);
        public static Vector2 operator -(Vector2 a, Vector2 b) => new(a.X - b.X, a.Y - b.Y);
        public static Vector2 operator *(Vector2 a, float s) => new(a.X * s, a.Y * s);
        public static Vector2 operator /(Vector2 a, float s) => new(a.X / s, a.Y / s);
        public static bool operator ==(Vector2 a, Vector2 b) => a.Equals(b);
        public static bool operator !=(Vector2 a, Vector2 b) => !a.Equals(b);
        public bool Equals(Vector2 o) => X == o.X && Y == o.Y;
        public override bool Equals(object? o) => o is Vector2 v && Equals(v);
        public override int GetHashCode() => HashCode.Combine(X, Y);
        public override string ToString() => string.Format(CultureInfo.InvariantCulture, "X:{0} Y:{1}", X, Y);
    }

    /// <summary>A rotation: Lua's <c>quat</c>.</summary>
    public struct Quaternion : IEquatable<Quaternion>
    {
        public float X, Y, Z, W;
        public Quaternion(float x, float y, float z, float w) { X = x; Y = y; Z = z; W = w; }
        public static Quaternion Identity => new(0, 0, 0, 1);
        public static bool operator ==(Quaternion a, Quaternion b) => a.Equals(b);
        public static bool operator !=(Quaternion a, Quaternion b) => !a.Equals(b);
        public bool Equals(Quaternion o) => X == o.X && Y == o.Y && Z == o.Z && W == o.W;
        public override bool Equals(object? o) => o is Quaternion v && Equals(v);
        public override int GetHashCode() => HashCode.Combine(X, Y, Z, W);
        public override string ToString() => string.Format(CultureInfo.InvariantCulture, "X:{0} Y:{1} Z:{2} W:{3}", X, Y, Z, W);
    }

    public struct Vector4 : IEquatable<Vector4>
    {
        public float X, Y, Z, W;
        public Vector4(float x, float y, float z, float w) { X = x; Y = y; Z = z; W = w; }
        public static bool operator ==(Vector4 a, Vector4 b) => a.Equals(b);
        public static bool operator !=(Vector4 a, Vector4 b) => !a.Equals(b);
        public bool Equals(Vector4 o) => X == o.X && Y == o.Y && Z == o.Z && W == o.W;
        public override bool Equals(object? o) => o is Vector4 v && Equals(v);
        public override int GetHashCode() => HashCode.Combine(X, Y, Z, W);
        public override string ToString() => string.Format(CultureInfo.InvariantCulture, "X:{0} Y:{1} Z:{2} W:{3}", X, Y, Z, W);
    }
}
