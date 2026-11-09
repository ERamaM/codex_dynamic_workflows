const {agent, workflow, parallel, pipeline, phase, log, args, budget} = (() => {
const __invoke = globalThis.__wfAgent;
const __spent = globalThis.__wfSpent;
const __phase = globalThis.__wfPhase;
const __log = globalThis.__wfLog;
const __limit = globalThis.__wfLimit;
const __child = globalThis.__wfChild;
const args = JSON.parse(globalThis.__wfArgs);
const __total = JSON.parse(globalThis.__wfBudget);
const __maxItems = globalThis.__wfMaxItems;
delete globalThis.__wfMaxItems;
delete globalThis.__wfAgent;
delete globalThis.__wfSpent;
delete globalThis.__wfPhase;
delete globalThis.__wfLog;
delete globalThis.__wfLimit;
delete globalThis.__wfChild;
delete globalThis.__wfArgs;
delete globalThis.__wfBudget;

const __stringify = JSON.stringify;
const __parse = JSON.parse;
const __json = value => __stringify(value === undefined ? null : value, (_key, v) => {
  if (['function','symbol','bigint'].includes(typeof v) || (typeof v === 'number' && !Number.isFinite(v))) throw new TypeError('workflow args must be JSON');
  return v;
});
const workflow = async (reference, args) => __parse(await __child(__stringify(reference), __json(args)));
const budget = Object.freeze({
  total: __total,
  spent: () => __spent(),
  remaining: () => __total === null ? null : Math.max(0, __total - __spent()),
});
const agent = async (prompt, opts = {}) => {
  if (typeof prompt !== 'string') throw new TypeError('agent prompt must be a string');
  if (opts === null || typeof opts !== 'object' || Array.isArray(opts)) throw new TypeError('agent options must be an object');
  return __parse(await __invoke(__stringify({...opts, prompt})));
};
const phase = title => __phase(String(title));
const log = message => __log(String(message));
const __listLimit = items => {
  if (!Array.isArray(items)) throw new TypeError('expected an array');
  if (items.length > __maxItems) {
    const message = `list exceeds ${__maxItems} items`;
    __limit(message);
    throw new RangeError(message);
  }
};
const parallel = async thunks => {
  __listLimit(thunks);
  return Promise.all(thunks.map(async thunk => { try { return await thunk(); } catch { return null; } }));
};
const pipeline = async (items, ...stages) => {
  __listLimit(items);
  return Promise.all(items.map(async (item, index) => {
    let prev = item;
    try { for (const stage of stages) { prev = await stage(prev, item, index); } }
    catch { return null; }
    return prev;
  }));
};
const __nondeterministic = () => { throw new Error('nondeterministic clock/random operation is unavailable'); };
Object.defineProperty(Math, 'random', { value: __nondeterministic, writable: false, configurable: false });
Object.defineProperty(Date, 'now', { value: __nondeterministic, writable: false, configurable: false });
const __OriginalDate = Date;
const __SafeDate = new Proxy(__OriginalDate, {
  apply: __nondeterministic,
  construct(target, values) {
    if (values.length === 0) return __nondeterministic();
    return Reflect.construct(target, values, target);
  },
});
Object.defineProperty(__OriginalDate.prototype, 'constructor', { value: __SafeDate, writable: false, configurable: false });
Object.defineProperty(globalThis, 'Date', { value: __SafeDate, writable: false, configurable: false });
return {agent, workflow, parallel, pipeline, phase, log, args, budget};
})();
