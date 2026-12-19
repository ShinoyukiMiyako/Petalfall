// 命令连发十条通知，每条都等结果、被拒的接住接着发：宿主每分钟只该放过三条。

export function activate(ctx) {
  ctx.commands.on("flood", async () => {
    for (let i = 1; i <= 10; i++) {
      try {
        await petalfall.notify("info", "第 " + i + " 条通知");
      } catch (err) {
        console.warn("第 " + i + " 条通知被拒：" + err.code);
      }
    }
  });
}
