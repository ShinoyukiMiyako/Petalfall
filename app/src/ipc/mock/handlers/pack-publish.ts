// 自托管签名整合包发布钥匙与发布工具的假后端占位，后续替换为完整场景。

import { IpcError } from "../../errors";
import { PUBLISH_PACK_COMMAND } from "../../pack-signed";
import type { MockHandlers } from "../types";

const unimplemented = () => {
  throw new IpcError("internal", "not implemented");
};

export const handlers: MockHandlers = {
  get_publisher_for_instance: () => null,
  create_publisher_key: unimplemented,
  import_publisher_backup: unimplemented,
  rotate_publisher_key: unimplemented,
  preview_pack_publish: unimplemented,
  [PUBLISH_PACK_COMMAND]: unimplemented,
};

export function reset(): void {}
