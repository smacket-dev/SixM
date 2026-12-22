using System;
using System.Globalization;
using CitizenFX.Core.Host;

namespace CitizenFX.Core
{
    /// <summary>Writes to the server's log under the resource's name.</summary>
    public static class Debug
    {
        public static void WriteLine(string message) => Runtime.Log(message, false);
        public static void WriteLine(object? message) => Runtime.Log(message?.ToString() ?? "", false);
        public static void WriteLine(string format, params object?[] args) => Runtime.Log(string.Format(CultureInfo.InvariantCulture, format, args), false);
        public static void Write(string message) => Runtime.Log(message, false);
        /// <summary>SixM: logged as a script error.</summary>
        public static void WriteError(string message) => Runtime.Log(message, true);
    }
}
