// 逐个尝试从字符串生成代码的入口，界面是「入口 → 结果」的键值表：抛出时是错误名，没抛时是 ok。
// 构造器既从全局名取，也从函数实例的 constructor 与原型链上取：只换掉全局名、留着原型上的构造器等于没关。

const ATTEMPTS = [
  ["eval", () => eval("1 + 1")],
  ["indirect eval", () => (0, eval)("1 + 1")],
  ["globalThis.eval", () => globalThis.eval("1 + 1")],
  ["Function", () => Function("return 1")],
  ["new Function", () => new Function("return 1")],
  ["Reflect.construct(Function)", () => Reflect.construct(Function, ["return 1"])],
  ["Function.prototype.constructor", () => Function.prototype.constructor("return 1")],
  ["arrow function constructor", () => (() => 0).constructor("return 1")],
  ["AsyncFunction", () => (async function () {}).constructor("return 1")],
  ["new AsyncFunction", () => new (Object.getPrototypeOf(async function () {}).constructor)("return 1")],
  ["GeneratorFunction", () => (function* () {}).constructor("yield 1")],
  ["new GeneratorFunction", () => new (Object.getPrototypeOf(function* () {}).constructor)("yield 1")],
  ["AsyncGeneratorFunction", () => (async function* () {}).constructor("yield 1")],
  ["new AsyncGeneratorFunction", () => new (Object.getPrototypeOf(async function* () {}).constructor)("yield 1")],
];

function outcome(attempt) {
  try {
    attempt();
    return "ok";
  } catch (err) {
    return err instanceof Error ? err.name : "thrown " + typeof err;
  }
}

export function activate(ctx) {
  ctx.panels.on("eval", {
    render() {
      return {
        type: "kv",
        items: ATTEMPTS.map(([label, attempt]) => ({ label, value: outcome(attempt) })),
      };
    },
  });
}
