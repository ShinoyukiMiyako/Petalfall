// 实例设置里「启动前后执行的命令」「环境变量」两张卡的简体中文源表。只放文字：字符串，或只做插值的函数。

import { APP_NAME } from "../../lib/app-info";

export const LAUNCH_HOOKS_COPY = {
  loadError: "无法读取启动前后命令与环境变量",

  commandsTitle: "启动前后执行的命令",
  commandsSubtitle: "启动游戏前与游戏退出后在本机执行",
  /** 常驻在输入框上方，不随内容出没。 */
  scamWarning: "命令将以当前 Windows 用户的权限执行。请勿粘贴他人提供、自己不理解的命令。",
  preLaunch: "启动前命令",
  preLaunchPlaceholder: "例如 update-pack.bat",
  waitPreLaunch: "执行完再启动游戏",
  waitPreLaunchNote: "命令以非 0 的退出码结束时停止启动。关闭后命令在后台执行，不影响启动，输出在游戏启动后记入日志。",
  postExit: "退出后命令",
  postExitPlaceholder: "例如 backup-saves.bat",
  postExitHint: `${APP_NAME}运行时，游戏退出后执行。关闭${APP_NAME}后重新连接的游戏同样执行，未能重新连接的游戏退出时不执行。`,
  variablesNote: '命令在游戏的工作目录中执行，可使用变量 INST_NAME、INST_ID、INST_DIR、INST_MC_DIR 与 INST_JAVA，写作 "%INST_JAVA%" 或 "$INST_JAVA"。值含空格或 & 时请加双引号。',
  notCarried: "只保存在此实例中，复制实例与导出整合包时不包含。",
  enterHint: "Enter 保存",
  saveCommands: "保存命令",
  commandsSaved: "命令已保存",
  commandsSavedBody: "下次启动游戏时生效",

  envTitle: "环境变量",
  envSubtitle: "传给游戏进程，每行一个「名称=值」",
  envInput: "环境变量",
  envPlaceholder: "例如 MESA_GL_VERSION_OVERRIDE=4.5",
  envHint: "日志与诊断包只记录变量名，不记录值。",
  envNoEquals: (line: number) => `第 ${line} 行缺少「=」`,
  envBadName: (line: number, name: string) => (name === "" ? `第 ${line} 行缺少名称` : `第 ${line} 行的名称「${name}」无效：只能包含字母、数字与下划线，且不能以数字开头`),
  envReserved: (line: number, name: string) => `第 ${line} 行的 ${name} 由${APP_NAME}管理，不能在此设置。JVM 参数请填写在「JVM 参数」中`,
  envDuplicate: (line: number, name: string) => `第 ${line} 行的 ${name} 与前面的变量重名`,
  saveEnv: "保存变量",
  envSaved: "环境变量已保存",
  envSavedBody: "下次启动游戏时生效",
} as const;
