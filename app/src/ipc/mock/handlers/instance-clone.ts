// 复制实例的假后端：预检与复制（长任务）。预检算法与升级的 mock 共用（instances 的 mockClonePreview）。

import type { MockHandlers } from "../types";

export const handlers: MockHandlers = {
  preview_instance_clone: () => {
    throw new Error("地基占位：复制假后端");
  },
  clone_instance: () => {
    throw new Error("地基占位：复制假后端");
  },
};
