// SixM: the per-resource .NET process. The server starts it with pipes for standard input and output
// and talks to it in crates/sixm-dotnet/src/wire.rs's frames; see SixM.Core/Host/Runtime.cs.
namespace SixM.DotNetHost
{
    internal static class Program
    {
        private static int Main() => CitizenFX.Core.Host.Runtime.Run();
    }
}
