using System;
using System.Collections.Generic;
using CitizenFX.Core;
using CitizenFX.Core.Native;

namespace City
{
    /// <summary>The bank, shop, garage and job servers in C#, for the same clients as the Lua and JavaScript ones.</summary>
    public class CityServer : BaseScript
    {
        private static readonly Vector3 Shop = new Vector3(100f, 200f, 5f);
        private static readonly Vector4 Garage = new Vector4(150f, 200f, 5f, 90f);
        private static readonly Dictionary<string, int> Prices = new Dictionary<string, int> { ["water"] = 5, ["bread"] = 8 };
        private static readonly List<Stop> Stops = new List<Stop>
        {
            new Stop { id = 1, label = "Docks", pos = new Vector3(300f, 200f, 5f), pay = 40 },
            new Stop { id = 2, label = "Airport", pos = new Vector3(400f, 210f, 5f), pay = 60 },
        };

        private readonly Dictionary<int, int> _money = new Dictionary<int, int>();

        private class Stop
        {
            public int id;
            public string label = "";
            public Vector3 pos;
            public int pay;
        }

        public CityServer()
        {
            EventHandlers["playerJoining"] += new Action<Player>(OnJoining);
            EventHandlers["core:callback"] += new Action<Player, string, int, int, dynamic, Vector3>(OnCallback);
            EventHandlers["job:begin"] += new Action<int>(id => new Player(id).State["job"] = Stops[0]);
            EventHandlers["bank:getAccount"] += new Action<int, CallbackDelegate>((src, cb) => cb(new
            {
                money = Money(src),
                add = new Action<int>(amount => _money[src] = Money(src) + amount),
                remove = new Action<int>(amount => _money[src] = Money(src) - amount),
            }));
            Exports.Add("addMoney", new Action<int, int, CallbackDelegate>((src, amount, cb) => cb(_money[src] = Money(src) + amount)));
            GlobalState["jobStops"] = Stops;
        }

        private int Money(int src) => _money.TryGetValue(src, out var m) ? m : 100;

        private void OnJoining([FromSource] Player player)
            => player.State.Set("garage", new { AB12 = new { model = "buffalo", plate = "AB12", stored = true } }, true);

        private void OnCallback([FromSource] Player player, string name, int id, int index, dynamic order, Vector3 coords)
        {
            if (name != "shop:buy") return;
            var reply = new Action<bool, int, object?>((ok, money, inventory) => player.TriggerEvent("core:callback", id, ok, money, inventory));
            Vector3 at = API.GetEntityCoords(player.Character);
            if (index != 1 || Vector3.Distance(at, Shop) > 5f || Vector3.Distance(coords, Shop) > 5f) { reply(false, 0, null); return; }
            int src = int.Parse(player.Handle);
            int price = Prices[(string)order.item] * (int)order.count;
            TriggerEvent("bank:getAccount", src, new Action<dynamic>(account =>
            {
                if (account.money < price) { reply(false, (int)account.money, new { }); return; }
                account.remove(price);
                IDictionary<string, object> inventory = player.State["inventory"] ?? new System.Dynamic.ExpandoObject();
                inventory[order.item] = (inventory.TryGetValue((string)order.item, out object? have) ? (int)have! : 0) + (int)order.count;
                inventory["at"] = coords;
                player.State.Set("inventory", inventory, true);
                reply(true, Money(src), inventory);
            }));
        }

        private dynamic? SetStored(Player player, string plate, bool stored)
        {
            IDictionary<string, object>? cars = player.State["garage"];
            if (cars == null || !cars.TryGetValue(plate, out var found)) return null;
            dynamic car = found;
            if (car.stored == stored) return null;
            car.stored = stored;
            player.State["garage"] = cars;
            return car;
        }

        [EventHandler("garage:take")]
        private void OnTake([FromSource] Player player, string plate)
        {
            var car = SetStored(player, plate, false);
            if (car != null) TriggerClientEvent(player, "garage:spawn", car, Garage);
        }

        [EventHandler("garage:store")]
        private void OnStore([FromSource] Player player, string plate) => SetStored(player, plate, true);

        [EventHandler("job:arrived")]
        private void OnArrived([FromSource] Player player, int id)
        {
            dynamic? stop = player.State["job"];
            if (stop == null || stop!.id != id) return;
            Vector3 at = API.GetEntityCoords(player.Character);
            if (Vector3.Distance(at, stop.pos) > 10f) return;
            int pay = stop.pay;
            Exports[API.GetCurrentResourceName()].addMoney(int.Parse(player.Handle), pay, new Action<int>(total => player.TriggerEvent("job:paid", pay, total)));
            player.State["job"] = id < Stops.Count ? Stops[id] : null;
        }
    }
}
