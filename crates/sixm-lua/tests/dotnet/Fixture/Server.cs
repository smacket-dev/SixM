using System;
using System.Collections.Generic;
using System.Threading.Tasks;
using CitizenFX.Core;
using CitizenFX.Core.Native;

namespace Fixture
{
    public class Server : BaseScript
    {
        private int _hits;
        private int _ticks;

        public Server()
        {
            Debug.WriteLine($"starting {API.GetCurrentResourceName()} {API.GetConvar("greeting", "hello")} {API.GetConvarInt("rounds", 1) + 1}");
            EventHandlers["race:finish"] += new Action<string, double>((name, time) =>
            {
                _hits++;
                Debug.WriteLine($"finish {name} {time}");
            });
            EventHandlers["race:join"] += new Action<Player, string>(([FromSource] player, car) => Debug.WriteLine($"join from {player.Handle} {car}"));
            Exports.Add("add", new Func<int, int, object>((a, b) => new { sum = a + b, list = new[] { a, b }, nested = new Dictionary<string, object> { ["ok"] = true } }));
            Exports.Add("hits", new Func<int>(() => _hits));
            API.RegisterCommand("convars", new Action<int, List<object>, string>((src, args, raw) =>
            {
                var cookie = 0;
                cookie = API.AddConvarChangeListener("cs:*", new Action<string, object>((name, reserved) =>
                {
                    Debug.WriteLine($"changed {name} {API.GetConvar(name, "gone")} {reserved == null}");
                    API.RemoveConvarChangeListener(cookie);
                }));
                API.SetConvar("cs:grip", "0.5");
                API.SetConvarReplicated("cs:night", "true");
                API.SetConvarServerInfo("cs:tags", "drift");
                Debug.WriteLine($"convars {API.GetConvarFloat("cs:grip", 1f)} {API.GetConvarBool("cs:night", false)} {API.GetConvarBool("cs:none", true)} {API.GetConvar("cs:tags", "")}");
            }), false);
            API.RegisterCommand("laps", new Action<int, List<object>, string>((src, args, raw) =>
            {
                Debug.WriteLine($"laps by {src} {args.Count} {args[0]} {raw}");
                TriggerEvent("race:finish", "cmd", 1);
            }), false);
            var gone = API.RegisterCommand("gone", new Action<int, List<object>, string>((src, args, raw) => { }), false);
            API.RegisterCommand("ungone", new Action<int, List<object>, string>((src, args, raw) => API.UnregisterCommand(gone)), false);
            GlobalState["mode"] = "race";
            GlobalState.Set("secret", 42, false);
            Debug.WriteLine($"mode {GlobalState["mode"]} {GlobalState["secret"]}");
            _ = Later();
        }

        private async Task Later()
        {
            await Delay(100);
            Debug.WriteLine($"after delay {API.GetGameTimer()}");
        }

        [Tick]
        private Task OnTick()
        {
            _ticks++;
            if (_ticks <= 2) Debug.WriteLine($"tick {_ticks} {API.GetGameTimer()}");
            return Task.CompletedTask;
        }

        [EventHandler("onResourceStart")]
        private void OnStart(string name)
        {
            if (name == API.GetCurrentResourceName()) Debug.WriteLine("started myself");
        }

        [EventHandler("cs:call_lua")]
        private void CallLua()
        {
            dynamic r = Exports["user_lua"].lua_mul(6, 7);
            Debug.WriteLine($"product {r}");
            dynamic t = Exports["user_lua"]["lua_table"]();
            Debug.WriteLine($"table {t.name} {t.list.Count} {t.list[2]}");
        }

        [EventHandler("cs:local", Net = false)]
        private void LocalOnly([FromSource] string src) => Debug.WriteLine($"local only '{src}'");

        [Export("echo")]
        private object Echo(object v) => v;

