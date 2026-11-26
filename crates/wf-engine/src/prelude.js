const {agent, workflow, parallel, pipeline, phase, log, args, budget, __wfEncode} = (() => {
const __invoke = globalThis.__wfAgent;
const __spent = globalThis.__wfSpent;
const __phase = globalThis.__wfPhase;
const __log = globalThis.__wfLog;
const __limit = globalThis.__wfLimit;
const __child = globalThis.__wfChild;
const __stringify = JSON.stringify;
const __parse = JSON.parse;
const __construct = Reflect.construct;
const __isArray = Array.isArray;
const __isFinite = Number.isFinite;
const __max = Math.max;
const __string = String;
const __TypeError = TypeError;
const __RangeError = RangeError;
const __Error = Error;
const __define = Object.defineProperty;
const __all = Promise.all.bind(Promise);
const __map = Function.call.bind(Array.prototype.map);
const args = __parse(globalThis.__wfArgs);
const __total = __parse(globalThis.__wfBudget);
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

const __json = (value, context) => __stringify(value === undefined ? null : value, (_key, v) => {
  const type = typeof v;
  if (type === 'function' || type === 'symbol' || type === 'bigint' || (type === 'number' && !__isFinite(v))) {
    throw new __TypeError(`${context} must be JSON`);
  }
  return v;
});
const __wfEncode = value => __json(value, 'workflow result');
const workflow = async (reference, args) => {
  if (typeof reference !== 'string' && (reference === null || typeof reference !== 'object' || __isArray(reference))) {
    throw new __TypeError('workflow requires a name or {scriptPath}');
  }
  return __parse(await __child(__json(reference, 'workflow reference'), __json(args, 'workflow args')));
};
const budget = Object.freeze({
  total: __total,
  spent: () => __spent(),
  remaining: () => __total === null ? null : __max(0, __total - __spent()),
});
const agent = async (prompt, opts = {}) => {
  if (typeof prompt !== 'string') throw new __TypeError('agent prompt must be a string');
  if (opts === null || typeof opts !== 'object' || __isArray(opts)) throw new __TypeError('agent options must be an object');
  return __parse(await __invoke(__stringify({...opts, prompt})));
};
const phase = title => __phase(__string(title));
const log = message => __log(__string(message));
const __listLimit = items => {
  if (!__isArray(items)) throw new __TypeError('expected an array');
  if (items.length > __maxItems) {
    const message = `list exceeds ${__maxItems} items`;
    __limit(message);
    throw new __RangeError(message);
  }
};
const parallel = async thunks => {
  __listLimit(thunks);
  return __all(__map(thunks, async thunk => { try { return await thunk(); } catch { return null; } }));
};
const pipeline = async (items, ...stages) => {
  __listLimit(items);
  return __all(__map(items, async (item, index) => {
    let prev = item;
    try { for (const stage of stages) { prev = await stage(prev, item, index); } }
    catch { return null; }
    return prev;
  }));
};
const __nondeterministic = () => { throw new __Error('nondeterministic clock/random operation is unavailable'); };
__define(Math, 'random', { value: __nondeterministic, writable: false, configurable: false });
__define(Date, 'now', { value: __nondeterministic, writable: false, configurable: false });
const __OriginalDate = Date;
const __SafeDate = new Proxy(__OriginalDate, {
  apply: __nondeterministic,
  construct(target, values) {
    if (values.length === 0) return __nondeterministic();
    return __construct(target, values, target);
  },
});
__define(__OriginalDate.prototype, 'constructor', { value: __SafeDate, writable: false, configurable: false });
__define(globalThis, 'Date', { value: __SafeDate, writable: false, configurable: false });
return {agent, workflow, parallel, pipeline, phase, log, args, budget, __wfEncode};
})();
