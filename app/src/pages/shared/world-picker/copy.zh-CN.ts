// 勾选存档列表的文案表。

export const WORLD_PICKER_COPY = {
  listLabel: "存档",
  selectAll: "全选",
  picked: (picked: number, total: number) => `已勾选 ${picked}/${total}`,
  pick: (name: string) => `选择 ${name}`,
  lastPlayed: (relative: string) => `最近游玩：${relative}`,
  neverPlayed: "尚未进入",
} as const;
