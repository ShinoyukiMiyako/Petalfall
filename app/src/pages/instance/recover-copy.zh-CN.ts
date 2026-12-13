// 「从备份恢复」弹窗文案的简体中文源表。动作失败的标题跨页共用，取自 copy/flows 的 ACTION_ERROR。

export const RECOVER_WORLD_COPY = {
  /** 存档卡头的入口，也是弹窗标题。 */
  open: "从备份恢复",
  subtitle: (instance: string) => `恢复为「${instance}」中的新存档`,
  /** 本实例用的那份存档里文件夹已经不在、备份还在的存档。 */
  missingTitle: "此实例中已删除的存档",
  /** 别的实例（含已删除的）与共用存档留下的备份。 */
  elsewhereTitle: "其他实例的存档",
  sourceInstance: (instance: string) => `实例「${instance}」`,
  sourceDeleted: (instance: string) => `已删除的实例「${instance}」`,
  /** 不隔离的实例共用的 .minecraft/saves。 */
  sourceShared: "共用存档",
  /** 存档行的第二行：来源 + 最近一份备份的时刻（WORLD_BACKUP_COPY.moment）。 */
  rowMeta: (source: string, moment: string) => `${source} · ${moment}`,
  showOlder: (n: number) => `显示较早的 ${n} 份备份`,
  hideOlder: "收起较早的备份",
  restore: "恢复",
  restoreLabel: (world: string, moment: string) => `恢复「${world}」${moment} 的备份`,
  emptyTitle: "暂无可恢复的存档",
  emptyBody: "已删除的存档与其他实例的存档有备份时，将显示在此处。",
  loadError: "无法读取可恢复的存档",
  retry: "重试",
  /** 有的存档备份清单无法解析，那些存档没有列出。 */
  unreadable: (n: number) => `无法解析 ${n} 个存档的备份清单，这些存档未列出。`,
  /** moment 为备份时刻「2026年10月31日 14:02」，标题限 20 字，所以时刻写在正文里。 */
  confirm: (world: string, moment: string, instance: string) => ({
    title: `恢复「${world}」？`,
    body: `存档将恢复到 ${moment} 备份时的状态，作为「${instance}」中的新存档。现有存档不受影响。`,
    confirmLabel: "恢复存档",
  }),
} as const;
