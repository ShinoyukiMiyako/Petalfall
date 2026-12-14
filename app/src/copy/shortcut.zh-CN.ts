// 桌面快捷方式文案的简体中文源表：实例菜单、存档行菜单与主页服务器菜单里的入口，创建结果，以及从快捷方式启动时的说明。

export const SHORTCUT_COPY = {
  /** 三处菜单里的入口。 */
  create: "创建桌面快捷方式",
  /** 主页服务器还没选加入用的实例时，选择面板里的确认键。 */
  pickerAction: "创建快捷方式",
  /** 同一块选择面板的标题，也是实例单选组与下拉的读屏名称。 */
  pickerTitle: "选择快捷方式使用的实例",
  /** 选择面板的读屏名称。 */
  pickerLabel: (server: string) => `选择「${server}」快捷方式使用的实例`,
  /** 同一块面板里一个能用的实例都没有时的空状态：快捷方式直接进服，同样要求版本支持。 */
  pickerEmptyTitle: "暂无可供快捷方式使用的实例",
  pickerEmptyBody: "请新建 1.6 及以上版本的实例后创建快捷方式。",
  /** 快捷方式的文件名：存档与服务器的写成「实例名 - 存档名」「实例名 - 服务器名」。 */
  worldName: (instance: string, world: string) => `${instance} - ${world}`,
  serverName: (instance: string, server: string) => `${instance} - ${server}`,
  created: (name: string) => `已在桌面创建「${name}」的快捷方式`,
  createError: "无法创建桌面快捷方式",
  placeholder: "新建的实例尚未安装完成，完成后才能创建快捷方式",
  /** 快捷方式的参数认不出来时的通知标题：此时不知道要启动哪个实例。 */
  launchError: "无法从快捷方式启动",
  invalid: "快捷方式的参数无效。请重新创建快捷方式",
  instanceGone: (name: string) => `未找到实例「${name}」，可能已被删除或重命名。请重新创建快捷方式`,
  otherDirectoryBusy: "此实例位于其他游戏目录。有游戏正在运行，或有任务正在使用当前游戏目录，结束后才能切换",
  readError: "无法读取快捷方式的启动请求",
} as const;
