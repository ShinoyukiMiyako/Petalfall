// 自托管签名整合包订阅与重新订阅的假后端占位，后续替换为完整场景。

import { IpcError } from "../../errors";
import { SUBSCRIBE_SIGNED_COMMAND } from "../../pack-signed";
import type { MockHandlers } from "../types";

const unimplemented = () => {
  throw new IpcError("internal", "not implemented");
};

export const handlers: MockHandlers = {
  preview_signed_subscription: unimplemented,
  [SUBSCRIBE_SIGNED_COMMAND]: unimplemented,
  preview_signed_resubscribe: unimplemented,
  resubscribe_signed: unimplemented,
};

export function reset(): void {}
