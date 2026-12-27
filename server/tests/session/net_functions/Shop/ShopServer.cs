using System;
using System.Threading.Tasks;
using CitizenFX.Core;

namespace Shop
{
    /// <summary>The server of net_functions.rs in C#, for the same clients as the Lua and JavaScript ones.</summary>
    public class ShopServer : BaseScript
    {
        public ShopServer()
        {
            EventHandlers["shop:price"] += new Action<Player, string, CallbackDelegate>(OnPrice);
            EventHandlers["ask"] += new Action<int>(id =>
                TriggerClientEvent(new Player(id.ToString()), "where", new { reply = new Action<Player, int>(At) }));
            EventHandlers["fail"] += new Action<int>(id => TriggerClientEvent(new Player(id.ToString()), "hold", new Action<CallbackDelegate>(Take)));
        }

        private static async void Take(CallbackDelegate fails)
        {
            try { await (Task<object?>)fails()!; }
            catch (Exception e) { Debug.WriteLine($"failed: {e.Message}"); }
        }

        private async void OnPrice([FromSource] Player player, string item, CallbackDelegate cb)
        {
            await Delay(100);
            var answer = cb(item, 25, new Func<Player, int, Task<int>>(Buy));
            // Calling a function of the other side gives a Task of its answer.
            Debug.WriteLine($"callback gave {answer is Task<object>}");
            await (Task<object?>)answer!;
        }

        private static async Task<int> Buy([FromSource] Player player, int count)
        {
            Debug.WriteLine($"bought {count} by {player != null}");
            await Delay(50);
            return count * 25;
        }

        private static void At([FromSource] Player player, int x) => Debug.WriteLine($"at {x} from {player.Handle}");
    }
}
