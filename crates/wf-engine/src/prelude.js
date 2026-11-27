const {agent, workflow, parallel, pipeline, race, repo, worktree, phase, log, args, budget, __wfEncode} = (() => {
const __invoke = globalThis.__wfAgent;
const __session = globalThis.__wfSession;
delete globalThis.__wfSession;
const __spent = globalThis.__wfSpent;
const __usage = globalThis.__wfUsage;
const __phase = globalThis.__wfPhase;
const __log = globalThis.__wfLog;
const __limit = globalThis.__wfLimit;
const __child = globalThis.__wfChild;
const __repository = globalThis.__wfRepo;
delete globalThis.__wfRepo;
const __createScope = globalThis.__wfRaceCreate;
const __cancelScope = globalThis.__wfRaceCancel;
const __drainScope = globalThis.__wfRaceDrain;
delete globalThis.__wfRaceCreate;
delete globalThis.__wfRaceCancel;
delete globalThis.__wfRaceDrain;
const __stringify = JSON.stringify;
const __parse = JSON.parse;
const __construct = Reflect.construct;
const __isArray = Array.isArray;
const __isFinite = Number.isFinite;
const __max = Math.max;
const __min = Math.min;
const __isInteger = Number.isInteger;
const __string = String;
const __TypeError = TypeError;
const __RangeError = RangeError;
const __Error = Error;
const __define = Object.defineProperty;
const __all = Promise.all.bind(Promise);
const __any = Promise.any.bind(Promise);
const __freeze = Object.freeze;
let __scope = 0;
const __Array = Array;
const args = __parse(globalThis.__wfArgs);
const __total = __parse(globalThis.__wfBudget);
const __maxItems = globalThis.__wfMaxItems;
const __maxConcurrent = globalThis.__wfMaxConcurrent;
delete globalThis.__wfMaxConcurrent;
delete globalThis.__wfMaxItems;
delete globalThis.__wfAgent;
delete globalThis.__wfSpent;
delete globalThis.__wfUsage;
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
const __runWorkflow = async (reference, args, scope) => {
  if (typeof reference !== 'string' && (reference === null || typeof reference !== 'object' || __isArray(reference))) {
    throw new __TypeError('workflow requires a name or {scriptPath}');
  }
  return __parse(await __child(__json(reference, 'workflow reference'), __json(args, 'workflow args'), scope));
};
const workflow = (reference, args) => __runWorkflow(reference, args, __scope);
const __repoCall = async (op, opts, positional = {}) => {
  if (opts === null || typeof opts !== 'object' || __isArray(opts)) {
    throw new __TypeError('repository options must be an object');
  }
  return __parse(await __repository(__json({...opts, ...positional, op}, 'repository options')));
};
const repo = __freeze({
  glob: (pattern, opts = {}) => __repoCall('glob', opts, {pattern}),
  listFiles: (opts = {}) => __repoCall('listFiles', opts),
  read: (path, opts = {}) => __repoCall('read', opts, {path}),
  gitStatus: () => __repoCall('gitStatus', {}),
  gitDiff: (target = null, opts = {}) => __repoCall('gitDiff', opts, {target}),
  gitLog: (opts = {}) => __repoCall('gitLog', opts),
});
const worktree = __freeze({
  diff: (tree, opts = {}) => {
    if (tree === null || typeof tree !== 'object' || typeof tree.path !== 'string') {
      throw new __TypeError('worktree.diff requires a returned worktree object');
    }
    return __repoCall('worktreeDiff', opts, {path: tree.path});
  },
});
const budget = Object.freeze({
  total: __total,
  spent: () => __spent(),
  usage: () => __freeze(__parse(__usage())),
  remaining: () => __total === null ? null : __max(0, __total - __spent()),
});
const __runAgent = async (prompt, opts, structured, scope) => {
  if (typeof prompt !== 'string') throw new __TypeError('agent prompt must be a string');
  if (opts === null || typeof opts !== 'object' || __isArray(opts)) throw new __TypeError('agent options must be an object');
  return __parse(await __invoke(__json({...opts, prompt}, 'agent options'), structured, scope));
};
const __openSession = async (opts, group) => {
  if (opts === null || typeof opts !== 'object' || __isArray(opts)) throw new __TypeError('agent options must be an object');
  const id = __parse(await __session(0, group, __json({...opts, prompt: ''}, 'agent session options')));
  return __freeze({
    send: async (prompt, turn = {}) => {
      if (typeof prompt !== 'string') throw new __TypeError('agent prompt must be a string');
      if (turn === null || typeof turn !== 'object' || __isArray(turn)) throw new __TypeError('turn options must be an object');
      return __parse(await __session(id, group, __json({...turn, prompt}, 'agent session turn')));
    },
    close: async () => __parse(await __session(id, group, 'null')),
  });
};
const agent = (prompt, opts = {}) => __runAgent(prompt, opts, false, __scope);
__define(agent, 'try', { value: (prompt, opts = {}) => __runAgent(prompt, opts, true, __scope) });
__define(agent, 'session', { value: (opts = {}) => __openSession(opts, __scope) });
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
const __localLimit = (size, opts) => {
  if (opts === null || typeof opts !== 'object' || __isArray(opts)) {
    throw new __TypeError('expected concurrency options');
  }
  if (opts.concurrency === undefined) return size;
  if (!__isInteger(opts.concurrency) || opts.concurrency < 1) {
    throw new __RangeError('concurrency must be a positive integer');
  }
  return __min(size, opts.concurrency, __maxConcurrent);
};
const __forEach = async (items, opts, apply) => {
  __listLimit(items);
  const size = items.length;
  const results = new __Array(size);
  const workers = new __Array(__localLimit(size, opts));
  let next = 0;
  async function worker() {
    while (next < size) {
      const index = next++;
      results[index] = await apply(items[index], index);
    }
  }
  for (let index = 0; index < workers.length; index++) workers[index] = worker();
  await __all(workers);
  return results;
};
const parallel = (thunks, opts = {}) => __forEach(thunks, opts, async thunk => {
  try { return await thunk(); }
  catch { return null; }
});
__define(parallel, 'settled', { value: (thunks, opts = {}) => __forEach(thunks, opts, async thunk => {
  try { return {ok: true, value: await thunk()}; }
  catch (error) { return {ok: false, error: __string(error)}; }
}) });
const pipeline = (items, ...stages) => {
  const last = stages[stages.length - 1];
  const hasOptions = stages.length > 0 && last !== null && typeof last === 'object' && !__isArray(last);
  const opts = hasOptions ? last : {};
  const length = stages.length - (hasOptions ? 1 : 0);
  const onError = opts.onError;
  if (onError !== undefined && typeof onError !== 'function') {
    throw new __TypeError('pipeline onError must be a function');
  }
  return __forEach(items, opts, async (item, index) => {
    let prev = item;
    for (let stageIndex = 0; stageIndex < length; stageIndex++) {
      try { prev = await stages[stageIndex](prev, item, index); }
      catch (error) {
        if (onError === undefined) return null;
        try { prev = await onError(error, item, stageIndex); }
        catch { return null; }
      }
    }
    return prev;
  });
};
const race = async thunks => {
  __listLimit(thunks);
  if (thunks.length === 0) throw new __RangeError('race requires at least one branch');
  const groups = new __Array(thunks.length);
  const branches = new __Array(thunks.length);
  const parent = __scope;
  try {
    for (let index = 0; index < thunks.length; index++) {
      const group = __createScope(parent);
      groups[index] = group;
      const scopedAgent = (prompt, opts = {}) => __runAgent(prompt, opts, false, group);
      __define(scopedAgent, 'try', { value: (prompt, opts = {}) => __runAgent(prompt, opts, true, group) });
      __define(scopedAgent, 'session', { value: (opts = {}) => __openSession(opts, group) });
      __scope = group;
      try {
        const thunk = thunks[index];
        const scopedWorkflow = (reference, args) => __runWorkflow(reference, args, group);
        branches[index] = (async () => await thunk(__freeze({agent: scopedAgent, workflow: scopedWorkflow})))();
      } finally {
        __scope = parent;
      }
    }
    return await __any(branches);
  } finally {
    const drains = [];
    for (let index = 0; index < groups.length; index++) {
      const group = groups[index];
      if (group !== undefined) __cancelScope(group);
    }
    for (let index = 0; index < groups.length; index++) {
      const group = groups[index];
      if (group !== undefined) drains[drains.length] = __drainScope(group);
    }
    await __all(drains);
  }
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
return {agent, workflow, parallel, pipeline, race, repo, worktree, phase, log, args, budget, __wfEncode};
})();
