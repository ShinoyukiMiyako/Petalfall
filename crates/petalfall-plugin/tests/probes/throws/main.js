// 渲染时抛出异常：算脚本错误，不算崩溃，实例留着。

export function activate(ctx) {
  ctx.panels.on("boom", {
    render() {
      throw new Error("公告接口返回 500");
    },
  });
}
