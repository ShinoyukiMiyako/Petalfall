// 升级游戏版本的假后端：预检、升级（长任务）、升级记录与回滚升级。

import type { MockHandlers } from "../types";

export const handlers: MockHandlers = {
  preview_instance_upgrade: () => {
    throw new Error("地基占位：升级假后端");
  },
  upgrade_instance: () => {
    throw new Error("地基占位：升级假后端");
  },
  get_upgrade_record: () => {
    throw new Error("地基占位：升级假后端");
  },
  revert_instance_upgrade: () => {
    throw new Error("地基占位：升级假后端");
  },
};
