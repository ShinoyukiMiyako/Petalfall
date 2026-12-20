// 回滚升级确认框文案的简体中文源表。跨页共用的说法（失败标题、完成通知）取自 copy/，这里只放确认框私有的句子。

export const REVERT_COPY = {
  title: (name: string) => `回滚「${name}」的升级？`,
  confirm: "回滚",
  restore: (from: string, to: string) => `游戏版本与加载器将从 ${to} 恢复到 ${from}。`,
  unfinished: (from: string, to: string) => `上次升级到 ${to} 未完成。回滚将恢复到升级前的 ${from}。`,
  modsRolledBack: (count: number) => `将回滚 ${count} 个 Mod 的更新。`,
  modsReenabled: (count: number) => `将重新启用升级时停用的 ${count} 个 Mod。`,
  /** 上面几句写成一段。 */
  paragraph: (sentences: readonly string[]) => sentences.join(""),
  worldsKept: "存档不随之回滚。",
  backupsLead: "升级前已备份以下存档：",
  backupsHint: "如需恢复，请在存档备份中手动选择升级前的备份。",
} as const;
