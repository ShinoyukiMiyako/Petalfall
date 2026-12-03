// 自托管签名整合包卡片状态与操作的假后端占位，后续替换为完整场景。

import { IpcError } from "../../errors";
import type { MockHandlers } from "../types";

const unimplemented = () => {
  throw new IpcError("internal", "not implemented");
};

export const handlers: MockHandlers = {
  get_signed_status: () => null,
  set_signed_mode: unimplemented,
  set_signed_groups: unimplemented,
  unsubscribe_signed: unimplemented,
};

export function reset(): void {}
