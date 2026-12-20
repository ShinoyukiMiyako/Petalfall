// 放进实例弹窗（资源包、光影与数据包）的简体中文源表。只放文字：字符串，或只做插值的函数。

export const PLACE_COPY = {
  /** 实例下拉的标签。 */
  target: "添加到",
  /** 英文按文件数分单复数。 */
  modsTitle: (_count: number) => "添加 Mod",
  noModTargets: "暂无可添加 Mod 的实例。请先安装带有加载器的实例。",
  resourcePacksTitle: (_count: number) => "添加资源包",
  shadersTitle: (_count: number) => "添加光影",
  packsTitle: "添加资源包与光影",
  dataPacksTitle: (_count: number) => "添加数据包",
  /** 只有一个文件时不列清单，写一句要添加的是什么。 */
  resourcePackOne: (name: string) => `将添加资源包「${name}」。`,
  shaderOne: (name: string) => `将添加光影「${name}」。`,
  dataPackOne: (name: string) => `将添加数据包「${name}」。`,
  /** 几个文件时的清单与每行的种类。 */
  filesLabel: "要添加的文件",
  resourcePackTag: "资源包",
  shaderTag: "光影",
  /** 数据包放进哪个存档：存档下拉的标签。 */
  world: "存档",
  worldsLoading: "正在读取存档",
  noWorlds: "此实例暂无存档。数据包需要放入存档。",
  noWorldsReason: "此实例暂无存档",
  add: "添加",
  cancel: "取消",
} as const;
