// 插件运行时的 JS 侧，在插件代码之前求值。
//
// glue（glue/runtime.c）以 (config, native) 调用这个函数表达式一次：config 是启动配置，native 带两个本地函数，
// hostCall(请求 JSON) 把宿主调用排进队列并返回编号，log(级别, 文字) 写插件日志。这里建好全局的 petalfall
// 与 console、关掉从字符串求值代码的入口，返回 glue 专用的 dispatch、load、resolve 三个入口。这三个入口与
// native 只在 glue 手里，插件代码拿不到。
//
// 交回 glue 的结果一律是 JSON 文本：处理函数的返回值在这里序列化，glue 只搬字节。
(function (config, native) {
  "use strict";

  // 先取下要用的内置函数：插件改了全局的 JSON 也不影响交回宿主的数据。
  const stringify = JSON.stringify;
  const parseJson = JSON.parse;
  const freeze = Object.freeze;
  const defineProperty = Object.defineProperty;

  function lock(target, name, value) {
    defineProperty(target, name, { value, writable: false, enumerable: false, configurable: false });
  }

  // ---------- 宿主调用 ----------

  // native.hostCall 的特殊返回值，与 runtime.c 一致。
  const QUEUE_FULL = -1;
  const TOO_LARGE = -2;

  // 已交给宿主、等结果的调用：编号到 Promise 的落定函数。
  const pending = new Map();

  // 与宿主 HostError 的错误码一一对应；插件按 code 判断，文字只供日志阅读。
  const HOST_ERROR_TEXT = new Map([
    ["permission_denied", "权限被拒绝"],
    ["quota_exceeded", "超出存储配额"],
    ["rate_limited", "调用过于频繁"],
    ["invalid_argument", "参数无效"],
    ["network", "联网失败"],
    ["not_found", "未找到对象"],
    ["unavailable", "宿主暂时无法完成"],
  ]);

  class PetalfallError extends Error {
    constructor(code, detail) {
      // 以后的宿主可能给出这里不认识的错误码，文字就用错误码本身。
      const text = HOST_ERROR_TEXT.get(code) ?? code;
      super(detail === undefined ? text : `${text}：${detail}`);
      defineProperty(this, "code", { value: code, enumerable: true });
    }
  }
  defineProperty(PetalfallError.prototype, "name", { value: "PetalfallError" });

  function fromHostError(value) {
    if (value === null || typeof value !== "object" || typeof value.code !== "string") {
      return new PetalfallError("unavailable", "宿主返回的错误无法识别");
    }
    // HostError 的附加字段：invalid_argument、unavailable 带 reason，network 带 kind。
    const detail = typeof value.reason === "string" ? value.reason : typeof value.kind === "string" ? value.kind : undefined;
    return new PetalfallError(value.code, detail);
  }

  function call(method, args) {
    return new Promise((resolve, reject) => {
      let request;
      try {
        request = stringify({ method, args });
      } catch (error) {
        // 循环引用、BigInt 这类无法序列化的参数：按宿主接口的约定以带 code 的错误拒绝，原因放进文字。
        reject(new PetalfallError("invalid_argument", `参数无法序列化（${String(error)}）`));
        return;
      }
      const id = native.hostCall(request);
      if (id === QUEUE_FULL) {
        reject(new PetalfallError("rate_limited", "等待中的宿主调用过多"));
      } else if (id === TOO_LARGE) {
        reject(new PetalfallError("invalid_argument", "请求过大"));
      } else {
        pending.set(id, { resolve, reject });
      }
    });
  }

  const nothing = () => undefined;

  // ---------- petalfall ----------

  function keyValueStore(instance) {
    return freeze({
      get: (key) => call("storage.get", { instance, key }).then((result) => (result.found ? result.value : undefined)),
      set: (key, value) => call("storage.set", { instance, key, value }).then(nothing),
      delete: (key) => call("storage.delete", { instance, key }).then(nothing),
      keys: () => call("storage.keys", { instance }),
    });
  }

  const globalStore = keyValueStore(null);

  function forInstance(instanceId) {
    // 存储接口里 null 表示全局存储，非字符串的 id 不能悄悄落到全局。
    if (typeof instanceId !== "string") {
      throw new TypeError("实例 id 应为字符串");
    }
    return keyValueStore(instanceId);
  }

  function fetch(request) {
    return call("net.fetch", request).then((response) => {
      const body = response.body;
      return freeze({
        status: response.status,
        url: response.url,
        headers: freeze(response.headers),
        text: () => body,
        json: () => parseJson(body),
      });
    });
  }

  const capabilities = new Set(config.capabilities);

  const petalfall = {
    apiLevel: config.apiLevel,
    has: (name) => capabilities.has(name),
    notify: (level, text) => call("notify", { level, text }).then(nothing),
    openUrl: (url) => call("open_url", { url }),
    net: freeze({ fetch }),
    storage: freeze({
      get: globalStore.get,
      set: globalStore.set,
      delete: globalStore.delete,
      keys: globalStore.keys,
      forInstance,
    }),
    instances: freeze({
      list: () => call("instances.list", {}),
      get: (id) => call("instances.get", { id }),
    }),
    settings: freeze({
      get: (key) => call("settings.get", { key }),
      all: () => call("settings.all", {}),
    }),
  };
  // 实验接口只在 dev 构建里出现；这一版还没有实验能力，所以是空对象。
  if (config.experimental === true) {
    petalfall.experimental = freeze({});
  }
  lock(globalThis, "petalfall", freeze(petalfall));

  // ---------- console ----------

  function show(value) {
    if (typeof value === "string") {
      return value;
    }
    if (value instanceof Error) {
      const head = `${value.name}: ${value.message}`;
      return typeof value.stack === "string" && value.stack !== "" ? `${head}\n${value.stack}` : head;
    }
    if (typeof value === "object" && value !== null) {
      try {
        const json = stringify(value);
        if (json !== undefined) {
          return json;
        }
      } catch {
        // 循环引用等无法序列化的对象只是换一种写法记下，落到下面的 String()。
      }
    }
    return String(value);
  }

  // 级别与 abi::LOG_* 一致。
  const LOG_LEVELS = [
    ["debug", 0],
    ["log", 1],
    ["info", 1],
    ["warn", 2],
    ["error", 3],
  ];
  const pluginConsole = {};
  for (const [name, level] of LOG_LEVELS) {
    // 落单的代理项换成替换字符，交给宿主的始终是合法的 UTF-8。
    pluginConsole[name] = (...values) => native.log(level, values.map(show).join(" ").toWellFormed());
  }
  lock(globalThis, "console", freeze(pluginConsole));

  // ---------- 从字符串求值代码的入口 ----------

  // 关掉 eval、Function 以及异步函数、生成器、异步生成器的构造器。这是约定而不是安全边界：插件本来就只能
  // 经宿主接口做事，关掉它们是为了插件的代码都能在包里读到。
  function refuse(name) {
    return function () {
      throw new EvalError(`插件不可使用 ${name}`);
    };
  }
  lock(globalThis, "eval", refuse("eval"));
  const constructors = [
    ["Function", function () {}],
    ["AsyncFunction", async function () {}],
    ["GeneratorFunction", function* () {}],
    ["AsyncGeneratorFunction", async function* () {}],
  ];
  for (const [name, sample] of constructors) {
    const prototype = Object.getPrototypeOf(sample);
    const refused = refuse(name);
    // 原型照旧指过去，instanceof Function 这类判断不受影响。
    lock(refused, "prototype", prototype);
    lock(prototype, "constructor", refused);
    if (name === "Function") {
      lock(globalThis, "Function", refused);
    }
  }

  // ---------- 激活与分派 ----------

  const panels = new Map();
  const commands = new Map();

  function requireId(id, what) {
    if (typeof id !== "string" || id === "") {
      throw new TypeError(`${what} id 应为非空字符串`);
    }
  }

  const context = freeze({
    pluginId: config.pluginId,
    panels: freeze({
      on(panelId, handlers) {
        requireId(panelId, "面板");
        if (handlers === null || typeof handlers !== "object" || typeof handlers.render !== "function") {
          throw new TypeError("面板的处理函数应带 render 函数");
        }
        if (handlers.event !== undefined && typeof handlers.event !== "function") {
          throw new TypeError("面板的 event 应为函数");
        }
        panels.set(panelId, handlers);
      },
    }),
    commands: freeze({
      on(commandId, handler) {
        requireId(commandId, "命令");
        if (typeof handler !== "function") {
          throw new TypeError("命令的处理函数应为函数");
        }
        commands.set(commandId, handler);
      },
    }),
  });

  const OUTPUT_NULL = "null";

  // 处理函数返回 undefined 与返回 null 同义。
  function serialize(value) {
    const json = stringify(value === undefined ? null : value);
    return json === undefined ? OUTPUT_NULL : json;
  }

  // 同步返回的字符串表示「没有开始执行」，glue 原样作为 PROTOCOL 的输出；Promise 表示处理函数已开始执行。
  function protocol(reason) {
    return stringify({ reason });
  }

  function handlerMissing(kind, id) {
    return stringify({ reason: "handler_missing", kind, id });
  }

  function isRecord(value) {
    return value !== null && typeof value === "object";
  }

  function dispatch(request) {
    // 每次只有一个顶层调用。上一次落定时仍在排队、宿主没有处理的调用不会再有结果，丢掉它们的落定函数。
    pending.clear();
    if (!isRecord(request) || typeof request.target !== "string") {
      return protocol("调用请求无效");
    }
    const { kind, target } = request;
    if (kind === "command") {
      const handler = commands.get(target);
      if (handler === undefined) {
        return handlerMissing(kind, target);
      }
      return (async () => {
        await handler();
        return OUTPUT_NULL;
      })();
    }
    if ((kind !== "render" && kind !== "event") || typeof request.instanceId !== "string") {
      return protocol("调用请求无效");
    }
    const handlers = panels.get(target);
    const view = freeze({ instanceId: request.instanceId });
    if (kind === "render") {
      if (handlers === undefined) {
        return handlerMissing(kind, target);
      }
      return (async () => serialize(await handlers.render(view)))();
    }
    const event = request.event;
    if (!isRecord(event) || typeof event.action !== "string") {
      return protocol("调用请求无效");
    }
    if (handlers === undefined || typeof handlers.event !== "function") {
      return handlerMissing(kind, target);
    }
    const payload = event.payload === undefined ? null : event.payload;
    return (async () => serialize(await handlers.event(view, freeze({ action: event.action, payload }))))();
  }

  async function load(evaluation, namespace) {
    await evaluation;
    const activate = namespace.activate;
    if (typeof activate !== "function") {
      throw new TypeError("main.js 未导出 activate 函数");
    }
    await activate(context);
    return OUTPUT_NULL;
  }

  function resolve(id, ok, value) {
    const entry = pending.get(id);
    if (entry === undefined) {
      return false;
    }
    pending.delete(id);
    if (ok) {
      entry.resolve(value);
    } else {
      entry.reject(fromHostError(value));
    }
    return true;
  }

  return freeze({ dispatch, load, resolve });
})
