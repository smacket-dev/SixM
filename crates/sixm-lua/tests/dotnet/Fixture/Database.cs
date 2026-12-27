using System;
using System.Collections.Generic;
using CitizenFX.Core;

namespace Fixture
{
    /// <summary>For crates/sixm-lua/tests/database.rs.</summary>
    public class Database : BaseScript
    {
        [Command("cs_db")]
        private async void Run()
        {
            await MySQL.Ready();
            var id = await MySQL.InsertAsync("INSERT INTO cs (name, money) VALUES (?, ?)", "Kim' OR 1=1", 500);
            var row = await MySQL.SingleAsync("SELECT * FROM cs WHERE id = @id", new Dictionary<string, object> { ["id"] = id });
            Debug.WriteLine($"cs row {row["name"]} {row["money"]}");
            Debug.WriteLine($"cs update {await MySQL.UpdateAsync("UPDATE cs SET money = money - ? WHERE id = ?", 100, id)}");
            Debug.WriteLine($"cs scalar {await MySQL.ScalarAsync<long>("SELECT money FROM cs WHERE id = ?", id)} {await MySQL.ScalarAsync<string>("SELECT name FROM cs WHERE id = 0") == null}");
            var rows = await MySQL.QueryAsync("SELECT id FROM cs");
            Debug.WriteLine($"cs rows {rows.Count} {rows[0].id == id}");
            var ok = await MySQL.TransactionAsync(("INSERT INTO cs (name, money) VALUES (?, 1)", new object[] { "a" }), ("INSERT INTO nowhere VALUES (1)", new object[0]));
            Debug.WriteLine($"cs transaction {ok} {await MySQL.ScalarAsync<int>("SELECT COUNT(*) FROM cs")}");
            Debug.WriteLine($"cs null {await MySQL.ScalarAsync<bool>("SELECT ? IS NULL AND 1", null)}");
            try { await MySQL.QueryAsync("SELEC 1"); } catch (SixMException e) { Debug.WriteLine($"cs caught {e.Message.Contains("SQL syntax")}"); }
        }
    }
}
