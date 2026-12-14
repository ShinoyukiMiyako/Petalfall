// 实例设置里「启动前后执行的命令」「环境变量」两张卡的英文表，键与简体中文源表一一对应。

import { APP_NAME_EN } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./hooks-copy.zh-CN";

export const LAUNCH_HOOKS_COPY = {
  loadError: "Couldn't read the launch commands and environment variables",

  commandsTitle: "Launch commands",
  commandsSubtitle: "Run on this computer before the game starts and after it exits",
  scamWarning: "Commands run with the permissions of the current Windows user. Don't paste commands from others that you don't understand.",
  preLaunch: "Pre-launch command",
  preLaunchPlaceholder: "e.g. update-pack.bat",
  waitPreLaunch: "Wait for it to finish before starting the game",
  waitPreLaunchNote: "The launch stops if the command exits with a nonzero code. When off, the command runs in the background without affecting the launch, and its output is recorded in the log once the game starts.",
  postExit: "Post-exit command",
  postExitPlaceholder: "e.g. backup-saves.bat",
  postExitHint: `Runs after the game exits while ${APP_NAME_EN} is open. It also runs for a game reconnected after ${APP_NAME_EN} was closed, but not for a game that couldn't be reconnected.`,
  variablesNote: "Commands run in the game's working directory and can use the variables INST_NAME, INST_ID, INST_DIR, INST_MC_DIR, and INST_JAVA, written as \"%INST_JAVA%\" or \"$INST_JAVA\". Add double quotes when a value contains spaces or &.",
  notCarried: "Saved only in this instance. Not included when duplicating the instance or exporting a modpack.",
  enterHint: "Enter to save",
  saveCommands: "Save commands",
  commandsSaved: "Commands saved",
  commandsSavedBody: "Takes effect at next launch",

  envTitle: "Environment variables",
  envSubtitle: "Passed to the game process, one NAME=value per line",
  envInput: "Environment variables",
  envPlaceholder: "e.g. MESA_GL_VERSION_OVERRIDE=4.5",
  envHint: "Logs and diagnostic bundles record only variable names, not values.",
  envNoEquals: (line: number) => `Line ${line} is missing “=”`,
  envBadName: (line: number, name: string) =>
    name === "" ? `Line ${line} is missing a name` : `The name “${name}” on line ${line} isn't valid. Use only letters, digits, and underscores, and don't start with a digit`,
  envReserved: (line: number, name: string) => `${name} on line ${line} is managed by ${APP_NAME_EN} and can't be set here. Put JVM arguments under “JVM arguments”`,
  envDuplicate: (line: number, name: string) => `${name} on line ${line} is already set on an earlier line`,
  saveEnv: "Save variables",
  envSaved: "Environment variables saved",
  envSavedBody: "Takes effect at next launch",
} satisfies Copy<typeof zh.LAUNCH_HOOKS_COPY>;
