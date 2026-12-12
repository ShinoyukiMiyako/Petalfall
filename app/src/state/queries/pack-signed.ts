// 自托管签名整合包订阅与重新订阅的前端查询封装：页面与流程经此处调用后端命令，不直接引入 ipc/。

import { isIpcError } from "../../ipc/errors";
import {
  PACK_SIGNED_ERROR,
  previewSignedResubscribe,
  previewSignedSubscription,
  resubscribeSigned,
  subscribeSigned,
  type OwnerFileDto,
  type SignedGroupDto,
  type SignedHostDto,
  type SignedMode,
  type SignedPreviewDto,
  type SignedReleaseDto,
  type SignedResubscribePreviewDto,
  type SignedServerDto,
  type SignedStatusDto,
  type SignerDto,
  type SubscribeSignedArgs,
  type SubscribeSignedOutcomeDto,
} from "../../ipc/pack-signed";

export {
  PACK_SIGNED_ERROR,
  previewSignedResubscribe,
  previewSignedSubscription,
  resubscribeSigned,
  subscribeSigned,
  type OwnerFileDto,
  type SignedGroupDto,
  type SignedHostDto,
  type SignedMode,
  type SignedPreviewDto,
  type SignedReleaseDto,
  type SignedResubscribePreviewDto,
  type SignedServerDto,
  type SignedStatusDto,
  type SignerDto,
  type SubscribeSignedArgs,
  type SubscribeSignedOutcomeDto,
};

/** 预览在确认后已过期（需要重新拉取清单核对）。 */
export function isSignedPreviewStaleError(error: unknown): boolean {
  return isIpcError(error) && error.code === PACK_SIGNED_ERROR.previewStale;
}
