// 嵌套量词遇上匹配不了的结尾，回溯步数随长度指数增长；时间全花在正则引擎里，不经过 JS 字节码的循环。

export function activate(ctx) {
  ctx.panels.on("regex", {
    render() {
      const matched = /(a+)+$/.test("a".repeat(40) + "!");
      return { type: "text", text: String(matched) };
    },
  });
}