        [EventHandler("playerConnecting")]
        private async void OnConnecting([FromSource] Player player, string name, dynamic setKickReason, dynamic deferrals)
        {
            Debug.WriteLine($"connecting {name} as {player.Handle}");
            if (name == "Banned") { setKickReason("banned here"); API.CancelEvent(); return; }
            deferrals.defer();
            await Delay(50);
            deferrals.update("checking " + name);
            if (name.StartsWith("Card"))
            {
                var card = new { type = "AdaptiveCard", body = new object[] { new { type = "Input.Text", id = "code", label = "Code" } } };
                var asked = 0;
                Action<dynamic, string> answered = null;
                answered = (data, raw) =>
                {
                    Debug.WriteLine($"card {data.code} {raw}");
                    if (data.code == "boom") throw new Exception("card broke");
                    if (data.code != "42" && ++asked < 3) deferrals.presentCard("{\"type\":\"AdaptiveCard\",\"title\":\"Again\"}", answered);
                    else deferrals.done();
                };
                deferrals.presentCard(card, answered);
                return;
            }
            if (name == "Bad") { deferrals.done("not on the list"); return; }
            deferrals.handover(new { rank = "gold" });
            deferrals.done();
        }

        [Command("slow")]
        private void Slow() { System.Threading.Thread.Sleep(1000); Debug.WriteLine("slow done"); }

        [Command("spin")]
        private void Spin(int src, List<object> args, string raw) { while (true) { } }

        private static readonly List<byte[]> Hoard = new();

        [Command("hog")]
        private void Hog() { while (true) Hoard.Add(new byte[1 << 20]); }

        private sealed class Node { public Node? Next; public byte[] Data = new byte[64]; }
        private static Node? _graph;

        [Command("graph")]
        private void Graph() { for (int i = 0; i < 40000; i++) _graph = new Node { Next = _graph }; }

        [Command("garbage")]
        private void Garbage() { for (int i = 0; i < 30; i++) _ = new byte[1 << 20]; }

        private static bool _greedyTick;

        [Command("greedytick")]
        private void GreedyTick() { _greedyTick = true; }

        [Tick]
        private Task Greedy()
        {
            if (_greedyTick) { var all = new List<byte[]>(); while (true) all.Add(new byte[1 << 20]); }
            return Task.CompletedTask;
        }

        [Command("free")]
        private void Free() { Hoard.Clear(); GC.Collect(); Debug.WriteLine("freed"); }

        [Command("boom")]
        private void Boom() => throw new InvalidOperationException("kaboom");

        [Command("console")]
        private void ConsoleOut() => Console.WriteLine("via console");

        [Command("pickup")]
        private void Pickup()
        {
            var p = API.CreatePickup("PICKUP_WEAPON_PISTOL", 1.0f, 2.0f, 3.0f, 0, 12, false, 0);
            API.SetPickupRegenerationTime(p, 1000);
            var there = API.DoesPickupExist(p) && !API.HasPickupBeenCollected(p) && API.SetPickupReward(p, "ammo", 5);
            API.RemovePickup(p);
            Debug.WriteLine($"pickup {there} {API.DoesPickupExist(p)}");
        }

        [Command("jail")]
        private void Jail()
        {
            var ped = API.GetPlayerPed(3);
            API.SetEntityCoords(ped, 1.0f, 2.0f, 3.0f);
            API.SetEntityHeading(ped, 90.0f);
            API.FreezeEntityPosition(ped, true);
            API.SetEntityVelocity(ped, 0, 0, 5.5f);
            API.SetPlayerModel(3, 1234);
            API.SetPlayerControl(3, false, 0);
            API.TaskLeaveVehicle(ped, 0, 0);
            Debug.WriteLine($"jail {API.IsEntityPositionFrozen(ped)} {API.GetVehiclePedIsIn(ped, false)} {API.GetEntityModel(ped)}");
        }

        public delegate double Pricing(string item, int count);

