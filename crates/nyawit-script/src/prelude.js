// Nyawit API's JavaScript scripting surface: Bruno's `bru` / `req` / `res`
// / `test` / `expect` API, implemented here over the host bridge
// (`__nyawitSend`, `__nyawitSleep`). `__input` and `__effects` are set up
// by the host before this runs; effects are what the host applies when the
// script ends.
(function () {
  const input = globalThis.__input;
  const effects = globalThis.__effects;
  const push = (effect) => effects.push(effect);

  const pairsToObject = (pairs) => {
    const out = {};
    for (const [k, v] of pairs || []) out[k] = v;
    return out;
  };
  const envVars = pairsToObject(input.env);
  const collectionVars = pairsToObject(input.collectionVars);
  const folderVars = pairsToObject(input.folderVars);
  const requestVars = pairsToObject(input.requestVars);
  const runtimeVars = Object.assign({}, input.runtimeVars || {});

  const stringifyVar = (value) => {
    if (value === null || value === undefined) return String(value);
    if (typeof value === 'object') return JSON.stringify(value);
    return String(value);
  };
  const lookup = (table, name) =>
    Object.prototype.hasOwnProperty.call(table, name) ? table[name] : undefined;

  // {{variable}} interpolation, Bruno's precedence: runtime, request,
  // folder, environment, collection.
  const interpolate = (text) =>
    String(text).replace(/\{\{\s*([\w.$-]+)\s*\}\}/g, (whole, name) => {
      for (const table of [runtimeVars, requestVars, folderVars, envVars, collectionVars]) {
        const value = lookup(table, name);
        if (value !== undefined) return stringifyVar(value);
      }
      return whole;
    });

  const formatLog = (args) =>
    args
      .map((arg) => {
        if (typeof arg === 'string') return arg;
        if (arg === undefined) return 'undefined';
        try {
          const json = JSON.stringify(arg);
          return json === undefined ? String(arg) : json;
        } catch {
          return String(arg);
        }
      })
      .join(' ');
  const log = (...args) => push({ kind: 'log', text: formatLog(args) });
  globalThis.console = { log, info: log, warn: log, error: log, debug: log };

  const parseBody = (text) => {
    if (typeof text !== 'string' || text === '') return text;
    try {
      return JSON.parse(text);
    } catch {
      return text;
    }
  };

  // ── req ────────────────────────────────────────────────────────────────
  const reqHeaders = pairsToObject(input.requestHeaders);
  let reqUrl = input.url || '';
  let reqMethod = input.method || 'GET';
  let reqBody = parseBody(input.body || '');
  const headerKey = (name) =>
    Object.keys(reqHeaders).find((k) => k.toLowerCase() === String(name).toLowerCase());

  const req = {
    getUrl: () => reqUrl,
    setUrl: (url) => {
      reqUrl = String(url);
      push({ kind: 'setUrl', value: reqUrl });
    },
    getMethod: () => reqMethod,
    setMethod: (method) => {
      reqMethod = String(method).toUpperCase();
      push({ kind: 'setMethod', value: reqMethod });
    },
    getHeaders: () => Object.assign({}, reqHeaders),
    getHeader: (name) => {
      const key = headerKey(name);
      return key === undefined ? undefined : reqHeaders[key];
    },
    setHeader: (name, value) => {
      const key = headerKey(name);
      if (key !== undefined && key !== name) delete reqHeaders[key];
      reqHeaders[name] = String(value);
      push({ kind: 'setHeader', name: String(name), value: String(value) });
    },
    setHeaders: (headers) => {
      for (const [name, value] of Object.entries(headers || {})) req.setHeader(name, value);
    },
    deleteHeader: (name) => {
      const key = headerKey(name);
      if (key !== undefined) delete reqHeaders[key];
      push({ kind: 'deleteHeader', name: String(name) });
    },
    deleteHeaders: (names) => {
      for (const name of names || []) req.deleteHeader(name);
    },
    getBody: () => reqBody,
    setBody: (data) => {
      reqBody = data;
      push({
        kind: 'setBody',
        value: typeof data === 'string' ? data : JSON.stringify(data),
      });
    },
    getName: () => input.name || '',
    getHost: () => {
      try {
        return new URL(reqUrl).host;
      } catch {
        return '';
      }
    },
    getPath: () => {
      try {
        return new URL(reqUrl).pathname;
      } catch {
        return '';
      }
    },
    getQueryString: () => {
      try {
        return new URL(reqUrl).search.replace(/^\?/, '');
      } catch {
        return '';
      }
    },
  };
  Object.defineProperties(req, {
    url: { get: () => reqUrl, set: (v) => req.setUrl(v) },
    method: { get: () => reqMethod, set: (v) => req.setMethod(v) },
    headers: { get: () => Object.assign({}, reqHeaders) },
    body: { get: () => reqBody, set: (v) => req.setBody(v) },
  });

  // ── res ────────────────────────────────────────────────────────────────
  const response = input.response || null;
  const resHeaders = {};
  if (response) {
    for (const [k, v] of input.headers || []) resHeaders[k.toLowerCase()] = v;
  }
  let resBody = response ? parseBody(response.body) : null;
  const getPath = (obj, path) => {
    if (!path) return obj;
    const keys = String(path)
      .replace(/^\$\.?/, '')
      .split(/\.|\[|\]/)
      .filter((k) => k !== '')
      .map((k) => k.replace(/^['"]|['"]$/g, ''));
    let current = obj;
    for (const key of keys) {
      if (current === null || current === undefined) return undefined;
      current = current[key];
    }
    return current;
  };
  const res = function (path) {
    return getPath(resBody, path);
  };
  res.status = response ? response.status : null;
  res.statusText = response ? response.statusText : null;
  res.headers = response ? resHeaders : null;
  res.responseTime = response ? response.responseTimeMs : null;
  res.url = input.url || null;
  Object.defineProperty(res, 'body', {
    get: () => resBody,
    set: (v) => {
      resBody = v;
    },
  });
  res.getStatus = () => res.status;
  res.getStatusText = () => res.statusText;
  res.getHeaders = () => res.headers;
  res.getHeader = (name) => resHeaders[String(name).toLowerCase()];
  res.getBody = () => resBody;
  res.setBody = (data) => {
    resBody = data;
  };
  res.getResponseTime = () => res.responseTime;
  res.getUrl = () => res.url;

  // ── bru ────────────────────────────────────────────────────────────────
  const bru = {
    getEnvVar: (name) => lookup(envVars, name),
    hasEnvVar: (name) => lookup(envVars, name) !== undefined,
    setEnvVar: (name, value) => {
      envVars[name] = stringifyVar(value);
      push({ kind: 'setEnv', name: String(name), value: stringifyVar(value) });
    },
    deleteEnvVar: (name) => {
      delete envVars[name];
      push({ kind: 'deleteEnv', name: String(name) });
    },
    getAllEnvVars: () => Object.assign({}, envVars),
    getVar: (name) => lookup(runtimeVars, name),
    hasVar: (name) => lookup(runtimeVars, name) !== undefined,
    setVar: (name, value) => {
      runtimeVars[name] = value;
      push({ kind: 'setVar', name: String(name), value });
    },
    deleteVar: (name) => {
      delete runtimeVars[name];
      push({ kind: 'setVar', name: String(name), value: null, deleted: true });
    },
    getAllVars: () => Object.assign({}, runtimeVars),
    getCollectionVar: (name) => lookup(collectionVars, name),
    hasCollectionVar: (name) => lookup(collectionVars, name) !== undefined,
    setCollectionVar: (name, value) => {
      collectionVars[name] = stringifyVar(value);
      push({ kind: 'setCollectionVar', name: String(name), value: stringifyVar(value) });
    },
    deleteCollectionVar: (name) => {
      delete collectionVars[name];
      push({ kind: 'setCollectionVar', name: String(name), value: null, deleted: true });
    },
    getAllCollectionVars: () => Object.assign({}, collectionVars),
    getFolderVar: (name) => lookup(folderVars, name),
    getRequestVar: (name) => lookup(requestVars, name),
    getEnvName: () => input.envName || '',
    interpolate,
    sleep: (ms) => {
      globalThis.__nyawitSleep(Number(ms) || 0);
      return Promise.resolve();
    },
    sendRequest: (options, callback) => {
      const opts = typeof options === 'string' ? { url: options } : options || {};
      let result;
      try {
        result = JSON.parse(globalThis.__nyawitSend(JSON.stringify(opts)));
      } catch (e) {
        result = { error: String(e && e.message ? e.message : e) };
      }
      if (result.error) {
        const error = new Error(result.error);
        if (typeof callback === 'function') {
          callback(error, null);
          return Promise.resolve(null);
        }
        return Promise.reject(error);
      }
      const out = {
        status: result.status,
        statusText: result.statusText,
        headers: result.headers,
        data: parseBody(result.body),
      };
      if (typeof callback === 'function') callback(null, out);
      return Promise.resolve(out);
    },
    isSafeMode: () => true,
  };

  // ── test / expect ──────────────────────────────────────────────────────
  const pendingTests = [];
  globalThis.test = (name, fn) => {
    pendingTests.push(
      (async () => {
        try {
          if (typeof fn === 'function') await fn();
          else if (!fn) throw new Error('expected the condition to be true');
          push({ kind: 'test', name: String(name), passed: true, error: null });
        } catch (e) {
          push({
            kind: 'test',
            name: String(name),
            passed: false,
            error: String(e && e.message ? e.message : e),
          });
        }
      })()
    );
  };
  globalThis.__settleTests = () => Promise.allSettled(pendingTests);

  const show = (value) => {
    if (typeof value === 'string') return JSON.stringify(value);
    if (value === undefined) return 'undefined';
    try {
      const json = JSON.stringify(value);
      return json === undefined ? String(value) : json;
    } catch {
      return String(value);
    }
  };
  const deepEqual = (a, b) => {
    if (Object.is(a, b)) return true;
    if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false;
    if (Array.isArray(a) !== Array.isArray(b)) return false;
    const keysA = Object.keys(a);
    const keysB = Object.keys(b);
    if (keysA.length !== keysB.length) return false;
    return keysA.every(
      (k) => Object.prototype.hasOwnProperty.call(b, k) && deepEqual(a[k], b[k])
    );
  };
  const typeOf = (value) =>
    Array.isArray(value) ? 'array' : value === null ? 'null' : typeof value;

  class Assertion {
    constructor(actual, negate = false, deep = false) {
      this.actual = actual;
      this._negate = negate;
      this._deep = deep;
    }
    check(ok, message) {
      if (this._negate ? ok : !ok) {
        throw new Error((this._negate ? 'expected not ' : 'expected ') + message);
      }
      return this;
    }
    get not() {
      return new Assertion(this.actual, !this._negate, this._deep);
    }
    get deep() {
      return new Assertion(this.actual, this._negate, true);
    }
    equal(expected) {
      const ok = this._deep ? deepEqual(this.actual, expected) : Object.is(this.actual, expected);
      return this.check(ok, `${show(this.actual)} to equal ${show(expected)}`);
    }
    eql(expected) {
      return this.check(deepEqual(this.actual, expected), `${show(this.actual)} to deeply equal ${show(expected)}`);
    }
    above(n) {
      return this.check(this.actual > n, `${show(this.actual)} to be above ${show(n)}`);
    }
    below(n) {
      return this.check(this.actual < n, `${show(this.actual)} to be below ${show(n)}`);
    }
    least(n) {
      return this.check(this.actual >= n, `${show(this.actual)} to be at least ${show(n)}`);
    }
    most(n) {
      return this.check(this.actual <= n, `${show(this.actual)} to be at most ${show(n)}`);
    }
    within(low, high) {
      return this.check(
        this.actual >= low && this.actual <= high,
        `${show(this.actual)} to be within ${show(low)}..${show(high)}`
      );
    }
    closeTo(expected, delta) {
      return this.check(
        Math.abs(this.actual - expected) <= delta,
        `${show(this.actual)} to be close to ${show(expected)}`
      );
    }
    include(expected) {
      let ok;
      if (typeof this.actual === 'string' || Array.isArray(this.actual)) {
        ok = this.actual.includes(expected);
      } else if (this.actual && typeof this.actual === 'object') {
        ok = Object.entries(expected || {}).every(([k, v]) => deepEqual(this.actual[k], v));
      } else {
        ok = false;
      }
      return this.check(ok, `${show(this.actual)} to include ${show(expected)}`);
    }
    lengthOf(n) {
      const length = this.actual == null ? undefined : this.actual.length;
      return this.check(length === n, `${show(this.actual)} to have length ${show(n)}`);
    }
    property(name, value) {
      const has =
        this.actual !== null &&
        this.actual !== undefined &&
        Object.prototype.hasOwnProperty.call(Object(this.actual), name);
      if (arguments.length > 1) {
        return this.check(
          has && deepEqual(this.actual[name], value),
          `${show(this.actual)} to have property ${show(name)} equal to ${show(value)}`
        );
      }
      return this.check(has, `${show(this.actual)} to have property ${show(name)}`);
    }
    a(type) {
      return this.check(typeOf(this.actual) === type, `${show(this.actual)} to be a ${type}`);
    }
    oneOf(list) {
      return this.check(
        (list || []).some((v) => Object.is(v, this.actual)),
        `${show(this.actual)} to be one of ${show(list)}`
      );
    }
    match(regex) {
      const re = regex instanceof RegExp ? regex : new RegExp(regex);
      return this.check(
        this.actual !== undefined && re.test(String(this.actual)),
        `${show(this.actual)} to match ${re}`
      );
    }
    string(text) {
      return this.check(
        typeof this.actual === 'string' && this.actual.includes(text),
        `${show(this.actual)} to contain ${show(text)}`
      );
    }
    startWith(prefix) {
      return this.check(
        typeof this.actual === 'string' && this.actual.startsWith(prefix),
        `${show(this.actual)} to start with ${show(prefix)}`
      );
    }
    endWith(suffix) {
      return this.check(
        typeof this.actual === 'string' && this.actual.endsWith(suffix),
        `${show(this.actual)} to end with ${show(suffix)}`
      );
    }
    keys(...names) {
      const wanted = names.flat();
      const actual = this.actual ? Object.keys(this.actual) : [];
      return this.check(
        wanted.every((k) => actual.includes(k)),
        `${show(this.actual)} to have keys ${show(wanted)}`
      );
    }
    status(code) {
      const actual =
        this.actual && (typeof this.actual === 'object' || typeof this.actual === 'function')
          ? this.actual.status
          : this.actual;
      return this.check(actual === code, `status ${show(actual)} to equal ${show(code)}`);
    }
    jsonBody(...args) {
      if (args.length === 0) {
        return this.check(
          typeof this.actual === 'object' && this.actual !== null,
          `${show(this.actual)} to be a JSON body`
        );
      }
      if (args.length === 1 && typeof args[0] === 'object' && args[0] !== null) {
        return this.check(deepEqual(this.actual, args[0]), `body to deeply equal ${show(args[0])}`);
      }
      const value = getPath(this.actual, args[0]);
      if (args.length === 1) {
        return this.check(value !== undefined, `body to have nested property ${show(args[0])}`);
      }
      return this.check(
        deepEqual(value, args[1]),
        `body property ${show(args[0])} to equal ${show(args[1])}`
      );
    }
    get true() {
      return this.check(this.actual === true, `${show(this.actual)} to be true`);
    }
    get false() {
      return this.check(this.actual === false, `${show(this.actual)} to be false`);
    }
    get null() {
      return this.check(this.actual === null, `${show(this.actual)} to be null`);
    }
    get undefined() {
      return this.check(this.actual === undefined, `${show(this.actual)} to be undefined`);
    }
    get exist() {
      return this.check(
        this.actual !== null && this.actual !== undefined,
        `${show(this.actual)} to exist`
      );
    }
    get ok() {
      return this.check(Boolean(this.actual), `${show(this.actual)} to be truthy`);
    }
    get empty() {
      const a = this.actual;
      const ok =
        a === '' ||
        (Array.isArray(a) && a.length === 0) ||
        (a !== null && typeof a === 'object' && Object.keys(a).length === 0);
      return this.check(ok, `${show(a)} to be empty`);
    }
    get json() {
      const ok =
        typeof this.actual === 'object' &&
        this.actual !== null &&
        (Array.isArray(this.actual) ||
          Object.prototype.toString.call(this.actual) === '[object Object]');
      return this.check(ok, `${show(this.actual)} to be JSON`);
    }
  }
  // Chai's language chains: no-ops that return the assertion.
  for (const word of ['to', 'be', 'been', 'is', 'that', 'which', 'and', 'has', 'have', 'with', 'at', 'of', 'same', 'but', 'does', 'still', 'also']) {
    Object.defineProperty(Assertion.prototype, word, {
      get() {
        return this;
      },
    });
  }
  Assertion.prototype.eq = Assertion.prototype.equal;
  Assertion.prototype.equals = Assertion.prototype.equal;
  Assertion.prototype.eqls = Assertion.prototype.eql;
  Assertion.prototype.gt = Assertion.prototype.above;
  Assertion.prototype.greaterThan = Assertion.prototype.above;
  Assertion.prototype.lt = Assertion.prototype.below;
  Assertion.prototype.lessThan = Assertion.prototype.below;
  Assertion.prototype.gte = Assertion.prototype.least;
  Assertion.prototype.greaterThanOrEqual = Assertion.prototype.least;
  Assertion.prototype.lte = Assertion.prototype.most;
  Assertion.prototype.lessThanOrEqual = Assertion.prototype.most;
  Assertion.prototype.includes = Assertion.prototype.include;
  Assertion.prototype.contain = Assertion.prototype.include;
  Assertion.prototype.contains = Assertion.prototype.include;
  Assertion.prototype.length = Assertion.prototype.lengthOf;
  Assertion.prototype.an = Assertion.prototype.a;
  Assertion.prototype.startsWith = Assertion.prototype.startWith;
  Assertion.prototype.endsWith = Assertion.prototype.endWith;

  globalThis.expect = (actual) => new Assertion(actual);
  globalThis.bru = bru;
  globalThis.req = req;
  globalThis.res = res;

  // ── declarative assertions ─────────────────────────────────────────────
  // The context an assertion expression reads: every variable in scope as
  // a bare name, plus bru/req/res (Bruno's context).
  const context = Object.assign(
    {},
    collectionVars,
    envVars,
    folderVars,
    requestVars,
    runtimeVars,
    { bru, req, res }
  );
  const evalExpression = (expr) => {
    // eslint-disable-next-line no-new-func
    return new Function('ctx', `with (ctx) { return (${expr}); }`)(context);
  };
  // Bruno's right-hand side: true/false/null/undefined, quoted strings and
  // numbers are literals; anything else is a template literal over the
  // context, after {{variable}} interpolation.
  const evalRhs = (raw) => {
    if (raw === undefined || raw === null) return raw;
    const text = interpolate(String(raw)).trim();
    if (text === 'true') return true;
    if (text === 'false') return false;
    if (text === 'null') return null;
    if (text === 'undefined') return undefined;
    if (
      (text.startsWith('"') && text.endsWith('"')) ||
      (text.startsWith("'") && text.endsWith("'"))
    ) {
      return text.slice(1, -1);
    }
    if (text !== '' && !Number.isNaN(Number(text))) {
      const number = Number(text);
      return number > Number.MAX_SAFE_INTEGER ? text : number;
    }
    return evalExpression('`' + text.replace(/`/g, '\\`') + '`');
  };
  globalThis.__runAssertion = (assertion) => {
    const { expression, operator, value } = assertion;
    try {
      const lhs = evalExpression(expression);
      let rhs;
      if (operator === 'in' || operator === 'notIn') {
        let text = String(value || '');
        if (text.startsWith('[') && text.endsWith(']')) text = text.slice(1, -1);
        rhs = text.split(',').map((part) => evalRhs(part.trim()));
      } else if (operator === 'between') {
        rhs = String(value || '').split(',').map((part) => evalRhs(part.trim()));
      } else if (operator === 'matches' || operator === 'notMatches') {
        let text = interpolate(String(value || ''));
        if (text.startsWith('/') && text.endsWith('/')) text = text.slice(1, -1);
        rhs = text;
      } else if (!assertion.unary) {
        rhs = evalRhs(value);
      }
      const a = new Assertion(lhs);
      switch (operator) {
        case 'eq': a.equal(rhs); break;
        case 'neq': a.not.equal(rhs); break;
        case 'gt': a.above(rhs); break;
        case 'gte': a.least(rhs); break;
        case 'lt': a.below(rhs); break;
        case 'lte': a.most(rhs); break;
        case 'in': a.oneOf(rhs); break;
        case 'notIn': a.not.oneOf(rhs); break;
        case 'contains': a.include(rhs); break;
        case 'notContains': a.not.include(rhs); break;
        case 'length': a.lengthOf(rhs); break;
        case 'matches': a.match(new RegExp(rhs)); break;
        case 'notMatches': a.not.match(new RegExp(rhs)); break;
        case 'startsWith': a.startWith(rhs); break;
        case 'endsWith': a.endWith(rhs); break;
        case 'between': a.within(rhs[0], rhs[1]); break;
        case 'isEmpty': a.empty; break;
        case 'isNotEmpty': a.not.empty; break;
        case 'isNull': a.null; break;
        case 'isUndefined': a.undefined; break;
        case 'isDefined': a.not.undefined; break;
        case 'isTruthy': a.true; break;
        case 'isFalsy': a.false; break;
        case 'isJson': a.json; break;
        case 'isNumber': a.a('number'); break;
        case 'isString': a.a('string'); break;
        case 'isBoolean': a.a('boolean'); break;
        case 'isArray': a.a('array'); break;
        default: a.equal(rhs); break;
      }
      return JSON.stringify({ passed: true, error: null });
    } catch (e) {
      return JSON.stringify({
        passed: false,
        error: String(e && e.message ? e.message : e),
      });
    }
  };
})();
