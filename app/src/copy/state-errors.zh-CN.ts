// 状态容器自己报给玩家的错，进失败通知的正文：动作的第二道防线、等不到的结果、几项一起失败时的汇总。简体中文源表。
// 参数与契约错误给开发者看，直接写在抛出的地方，不在这里。

export const STATE_ERROR_COPY = {
  // 界面上的入口都按状态禁用了，走到这几条的是点下去的工夫里实例刚好变了
  modsInUse: (instance: string) => `「${instance}」的游戏正在运行，Mod 文件被占用`,
  completingFiles: (instance: string) => `「${instance}」正在补全文件`,
  gameRunning: (instance: string) => `「${instance}」的游戏正在运行，先结束游戏`,
  gameRunningBackup: (instance: string) => `「${instance}」的游戏正在运行，退出后再备份`,
  gameRunningRestore: (instance: string) => `「${instance}」的游戏正在运行，退出后再恢复`,
  gameRunningExport: (instance: string) => `「${instance}」的游戏正在运行，退出后再导出`,
  gameRunningImportWorlds: (instance: string) => `「${instance}」的游戏正在运行，退出后再导入存档`,
  gameRunningCopyWorlds: (instance: string) => `「${instance}」的游戏正在运行，退出后再复制存档`,
  gameRunningSwitchIsolation: (instance: string) => `「${instance}」的游戏正在运行，退出后再切换版本隔离`,
  noModpackBackup: (instance: string) => `实例 ${instance} 没有可回退的整合包备份`,
  stopTimeout: (seconds: number) => `${seconds} 秒内游戏进程没有结束`,
  cancelTimeout: (instance: string, count: number) => `「${instance}」的 ${count} 个任务没能及时取消`,
  /** 往几个实例装同一个 Mod 或资源，不止一个没排上：逐个写明实例与原因。 */
  enqueueFailed: (failures: readonly { instance: string; reason: string }[]) =>
    `${failures.length} 个实例无法加入下载队列：${failures.map((f) => `「${f.instance}」${f.reason}`).join("；")}`,
  /** 换皮肤、换披风、读披风列表遇到服务器故障；后端的原文与登录共用，说的是登录服务。 */
  skinServiceDown: "皮肤服务暂时不可用，请稍后重试",
  /** 自动备份失败的通知上「复制错误原文」的一行。 */
  autoBackupRaw: (world: string, message: string) => `${world}：${message}`,
} as const;
