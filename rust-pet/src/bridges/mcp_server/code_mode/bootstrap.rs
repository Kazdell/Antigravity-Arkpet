//! Hardened JavaScript bootstrap for the `boa_engine` Code Mode sandbox.
//!
//! Security invariants:
//! - B2-#52: Compiles and executes `user_code` via an isolated `Function` body (`"use strict"`)
//!   with captured `Function` / `JSON` intrinsics so user code cannot break out of an IIFE,
//!   escape strict mode, shadow runner locals, or hijack return serialization.
//! - B2-#53: Receives native host bridges (`__call`, `__log`) strictly as closure arguments —
//!   never attached to `globalThis` — and locks `globalThis.api` / `globalThis.console`
//!   (`writable: false, configurable: false`).
//! - B2-#54: Enforces a 64 MB cumulative bulk-allocation budget, 16 MB single-string cap,
//!   DAG-safe `JSON.stringify` size cap, and locked OOM wrappers on `String`, `Array`,
//!   `ArrayBuffer`, `SharedArrayBuffer`, and TypedArrays.

pub(super) const JS_SANDBOX_BOOTSTRAP: &str = r#"
(function(__call, __log) {
  "use strict";

  const __Function = Function;
  const __JSONStringify = JSON.stringify;
  const __JSONParse = JSON.parse;
  const __ObjectDefineProperty = Object.defineProperty;
  const __ObjectFreeze = Object.freeze;
  const __Number = Number;
  const __NumberIsFinite = Number.isFinite;
  const __MathMax = Math.max;
  const __RegExp = RegExp;
  const __ArrayIsArray = Array.isArray;
  const __ReflectConstruct = Reflect.construct;
  const __ReflectApply = Reflect.apply;

  const __MEM_CAP = 64 * 1024 * 1024;
  const __MAX_STRING_CHARS = 8 * 1024 * 1024;
  const __MAX_HOST_CALL_CHARS = 2 * 1024 * 1024;
  const __MAX_RETURN_JSON_CHARS = 4 * 1024 * 1024;
  let __memUsed = 0;

  function __oom(detail) {
    throw new RangeError("MEMORY_LIMIT_EXCEEDED: " + (detail || "sandbox exceeded 64 MB memory cap"));
  }

  function __chargeMem(bytes) {
    if (bytes === Infinity || (typeof bytes === "number" && bytes > __MEM_CAP)) {
      __oom("sandbox exceeded 64 MB memory cap");
    }
    if (!__NumberIsFinite(bytes) || bytes <= 0) return;
    __memUsed += bytes;
    if (__memUsed > __MEM_CAP) {
      __oom("sandbox exceeded 64 MB memory cap");
    }
  }

  function __lockMethod(target, key, fn) {
    __ObjectDefineProperty(target, key, {
      value: fn,
      writable: false,
      enumerable: false,
      configurable: false,
    });
  }

  function __lockGlobal(key, val, enumerable) {
    __ObjectDefineProperty(globalThis, key, {
      value: val,
      writable: false,
      enumerable: !!enumerable,
      configurable: false,
    });
  }

  function __requireStringThis(selfVal) {
    if (selfVal === null || selfVal === undefined) {
      throw new TypeError("Cannot convert undefined or null to object");
    }
    return String(selfVal);
  }

  const __MAX_JSON_DEPTH = 64;
  const __MAX_JSON_NODES = 200000;
  const __Set = Set;
  const __ObjectKeys = Object.keys;
  // Iterative depth/cycle/toJSON/sparse-array guard (Boa #5637): single JS cap = 64.
  function __checkJsonDepth(rootVal) {
    if (rootVal === null || typeof rootVal !== "object") return;
    const ancestors = new __Set();
    const stack = [{ val: rootVal, depth: 0, leaving: false }];
    let visited = 0;
    while (stack.length > 0) {
      const frame = stack.pop();
      const cur = frame.val;
      if (frame.leaving) {
        ancestors.delete(cur);
        continue;
      }
      if (cur === null || typeof cur !== "object") continue;
      if (ancestors.has(cur)) {
        throw new TypeError("SERIALIZATION_ERROR: circular reference cannot be serialized to JSON");
      }
      if (frame.depth > __MAX_JSON_DEPTH) {
        __oom("JSON serialization exceeds max depth (" + __MAX_JSON_DEPTH + ")");
      }
      visited++;
      if (visited > __MAX_JSON_NODES) {
        __oom("JSON serialization exceeds max node budget (" + __MAX_JSON_NODES + ")");
      }
      ancestors.add(cur);
      stack.push({ val: cur, depth: frame.depth, leaving: true });
      let target = cur;
      const toJsonFn = cur.toJSON;
      if (typeof toJsonFn === "function") {
        const replaced = toJsonFn.call(cur, "");
        if (replaced === null || typeof replaced !== "object") continue;
        if (replaced !== cur) {
          if (frame.depth + 1 > __MAX_JSON_DEPTH) {
            __oom("JSON serialization exceeds max depth (" + __MAX_JSON_DEPTH + ")");
          }
          stack.push({ val: replaced, depth: frame.depth + 1, leaving: false });
          continue;
        }
        target = replaced;
      }
      // Use Object.keys for both arrays and objects so sparse arrays (a[1e9] = 1) never hang.
      const keys = __ObjectKeys(target);
      for (let i = keys.length - 1; i >= 0; i--) {
        const child = target[keys[i]];
        if (child !== null && typeof child === "object") {
          stack.push({ val: child, depth: frame.depth + 1, leaving: false });
        }
      }
    }
  }

  function __safeStringify(val, maxChars, label) {
    __checkJsonDepth(val);
    let chars = 0;
    try {
      return __JSONStringify(val, function(k, v) {
        if (typeof k === "string" && k.length > 0) {
          chars += k.length + 3;
        }
        if (typeof v === "bigint") {
          throw new TypeError("SERIALIZATION_ERROR: BigInt values cannot be serialized to JSON; convert with String() or Number()");
        }
        if (typeof v === "string") {
          chars += v.length + 2;
        } else {
          chars += 8;
        }
        if (chars > maxChars) {
          __oom(label + " exceeds memory cap");
        }
        return v;
      });
    } catch (err) {
      const msg = err && typeof err.message === "string" ? err.message : String(err);
      if (msg.startsWith("MEMORY_LIMIT_EXCEEDED") || msg.startsWith("SERIALIZATION_ERROR")) {
        throw err;
      }
      throw new TypeError("SERIALIZATION_ERROR: " + label + " is not JSON-serializable (" + msg + ")");
    }
  }

  const __origRepeat = String.prototype.repeat;
  __lockMethod(String.prototype, "repeat", function repeat(count) {
    const str = __requireStringThis(this);
    const n = __Number(count);
    if (str.length > 0 && (n === Infinity || n > __MAX_STRING_CHARS / str.length)) {
      __oom("string repeat exceeds memory cap");
    }
    if (__NumberIsFinite(n) && n > 0) {
      const chars = str.length * n;
      if (chars > __MAX_STRING_CHARS) __oom("string repeat exceeds 16 MB string cap");
      __chargeMem(chars * 2);
    }
    return __origRepeat.call(str, count);
  });

  // L4-01: Bounded Array.prototype.join — converts each element once (never guessing +16)
  // and enforces cumulative <= __MAX_STRING_CHARS before concatenation.
  const __origJoin = Array.prototype.join;
  __lockMethod(Array.prototype, "join", function join(sep) {
    if (this === null || this === undefined) {
      throw new TypeError("Cannot convert undefined or null to object");
    }
    const len = this.length >>> 0;
    const s = sep === undefined ? "," : String(sep);
    if (len === 0) return "";
    let chars = (len - 1) * s.length;
    if (chars > __MAX_STRING_CHARS) __oom("array join exceeds 16 MB string cap");
    const parts = new Array(len);
    for (let i = 0; i < len; i++) {
      const item = this[i];
      const part = (item === null || item === undefined) ? "" : String(item);
      chars += part.length;
      if (chars > __MAX_STRING_CHARS) __oom("array join exceeds 16 MB string cap");
      parts[i] = part;
    }
    if (chars > 1024) __chargeMem(chars * 2);
    return __origJoin.call(parts, s);
  });

  for (const padFn of ["padStart", "padEnd"]) {
    const origPad = String.prototype[padFn];
    __lockMethod(String.prototype, padFn, function(targetLength, padString) {
      const str = __requireStringThis(this);
      const n = __Number(targetLength);
      if (n === Infinity || n > __MAX_STRING_CHARS) __oom("string pad exceeds memory cap");
      if (__NumberIsFinite(n) && n > 0) __chargeMem(n * 2);
      return origPad.call(str, targetLength, padString);
    });
  }

  const __origStrConcat = String.prototype.concat;
  __lockMethod(String.prototype, "concat", function concat(...parts) {
    const str = __requireStringThis(this);
    let total = str.length;
    for (let i = 0; i < parts.length; i++) {
      total += String(parts[i]).length;
      if (total > __MAX_STRING_CHARS) __oom("string concat exceeds 16 MB string cap");
    }
    if (total > 1024) __chargeMem(total * 2);
    return __origStrConcat.apply(str, parts);
  });

  // L4-02 & L4-03: Hardened RegExp validation + bounded String.prototype.replace / replaceAll
  const __MAX_REGEX_SRC = 512;
  const __MAX_REGEX_MATCHES = 200000;
  const __origRegExpExec = __RegExp.prototype.exec;
  const __origRegExpTest = __RegExp.prototype.test;

  function __validateRegexPattern(src) {
    const s = String(src);
    if (s.length > __MAX_REGEX_SRC) {
      throw new SyntaxError("REGEX_DENIED: regex pattern exceeds " + __MAX_REGEX_SRC + " chars");
    }
    let inClass = false;
    let escaped = false;
    let groupStack = [];
    for (let i = 0; i < s.length; i++) {
      const ch = s[i];
      if (escaped) { escaped = false; continue; }
      if (ch === "\\") { escaped = true; continue; }
      if (ch === "[" && !inClass) { inClass = true; continue; }
      if (ch === "]" && inClass) { inClass = false; continue; }
      if (inClass) continue;
      if (ch === "(") {
        if (groupStack.length >= 12) {
          throw new SyntaxError("REGEX_DENIED: regex group nesting exceeds limit");
        }
        groupStack.push({ hasQuant: false, hasAlt: false });
      } else if (ch === "|") {
        if (groupStack.length > 0) groupStack[groupStack.length - 1].hasAlt = true;
      } else if (ch === ")") {
        const g = groupStack.pop();
        if (g) {
          const next = s[i + 1];
          const outerQuant = next === "+" || next === "*" || next === "{";
          if (outerQuant && (g.hasQuant || g.hasAlt)) {
            throw new SyntaxError("REGEX_DENIED: nested quantifier or quantified alternation rejected");
          }
          if (groupStack.length > 0 && (g.hasQuant || outerQuant)) {
            groupStack[groupStack.length - 1].hasQuant = true;
          }
        }
      } else if (ch === "+" || ch === "*" || ch === "{") {
        if (groupStack.length > 0) groupStack[groupStack.length - 1].hasQuant = true;
      }
    }
  }

  function __estimateRepUnitLen(repStr, strLen, matchLen) {
    if (!repStr.includes("$")) return repStr.length;
    let extra = repStr.length;
    for (let i = 0; i < repStr.length - 1; i++) {
      if (repStr[i] === "$") {
        const n = repStr[i + 1];
        if (n === "&") extra += matchLen;
        else if (n === "`" || n === "'") extra += strLen;
        else if (n >= "0" && n <= "9") extra += matchLen;
        i++;
      }
    }
    return extra;
  }

  function __guardRegexReplace(str, re, repStr, forceGlobal) {
    __validateRegexPattern(re.source);
    let flags = re.flags;
    if (forceGlobal && !flags.includes("g")) flags += "g";
    const isGlobal = flags.includes("g");
    const hasDollar = repStr.includes("$");
    if (!isGlobal && !hasDollar && str.length + repStr.length <= __MAX_STRING_CHARS) {
      if (repStr.length > 1024) __chargeMem(repStr.length * 2);
      return;
    }
    const probe = new __RegExp(re.source, flags);
    const __PROBE_SAMPLE_CAP = 256;
    let count = 0;
    let outChars = str.length;
    let deltaChars = 0;
    let m;
    while ((m = __origRegExpExec.call(probe, str)) !== null) {
      count++;
      if (count > __MAX_REGEX_MATCHES) __oom("string replace exceeded match limit");
      const addLen = __estimateRepUnitLen(repStr, str.length, m[0].length);
      const stepDelta = addLen - m[0].length;
      outChars += stepDelta;
      deltaChars += stepDelta;
      if (outChars > __MAX_STRING_CHARS) __oom("string replace exceeds 16 MB string cap");
      if (!isGlobal) break;
      if (m[0].length === 0) probe.lastIndex++;
      if (count >= __PROBE_SAMPLE_CAP) {
        const consumed = __MathMax(1, probe.lastIndex);
        if (deltaChars > 0) {
          const projected = str.length + Math.ceil(deltaChars * (str.length / consumed));
          if (projected > __MAX_STRING_CHARS) {
            __oom("string replace exceeds 16 MB string cap");
          }
          outChars = __MathMax(outChars, projected);
        }
        break;
      }
    }
    if (outChars > 1024) __chargeMem(outChars * 2);
  }

  function __wrapReplacerFn(strLen, fn) {
    let calls = 0;
    let outChars = strLen;
    return function(...args) {
      calls++;
      if (calls > __MAX_REGEX_MATCHES) __oom("string replace callback exceeded match limit");
      const ret = String(fn.apply(this, args));
      const mLen = typeof args[0] === "string" ? args[0].length : 0;
      outChars += ret.length - mLen;
      if (outChars > __MAX_STRING_CHARS) __oom("string replace callback exceeds 16 MB string cap");
      if (ret.length > 256) __chargeMem(ret.length * 2);
      return ret;
    };
  }

  const __origReplace = String.prototype.replace;
  __lockMethod(String.prototype, "replace", function replace(searchValue, replaceValue) {
    const str = __requireStringThis(this);
    let actualRep = replaceValue;
    if (typeof replaceValue === "function") {
      if (searchValue instanceof __RegExp) __validateRegexPattern(searchValue.source);
      actualRep = __wrapReplacerFn(str.length, replaceValue);
    } else {
      const repStr = String(replaceValue);
      if (searchValue instanceof __RegExp) {
        __guardRegexReplace(str, searchValue, repStr, false);
      } else {
        const est = str.length + __estimateRepUnitLen(repStr, str.length, String(searchValue).length);
        if (est > __MAX_STRING_CHARS) __oom("string replace exceeds 16 MB string cap");
        if (est > 1024) __chargeMem(est * 2);
      }
      actualRep = repStr;
    }
    const res = __origReplace.call(str, searchValue, actualRep);
    if (typeof res === "string" && res.length > __MAX_STRING_CHARS) {
      __oom("string replace result exceeds 16 MB string cap");
    }
    return res;
  });

  const __origReplaceAll = String.prototype.replaceAll;
  if (typeof __origReplaceAll === "function") {
    __lockMethod(String.prototype, "replaceAll", function replaceAll(searchValue, replaceValue) {
      const str = __requireStringThis(this);
      let actualRep = replaceValue;
      if (typeof replaceValue === "function") {
        if (searchValue instanceof __RegExp) __validateRegexPattern(searchValue.source);
        actualRep = __wrapReplacerFn(str.length, replaceValue);
      } else {
        const repStr = String(replaceValue);
        if (typeof searchValue === "string") {
          const unit = __estimateRepUnitLen(repStr, str.length, searchValue.length);
          let count = 0;
          if (searchValue.length === 0) {
            count = str.length + 1;
          } else {
            let pos = 0;
            while ((pos = str.indexOf(searchValue, pos)) !== -1) {
              count++;
              if (count > __MAX_REGEX_MATCHES || str.length + count * (unit - searchValue.length) > __MAX_STRING_CHARS) {
                __oom("string replaceAll exceeds 16 MB string cap");
              }
              pos += searchValue.length;
            }
          }
          const outChars = str.length + count * (unit - searchValue.length);
          if (outChars > __MAX_STRING_CHARS) __oom("string replaceAll exceeds 16 MB string cap");
          if (outChars > 1024) __chargeMem(outChars * 2);
        } else if (searchValue instanceof __RegExp) {
          __guardRegexReplace(str, searchValue, repStr, true);
        }
        actualRep = repStr;
      }
      const res = __origReplaceAll.call(str, searchValue, actualRep);
      if (typeof res === "string" && res.length > __MAX_STRING_CHARS) {
        __oom("string replaceAll result exceeds 16 MB string cap");
      }
      return res;
    });
  }

  // L4-03: Patch %RegExpPrototype% & globalThis.RegExp so regex literals cannot bypass validation.
  __lockMethod(__RegExp.prototype, "exec", function exec(s) {
    __validateRegexPattern(this.source);
    return __origRegExpExec.call(this, s);
  });
  __lockMethod(__RegExp.prototype, "test", function test(s) {
    __validateRegexPattern(this.source);
    return __origRegExpTest.call(this, s);
  });
  for (const sym of [Symbol.replace, Symbol.match, Symbol.matchAll, Symbol.search, Symbol.split]) {
    const origSym = __RegExp.prototype[sym];
    if (typeof origSym === "function") {
      __lockMethod(__RegExp.prototype, sym, function(...args) {
        __validateRegexPattern(this.source);
        return origSym.apply(this, args);
      });
    }
  }
  const __GuardedRegExp = new Proxy(__RegExp, {
    construct(target, args, newTarget) {
      if (args.length > 0 && args[0] !== undefined) {
        __validateRegexPattern(args[0] instanceof __RegExp ? args[0].source : args[0]);
      }
      return __ReflectConstruct(target, args, newTarget);
    },
    apply(target, thisArg, args) {
      if (args.length > 0 && args[0] !== undefined) {
        __validateRegexPattern(args[0] instanceof __RegExp ? args[0].source : args[0]);
      }
      return __ReflectApply(target, thisArg, args);
    },
  });
  __lockMethod(__RegExp.prototype, "constructor", __GuardedRegExp);
  __lockGlobal("RegExp", __GuardedRegExp, false);

  // L4-04..09: Guard Array.{concat,fill,flat,splice}, ArrayBuffer.{resize,transfer}, TypedArray.{slice}.
  const __origArrConcat = Array.prototype.concat;
  __lockMethod(Array.prototype, "concat", function concat(...parts) {
    let total = this.length >>> 0;
    for (let i = 0; i < parts.length; i++) {
      const p = parts[i];
      total += __ArrayIsArray(p) ? p.length : 1;
    }
    if (total > 1024) __chargeMem(total * 8);
    return __origArrConcat.apply(this, parts);
  });
  const __origArrFill = Array.prototype.fill;
  __lockMethod(Array.prototype, "fill", function fill(val, start, end) {
    const len = this.length >>> 0;
    if (len > 1024) __chargeMem(len * 8);
    return __origArrFill.call(this, val, start, end);
  });
  const __origArrFlat = Array.prototype.flat;
  if (typeof __origArrFlat === "function") {
    __lockMethod(Array.prototype, "flat", function flat(depth) {
      const len = this.length >>> 0;
      if (len > 1024) __chargeMem(len * 8);
      const d = depth === undefined ? 1 : Math.min(__Number(depth), 32);
      return __origArrFlat.call(this, d);
    });
  }
  const __origArrSplice = Array.prototype.splice;
  __lockMethod(Array.prototype, "splice", function splice(start, deleteCount, ...items) {
    if (items.length > 1024) __chargeMem(items.length * 8);
    return __origArrSplice.call(this, start, deleteCount, ...items);
  });

  const __OrigArray = globalThis.Array;
  const __origArrayFrom = __OrigArray.from;
  __lockMethod(__OrigArray, "from", function from(items, mapFn, thisArg) {
    if (items !== null && items !== undefined && typeof items.length === "number") {
      __chargeMem(__Number(items.length) * 8);
    }
    return mapFn !== undefined
      ? __origArrayFrom.call(this, items, mapFn, thisArg)
      : __origArrayFrom.call(this, items);
  });

  const __GuardedArray = new Proxy(__OrigArray, {
    construct(target, args, newTarget) {
      if (args.length === 1 && typeof args[0] === "number") __chargeMem(args[0] * 8);
      return __ReflectConstruct(target, args, newTarget);
    },
    apply(target, thisArg, args) {
      if (args.length === 1 && typeof args[0] === "number") __chargeMem(args[0] * 8);
      return __ReflectApply(target, thisArg, args);
    },
  });
  __lockMethod(__OrigArray.prototype, "constructor", __GuardedArray);
  __lockGlobal("Array", __GuardedArray, false);

  const __OrigArrayBuffer = globalThis.ArrayBuffer;
  const __origBufSlice = __OrigArrayBuffer.prototype.slice;
  if (typeof __origBufSlice === "function") {
    __lockMethod(__OrigArrayBuffer.prototype, "slice", function slice(begin, end) {
      const byteLen = this.byteLength || 0;
      const start = begin === undefined ? 0 : __Number(begin);
      const stop = end === undefined ? byteLen : __Number(end);
      const est = __MathMax(0, (stop < 0 ? byteLen + stop : stop) - (start < 0 ? byteLen + start : start));
      __chargeMem(est);
      return __origBufSlice.call(this, begin, end);
    });
  }
  const __GuardedArrayBuffer = function ArrayBuffer(byteLength, opts) {
    if (!new.target) throw new TypeError("Constructor ArrayBuffer requires 'new'");
    __chargeMem(__Number(byteLength));
    return opts !== undefined ? new __OrigArrayBuffer(byteLength, opts) : new __OrigArrayBuffer(byteLength);
  };
  __GuardedArrayBuffer.prototype = __OrigArrayBuffer.prototype;
  __lockMethod(__OrigArrayBuffer.prototype, "constructor", __GuardedArrayBuffer);
  __lockGlobal("ArrayBuffer", __GuardedArrayBuffer, false);

  if (typeof globalThis.SharedArrayBuffer === "function") {
    const __OrigSAB = globalThis.SharedArrayBuffer;
    const __GuardedSAB = function SharedArrayBuffer(byteLength, opts) {
      if (!new.target) throw new TypeError("Constructor SharedArrayBuffer requires 'new'");
      __chargeMem(__Number(byteLength));
      return opts !== undefined ? new __OrigSAB(byteLength, opts) : new __OrigSAB(byteLength);
    };
    __GuardedSAB.prototype = __OrigSAB.prototype;
    __lockMethod(__OrigSAB.prototype, "constructor", __GuardedSAB);
    __lockGlobal("SharedArrayBuffer", __GuardedSAB, false);
  }

  for (const [name, bpe] of [
    ["Uint8Array", 1], ["Int8Array", 1], ["Uint8ClampedArray", 1],
    ["Int16Array", 2], ["Uint16Array", 2],
    ["Int32Array", 4], ["Uint32Array", 4], ["Float32Array", 4],
    ["Float64Array", 8], ["BigInt64Array", 8], ["BigUint64Array", 8]
  ]) {
    const Orig = globalThis[name];
    if (typeof Orig === "function") {
      const Guarded = function(...args) {
        if (!new.target) throw new TypeError("Constructor " + name + " requires 'new'");
        const first = args[0];
        if (typeof first === "number") {
          __chargeMem(first * bpe);
        } else if (first !== null && first !== undefined && typeof first === "object") {
          if (typeof first.length === "number") {
            __chargeMem(__Number(first.length) * bpe);
          } else if (typeof first.byteLength === "number" && !(first instanceof __OrigArrayBuffer)) {
            __chargeMem(__Number(first.byteLength));
          }
        }
        return new Orig(...args);
      };
      Guarded.prototype = Orig.prototype;
      __lockMethod(Orig.prototype, "constructor", Guarded);
      __lockMethod(Guarded, "from", function from(src, mapFn, thisArg) {
        if (src !== null && src !== undefined) {
          if (typeof src.length === "number") {
            __chargeMem(__Number(src.length) * bpe);
            return mapFn !== undefined ? Orig.from(src, mapFn, thisArg) : Orig.from(src);
          }
          if (typeof src[Symbol.iterator] === "function") {
            const maxElems = Math.floor((__MEM_CAP - __memUsed) / bpe);
            const collected = [];
            let count = 0;
            for (const v of src) {
              count++;
              if (count > maxElems || count > 65536) {
                __oom(name + ".from iterator exceeds memory cap");
              }
              collected.push(v);
            }
            __chargeMem(count * bpe);
            return mapFn !== undefined ? Orig.from(collected, mapFn, thisArg) : Orig.from(collected);
          }
        }
        return mapFn !== undefined ? Orig.from(src, mapFn, thisArg) : Orig.from(src);
      });
      __lockMethod(Guarded, "of", function of(...args) {
        __chargeMem(args.length * bpe);
        return Orig.of(...args);
      });
      __lockGlobal(name, Guarded, false);
    }
  }

  const __invoke = (tool) => (args) => {
    const payload = args === undefined ? "{}" : __safeStringify(args, __MAX_HOST_CALL_CHARS, "tool arguments");
    return __call(tool, payload === undefined ? "{}" : payload);
  };

  const __fmt = (args) => args.map((v) => {
    if (typeof v === "string") return v;
    try { return __safeStringify(v, 32 * 1024, "console log"); } catch (_) { return String(v); }
  }).join(" ");

  __lockGlobal("console", __ObjectFreeze({
    log: (...args) => __log("log", __fmt(args)),
    warn: (...args) => __log("warn", __fmt(args)),
  }), true);

  __lockGlobal("api", __ObjectFreeze({
    ws: __ObjectFreeze({
      projectInfo: __invoke("ws_project_info"),
      list: __invoke("ws_list_dir"),
      listDir: __invoke("ws_list_dir"),
      stat: __invoke("ws_stat"),
      glob: __invoke("ws_glob"),
      readSpill: __invoke("ws_read_spill"),
      read: __invoke("ws_read_file"),
      readFile: __invoke("ws_read_file"),
      search: __invoke("ws_search_text"),
      searchText: __invoke("ws_search_text"),
      readBatch: __invoke("ws_read_batch"),
      edit: __invoke("ws_edit_file"),
      editFile: __invoke("ws_edit_file"),
      write: __invoke("ws_write_file"),
      writeFile: __invoke("ws_write_file"),
      writeBatch: __invoke("ws_write_batch"),
      patch: __invoke("ws_patch"),
      move: __invoke("ws_move"),
      delete: __invoke("ws_delete"),
      runCommand: __invoke("ws_run_command"),
      gitInspect: __invoke("ws_git_inspect"),
      undo: __invoke("ws_undo_edit"),
      approvalStatus: __invoke("ws_approval_status"),
    }),
    jobs: __ObjectFreeze({
      start: __invoke("ws_job_start"),
      poll: __invoke("ws_job_poll"),
      cancel: __invoke("ws_job_cancel"),
      list: __invoke("ws_job_list"),
    }),
    desktop: __ObjectFreeze({
__DESKTOP_METHODS__
    }),
    pet: __ObjectFreeze({
      status: __invoke("get_pet_status"),
      list: __invoke("list_pets"),
      notes: __invoke("list_notes"),
      addNote: __invoke("add_note"),
      deleteNote: __invoke("delete_note"),
      reminders: __invoke("list_reminders"),
      setReminder: __invoke("set_reminder"),
      completeReminder: __invoke("complete_reminder"),
      switch: __invoke("switch_pet"),
      notify: __invoke("notify_pet"),
    }),
    bridge: __ObjectFreeze({
      listTasks: __invoke("bridge_list_tasks"),
      postTask: __invoke("bridge_post_task"),
      replyTask: __invoke("bridge_reply_task"),
      swarmState: __invoke("bridge_swarm_state"),
    }),
    agy: __ObjectFreeze({
      listConversations: __invoke("agy_list_conversations"),
      ask: __invoke("agy_ask"),
    }),
  }), true);

  for (const abMethod of ["resize", "transfer", "transferToFixedLength"]) {
    const origAb = __OrigArrayBuffer.prototype[abMethod];
    if (typeof origAb === "function") {
      __lockMethod(__OrigArrayBuffer.prototype, abMethod, function(newLen) {
        const req = newLen === undefined ? (this.byteLength || 0) : __Number(newLen);
        __chargeMem(req);
        return origAb.call(this, newLen);
      });
    }
  }
  const __TypedArrayProto = Object.getPrototypeOf(Uint8Array.prototype);
  if (__TypedArrayProto && typeof __TypedArrayProto.slice === "function") {
    const __origTaSlice = __TypedArrayProto.slice;
    __lockMethod(__TypedArrayProto, "slice", function slice(start, end) {
      const bl = this.byteLength || 0;
      if (bl > 1024) __chargeMem(bl);
      return __origTaSlice.call(this, start, end);
    });
  }
  __lockMethod(JSON, "stringify", function stringify(val, replacer, space) {
    __checkJsonDepth(val);
    if (replacer === undefined && space === undefined) {
      return __safeStringify(val, __MAX_STRING_CHARS, "JSON.stringify");
    }
    let guardedReplacer = replacer;
    if (typeof replacer === "function") {
      let repCalls = 0;
      guardedReplacer = function(k, v) {
        repCalls++;
        if (repCalls > __MAX_JSON_NODES) __oom("JSON.stringify replacer exceeded node budget");
        const outVal = replacer.call(this, k, v);
        if (outVal !== null && typeof outVal === "object" && outVal !== v) {
          __checkJsonDepth(outVal);
        }
        return outVal;
      };
    }
    const out = __JSONStringify(val, guardedReplacer, space);
    if (typeof out === "string" && out.length > __MAX_STRING_CHARS) {
      __oom("JSON.stringify exceeds 16 MB string cap");
    }
    if (typeof out === "string" && out.length > 1024) __chargeMem(out.length * 2);
    return out;
  });
  const __blockedDynamicCode = function() {
    throw new TypeError("SANDBOX_ERROR: dynamic code execution (eval/Function) is disabled in Code Mode");
  };
  __lockGlobal("eval", __blockedDynamicCode, false);
  __lockGlobal("Function", __blockedDynamicCode, false);
  const __fnProto = Object.getPrototypeOf(function() {});
  if (__fnProto) __lockMethod(__fnProto, "constructor", __blockedDynamicCode);
  for (const __probeFn of [async function() {}, function*() {}, async function*() {}]) {
    const __p = Object.getPrototypeOf(__probeFn);
    if (__p && __p !== __fnProto) __lockMethod(__p, "constructor", __blockedDynamicCode);
  }

  __lockGlobal("__petSandboxVersion", "1", false);

  return function __runUser(__userSource) {
    const __src = String(__userSource);
    const __fn = __Function("\"use strict\";\n" + __src + "\n");
    // B2-#52: Work around boa_engine 0.20/0.22 CreateDynamicFunction stopping early at an unmatched `}`
    // without checking EOF. Any valid function body parsed to EOF MUST fail to parse with trailing `;)`.
    let __eofReached = false;
    try {
      __Function("\"use strict\";\n" + __src + "\n;)");
    } catch (_) {
      __eofReached = true;
    }
    if (!__eofReached) {
      throw new SyntaxError("Unexpected closing brace '}' in script");
    }
    const __res = __fn.call(undefined);
    if (__res === undefined) return "null";
    const __json = __safeStringify(__res, __MAX_RETURN_JSON_CHARS, "serialized return payload");
    return __json === undefined ? "null" : __json;
  };
})
"#;
