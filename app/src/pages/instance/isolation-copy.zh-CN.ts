// 切换版本隔离弹窗与设置页「切换中」横幅文案的简体中文源表。

export const ISOLATION_SWITCH_COPY = {
  title: "切换版本隔离",
  lead: "切换后，此实例将改用另一个文件夹存放存档与游戏设置。原位置的存档不会移动或删除，但不再显示在此实例中。共用文件夹里的 Mod、资源包、光影与 config 不会复制。",
  from: "原位置",
  to: "新位置",
  checking: "正在读取存档…",
  previewError: (reason: string) => `无法读取原位置的存档：${reason}`,
  retry: "重试",
  /** 弹窗打开后判定变了（全局档位刚被改过），工作目录其实不换。 */
  noMove: "此更改不会改变存档的位置。",
  empty: "原位置没有可复制的存档或设置。",
  pickHint: "勾选的存档将复制到新位置。",
  carrySettings: "同时复制游戏设置（键位、视距等）与服务器列表",
  /** 勾选框下方列出原位置有的设置文件。 */
  carrySettingsFiles: (files: readonly string[]) => files.join("、"),
  cancel: "取消",
  switchOnly: "直接切换",
  copyAndSwitch: "复制并切换",
  /** 以下是「复制并切换」禁用时悬停提示里的原因：一句原因，不带进行中的省略号。 */
  checkingReason: "正在读取存档",
  previewFailedReason: "无法读取原位置的存档。请重试后再复制",
  emptyReason: "原位置没有可复制的存档或设置",
  nonePicked: "请选择要复制的存档或设置",
  /** 设置页顶部横幅：切换隔离的任务排着或正在复制，此时版本隔离一行不可改。 */
  switching: "正在复制存档，完成后将切换版本隔离",
} as const;
