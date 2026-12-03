// 使用新链接重新订阅的占位组件：冻结 Props 签名，供实例整合包卡片先对接，后续由订阅确认页完整实现替换。

import type { SignedStatusDto } from "../../domain/adapt";

export interface ResubscribeSignedProps {
  instanceId: string;
  open: boolean;
  onClose(): void;
  onCompleted?(status: SignedStatusDto): void;
}

export function ResubscribeSigned(_props: ResubscribeSignedProps) {
  return null;
}
