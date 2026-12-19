// 渲染：列出插件看得到的全部宿主接口，界面是「路径 → 种类」的键值表；
// 函数记 function，对象记 object 并往下展开，其余记「类型:值」。
// has 事件：对载荷里的每个名字调一次 petalfall.has()，界面是「名字 → true/false」。名字由测试从能力表取，
// 探针里不抄一份。

// 属性名连同原型链上的一起取（到 Object.prototype 为止）：接口挂在类的原型上也照样列得出来。
function propertyNames(value) {
  const names = new Set();
  for (let o = value; o !== null && o !== Object.prototype; o = Object.getPrototypeOf(o)) {
    for (const name of Object.getOwnPropertyNames(o)) {
      if (name !== "constructor") names.add(name);
    }
  }
  return [...names].sort();
}

function describe(value) {
  if (typeof value === "function") return "function";
  if (value !== null && typeof value === "object") return "object";
  return typeof value + ":" + String(value);
}

function walk(path, value, out) {
  out.push({ label: path, value: describe(value) });
  if (value !== null && typeof value === "object") {
    for (const name of propertyNames(value)) {
      walk(path + "." + name, value[name], out);
    }
  }
}

export function activate(ctx) {
  ctx.panels.on("surface", {
    render(view) {
      const out = [];
      walk("petalfall", petalfall, out);
      walk("petalfall.storage.forInstance(id)", petalfall.storage.forInstance(view.instanceId), out);
      walk("console", console, out);
      return { type: "kv", items: out };
    },
    event(view, e) {
      if (e.action !== "has") return null;
      return {
        type: "kv",
        items: e.payload.names.map((name) => ({ label: name, value: String(petalfall.has(name)) })),
      };
    },
  });
}
