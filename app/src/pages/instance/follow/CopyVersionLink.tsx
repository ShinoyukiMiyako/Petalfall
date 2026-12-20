// 整合包卡上的「复制此版本的链接」按钮。
// 调用后端生成带包哈希片段的版本链接并写入剪贴板；未记录包哈希时在结果通知中明确说明链接不带校验。

import { useEffect, useRef, useState } from "react";
import { AUTO_FOLLOW_COPY } from "../../../copy/pack-follow";
import { useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions } from "../../../state/launcher";
import { packVersionLink } from "../../../state/queries/pack-follow";
import { Button } from "../../../ui/Button";

export interface CopyVersionLinkProps {
  instanceId: string;
  disabled?: boolean;
  disabledReason?: string;
}

export function CopyVersionLink({ instanceId, disabled = false, disabledReason }: CopyVersionLinkProps) {
  const { copyText } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  const [busy, setBusy] = useState(false);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const handleCopy = () => {
    if (busy) return;
    setBusy(true);
    void (async () => {
      try {
        const outcome = await run(() => packVersionLink(instanceId), AUTO_FOLLOW_COPY.copyLinkFailed);
        if (!outcome.ok || !mountedRef.current) return;
        const written = await copyText(outcome.value.url);
        if (!written || !mountedRef.current) return;
        if (outcome.value.hashed) actions.toast("success", AUTO_FOLLOW_COPY.copiedLink);
        else actions.toast("info", AUTO_FOLLOW_COPY.copiedLinkNoHash);
      } finally {
        if (mountedRef.current) setBusy(false);
      }
    })();
  };

  return (
    <Button
      variant="ghost"
      size="sm"
      icon="link"
      loading={busy}
      disabled={disabled}
      disabledReason={disabledReason}
      onClick={handleCopy}
    >
      {AUTO_FOLLOW_COPY.copyVersionLink}
    </Button>
  );
}
