// 递归调用不在尾部，栈只增不减，直到 JS 引擎报栈溢出或沙箱的调用栈到底。

function descend(depth) {
  return descend(depth + 1) + 1;
}

export function activate(ctx) {
  ctx.panels.on("deep", {
    render() {
      return { type: "text", text: String(descend(0)) };
    },
  });
}
