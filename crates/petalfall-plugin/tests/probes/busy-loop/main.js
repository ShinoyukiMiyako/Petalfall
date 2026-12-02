// 渲染永不返回，只能靠执行时限或取消打断。

export function activate(ctx) {
  ctx.panels.on("spin", {
    render() {
      for (;;) {}
    },
  });
}
