using CitizenFX.Core.Host;

namespace CitizenFX.Core
{
    /// <summary>A state bag: <c>GlobalState["key"]</c>, <c>player.State["key"]</c>. Reads see the value this side
    /// holds; writes replicate unless <c>Set(key, value, false)</c> says otherwise. Values are null, booleans,
    /// numbers, strings, vectors, and lists, dictionaries and objects of those (up to 8 KiB each). A read gives a copy:
    /// write the whole value again to change part of it.</summary>
    public sealed class StateBag
    {
        private readonly string _bag;
        internal StateBag(string bag) { _bag = bag; }
        public dynamic? this[string key]
        {
            get => Runtime.Request1(Op.StateGet, _bag, key);
            set => Set(key, (object?)value, true);
        }
        public dynamic? Get(string key) => this[key];
        public void Set(string key, object? value, bool replicated) => Runtime.Request(Op.StateSet, new object?[] { _bag, key, value, replicated });
        public override string ToString() => _bag;
    }
}
