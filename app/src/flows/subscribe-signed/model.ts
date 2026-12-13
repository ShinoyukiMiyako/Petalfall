// 自托管签名整合包订阅模型导出入口。

export {
  buildSummaryModel,
  canConfirmSubscribe,
  initialSelection,
  isSignedSubscriptionLink,
  lacksSignerKey,
  restrictedFilesForSelection,
  signersDiffer,
  toggleGroup,
  toggleServer,
  validateSubscribeName,
  type SignedSelection,
  type SignedSummaryModel,
} from "../../pages/shared/subscribe-signed/model";
