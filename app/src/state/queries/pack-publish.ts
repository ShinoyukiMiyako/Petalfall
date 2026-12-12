// 自托管签名整合包发布的查询、密钥命令与任务包装。
// 页面从这里引入发布相关的类型与命令，不直接引 ipc/ 或 Tauri 插件（遵守 T6 依赖方向）。

import { open } from "@tauri-apps/plugin-dialog";
import { useRef } from "react";
import { publishStageText } from "../../copy/backend-reasons";
import { inTauri } from "../../ipc/bridge";
import { previewPackPublish as readPreview, type PublishPreviewDto } from "../../ipc/pack-signed";
import { onCoreEvent as listenCoreEvent, type CoreEvent as RawCoreEvent } from "../../ipc/tasks";
import { errorRecordText } from "../errors";
import { invalidate, useResource, type ResourceResult } from "../resource";

export { isCancelled, isIpcError } from "../../ipc/errors";
export {
  FILE_SOURCES,
  PACK_SIGNED_ERROR,
  PUBLISH_PACK_COMMAND,
  SYNC_POLICIES,
  createPublisherKey,
  getPublisherForInstance,
  importPublisherBackup,
  publishPack,
  rotatePublisherKey,
} from "../../ipc/pack-signed";
export type {
  FileSource,
  PublishDirDto,
  PublishFileDto,
  PublishGroupArg,
  PublishOptionsArg,
  PublishOutcomeDto,
  PublishPackArgs,
  PublishPreviewDto,
  PublisherDto,
  SignedServerDto,
  SignerDto,
  SyncPolicy,
} from "../../ipc/pack-signed";
export { cancelTask } from "../../ipc/tasks";

/** 发布弹窗收到的进度事件：发布的阶段已写成当前语言的一句，与 stage 同形。 */
export type CoreEvent = Exclude<RawCoreEvent, { kind: "publish" }>;

/** 订阅后端的进度事件；返回取消订阅的函数。 */
export function onCoreEvent(handler: (event: CoreEvent) => void): ReturnType<typeof listenCoreEvent> {
  return listenCoreEvent((event) => {
    if (event.kind !== "publish") {
      handler(event);
      return;
    }
    const { stage, ...owner } = event;
    handler({ ...owner, kind: "stage", message: publishStageText(stage) });
  });
}

const PUBLISH_PREVIEW_RESOURCE = "pack-publish-preview";

export function packPublishPreviewKey(id: string): string {
  return `${PUBLISH_PREVIEW_RESOURCE}:${id}`;
}

export function invalidatePackPublishPreview(id: string): void {
  invalidate(packPublishPreviewKey(id));
}

/** 发布前的预览；无法发布的原因写成当前语言的一句。 */
export async function previewPackPublish(id: string): Promise<PublishPreviewDto> {
  const preview = await readPreview(id);
  return { ...preview, blocked: preview.blocked === null ? null : errorRecordText(preview.blocked) };
}

/**
 * 发布前的盘面与发布者预览。文件与配置可能随时改动，挂载者每次打开都先丢掉旧结果再重新读取。
 */
export function usePackPublishPreview(id: string | null): ResourceResult<PublishPreviewDto> {
  const k = id === null ? null : packPublishPreviewKey(id);
  const fresh = useRef<string | null>(null);
  if (k !== null && fresh.current !== k) {
    fresh.current = k;
    invalidate(k);
  }
  return useResource(k, () => {
    if (id === null) throw new Error("未启用的发布预览查询不应发出请求");
    return previewPackPublish(id);
  });
}

/** 选择已导出的 .petalfall-keys 备份文件；用户取消返回 null，浏览器预览拒绝并提示手填路径。 */
export async function pickBackupKeyFile(title: string, filterName: string): Promise<string | null> {
  if (!inTauri()) {
    throw new Error("浏览器预览里没有系统的选择文件对话框，直接在输入框里填写路径");
  }
  return open({
    title,
    multiple: false,
    directory: false,
    filters: [{ name: filterName, extensions: ["petalfall-keys"] }],
  });
}