        [Command("values")]
        private void Values()
        {
            dynamic r = Exports["user_lua"].spot();
            Vector3 at = r.at;
            Debug.WriteLine($"vector {at} {at == new Vector3(1.5f, 2, 3)} {r.turn is Quaternion} {r.turn.W} {r.list[0] is Vector2}");
            Debug.WriteLine($"lua sees {Exports["user_lua"].kind(at)} {Exports["user_lua"].kind(new Vector4(1, 2, 3, 4))} {Exports["user_lua"].kind(new Quaternion(0, 0, 0, 1))}");
            GlobalState["shop"] = new { name = "Ammo", at, items = new[] { "a", "b" } };
            var shop = GlobalState["shop"];
            Debug.WriteLine($"state {shop.name} {shop.at.X} {shop.items.Count}");
            try { GlobalState["bad"] = new { f = new Action(() => { }) }; } catch (SixMException e) { Debug.WriteLine(e.Message.Split('\n')[0]); }
        }

        [Command("callbacks")]
        private void Callbacks()
        {
            dynamic? core = null;
            TriggerEvent("core:getObject", new Action<dynamic>(o => core = o));
            Debug.WriteLine($"core {core!.money} {core.add(5)} {Exports["user_lua"].getObject().add(1)}");
            Func<int, int> twice = x => x * 2;
            Debug.WriteLine($"same {ReferenceEquals(Exports["user_lua"].same(twice), twice)}");
            Exports["user_lua"].later(new Action<string, Vector2>((what, v) => Debug.WriteLine($"later {what} {v.Y}")));
            var add = Exports["user_lua"].same(core.add);
            Debug.WriteLine($"passed on {Exports["user_lua"].isAdd(add)}");
            var waits = Exports["user_lua"].call(new Func<int, Task<int>>(async n => { await Delay(20); Debug.WriteLine($"waited {n}"); return n; }));
            Debug.WriteLine($"waits {waits is Task<object>}");
            Say(waits);
            async void Say(Task<object> t) => Debug.WriteLine($"answered {await t}");
            Fails(Exports["user_lua"].call(new Func<int, Task<int>>(async n => { await Delay(20); throw new Exception("no ink"); })));
            async void Fails(Task<object> t) { try { await t; } catch (SixMException e) { Debug.WriteLine($"caught {e.Message.Contains("no ink")}"); } }
        }

        [Export("price")]
        private double Price(Pricing p, Func<int, int> twice, CallbackDelegate any) => p("ammo", twice(3)) + (int)any(1, "x")!;

        [Export("maker")]
        private Func<int, int> Maker(int n) => m => n * m;

        private static CallbackDelegate? _kept;

        [Export("keep")]
        private void Keep(CallbackDelegate cb) => _kept = cb;

        [Export("use")]
        private object? Use(CallbackDelegate cb) => cb();

        [Command("many")]
        private void Many()
        {
            for (int i = 0; i < 1000; i++)
            {
                int n = i;
                if ((int)Exports["user_lua"].call(new Func<int, int>(_ => n)) != n) throw new Exception("wrong function");
            }
        }

        private string StillHere() => "still here";

        [Command("again")]
        private void Again()
        {
            for (int i = 0; i < 5000; i++) Exports["user_lua"].stash(new Func<string>(StillHere));
            Debug.WriteLine($"again {Exports["user_lua"].stashed()}");
        }

        [Command("kept")]
        private void Kept() => Debug.WriteLine($"kept {_kept!()}");

        [Command("latent")]
        private void Latent()
        {
            var id = TriggerLatentClientEvent("race:replay", 9000, new string('x', 2_000_000));
            var p = API.SixM.GetLatentEventProgress(id);
            Debug.WriteLine($"latent {id} {p.sent} {p.total} {API.SixM.CancelLatentEvent(id)} {API.SixM.GetLatentEventProgress(id) == null}");
        }

        [Command("async")]
        private async void AsyncCommand()
        {
            await Delay(10);
            Debug.WriteLine("async done");
            throw new Exception("late failure");
        }
    }
}
