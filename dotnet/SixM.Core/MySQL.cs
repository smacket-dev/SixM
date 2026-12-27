using System;
using System.Collections;
using System.Collections.Generic;
using System.Linq;
using System.Threading.Tasks;
using CitizenFX.Core.Host;

namespace CitizenFX.Core
{
    /// <summary>SixM: the server's MySQL or MariaDB database, through the stock resource oxmysql, which must run
    /// (docs/sixm/database.md). Values go beside the SQL: <c>await MySQL.SingleAsync("SELECT * FROM users WHERE id = ?", id)</c>.
    /// One value that is an <c>IDictionary</c> gives <c>@name</c>s their values. A query that fails throws a
    /// <see cref="SixMException"/>.</summary>
    public static class MySQL
    {
        /// <summary>Every row, or what a change did (<c>affectedRows</c>, <c>insertId</c>).</summary>
        public static Task<dynamic?> QueryAsync(string sql, params object?[] values) => Ask("query", sql, Given(values));

        /// <summary>The first row, or null. A column that is NULL isn't in it.</summary>
        public static async Task<IDictionary<string, object?>?> SingleAsync(string sql, params object?[] values)
            => await Ask("single", sql, Given(values)) as IDictionary<string, object?>;

        /// <summary>The first column of the first row, or <typeparamref name="T"/>'s default if there is none.</summary>
        public static async Task<T?> ScalarAsync<T>(string sql, params object?[] values)
        {
            var v = await Ask("scalar", sql, Given(values));
            return v == null ? default : (T?)Calls.To(v, typeof(T));
        }

        /// <summary>The new row's number.</summary>
        public static async Task<long> InsertAsync(string sql, params object?[] values)
            => Convert.ToInt64(await Ask("insert", sql, Given(values)) ?? 0L);

        /// <summary>How many rows the change matched.</summary>
        public static async Task<long> UpdateAsync(string sql, params object?[] values)
            => Convert.ToInt64(await Ask("update", sql, Given(values)) ?? 0L);

        /// <summary>Runs one statement for each set of values.</summary>
        public static Task<dynamic?> PrepareAsync(string sql, IEnumerable<object?[]> sets) => Ask("prepare", sql, sets.ToList());

        /// <summary>Runs all of them or none. False, with the reason in the server's log, if one fails.</summary>
        public static async Task<bool> TransactionAsync(params (string Sql, object?[] Values)[] queries)
            => await Ask("transaction", queries.Select(q => new Dictionary<string, object?> { ["query"] = q.Sql, ["values"] = Given(q.Values) }).ToList(), null) is true;

        /// <summary>Done once the database answers.</summary>
        public static async Task Ready()
        {
            if (ExportDictionary.Call("oxmysql", "awaitConnection") is Task<object?> wait) await wait;
        }

        // C# passes a lone null as no array at all.
        private static object? Given(object?[]? values) => values == null ? new object?[] { null } : values.Length == 1 && values[0] is IDictionary names ? names : values;

        private static async Task<dynamic?> Ask(string kind, object sql, object? values)
        {
            var answer = ExportDictionary.Call("oxmysql", kind + "_async", sql, values);
            return answer is Task<object?> wait ? await wait : answer;
        }
    }
}
