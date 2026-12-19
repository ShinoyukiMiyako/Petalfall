// 前置没有照办的说明（简体中文，源表）：安装计划、更新与补装前置的结果里，哪条前置没装、为什么。每条是一句不带句号的话，任务通知会用
// 句号把几条接在一起。按种类挑句子的逻辑在 dep-notes.ts。

export const DEP_NOTE_COPY = {
  /** 声明里没有工程标识，说不出是哪个前置时的称呼。 */
  unnamed: "未标明工程的前置",
  /** file 的一条必需前置没有工程标识，无从解析。 */
  missingProjectId: (file: string) => `${file} 的一条必需前置未提供工程标识，无法自动解析`,
  pinnedGone: (project: string, version: string) => `前置 ${project} 指定的版本 ${version} 在平台上已不存在，未加入计划`,
  noCompatibleVersion: (project: string) => `前置 ${project} 没有适配该实例的版本，未加入计划`,
  projectGone: (project: string) => `前置 ${project} 在平台上已不存在，未加入计划`,
  heldBack: (project: string, file: string) => `前置 ${project} 已按更新设置保留现有版本，未更换为 ${file} 指定的版本`,
  pinOlderThanInstalled: (project: string, file: string) => `前置 ${project} 已保留现有的较新版本，未更换为 ${file} 指定的旧版本`,
  /** 落盘前才认出实例里已有这个前置，查不到它是平台上的哪一版。 */
  keptExisting: (project: string, file: string) => `前置 ${project} 的现有版本无法与 ${file} 指定的版本比较新旧，已保留现有版本`,
  pinIncompatible: (project: string, file: string) => `${file} 指定的前置 ${project} 版本不适配此实例，已改用适配的版本`,
  /** 可选前置没有工程标识，列不出来给人勾选。 */
  optional: "可选前置 未标明工程的前置 未自动安装，需要时请手动添加",
  incompatible: (file: string, project: string) => `${file} 声明与 ${project} 不兼容，未做任何处理`,
  embedded: (file: string, project: string) => `内嵌前置 ${project} 已打包在 ${file} 内，无需单独安装`,
  tool: (project: string) => `工具类关联 ${project} 未自动安装`,
  /** 补装前置时，mod 在动手之前已换了版本或被移除。 */
  requirerChanged: (mod: string) => `${mod} 在补装前已更换版本或已移除，未安装它缺少的前置`,
} as const;
