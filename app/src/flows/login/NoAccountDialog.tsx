// 「还没有账户」：启动拦截与「添加账户」入口在没有任何账户时弹出，进入微软、离线或外置登录。
// 外置登录用的人少，放在底栏左侧作辅助动作，主次两个按钮仍是微软与离线。
// 保留原来的登录意图：由启动触发的，添加成功后照常继续那次启动。
// 弹窗本身由 LoginFlow 渲染（各种登录共用一个），这里只算外框与主体交上去。

import { memo } from "react";
import { ACTION_ERROR, MSA_CLIENT_ID_MISSING, NO_ACCOUNT_COPY } from "../../copy/flows";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import type { LoginIntent } from "../../state/login";
import { useOnline } from "../../state/online";
import { microsoftLoginUnavailable } from "../../state/selectors";
import { Button } from "../../ui/Button";
import { LOGIN_ERROR } from "../../copy/login";
import styles from "./login.module.css";
import { useReportView, type ReportView } from "./view";

export const NoAccountDialog = memo(function NoAccountDialog({ intent, report }: { intent: LoginIntent; report: ReportView }) {
  const actions = useLauncherActions();
  const run = useRunner();
  const microsoftUnavailable = useLauncherSelector(microsoftLoginUnavailable);
  const online = useOnline();
  // 与账户页的添加卡同一判法：断网时要联网的两种登录提交了也必然失败，先带原因禁用；缺 client_id 的原因优先
  const networkReason = online ? undefined : NO_ACCOUNT_COPY.needsNetwork;
  const microsoftReason = microsoftUnavailable ? MSA_CLIENT_ID_MISSING.reason : networkReason;
  const offlineFirst = microsoftReason !== undefined;
  const close = () => void run(() => actions.closeLogin(), LOGIN_ERROR.close);
  useReportView(report, {
    kind: "no_account",
    title: NO_ACCOUNT_COPY.title,
    icon: "user",
    // 底栏三个按钮：英文界面里 sm 档放不下
    size: "md",
    closeOnScrim: true,
    onClose: close,
    layoutKey: "",
    footerStart: (
      <Button variant="ghost" icon="server" disabledReason={networkReason} onClick={() => void run(() => actions.openLogin("authlib", intent), ACTION_ERROR.authlib)}>
        {NO_ACCOUNT_COPY.addAuthlib}
      </Button>
    ),
    footer: (
      // 微软登录用不了时，主按钮与初始焦点让给离线账户，回车落在能用的那个上
      <>
        <Button
          variant={offlineFirst ? "primary" : "secondary"}
          data-autofocus={offlineFirst ? "" : undefined}
          onClick={() => void run(() => actions.openLogin("offline", intent), ACTION_ERROR.addOffline)}
        >
          {NO_ACCOUNT_COPY.addOffline}
        </Button>
        <Button
          variant={offlineFirst ? "secondary" : "primary"}
          data-autofocus={offlineFirst ? undefined : ""}
          disabledReason={microsoftReason}
          onClick={() => void run(() => actions.openLogin("microsoft", intent), ACTION_ERROR.microsoftLogin)}
        >
          {NO_ACCOUNT_COPY.addMicrosoft}
        </Button>
      </>
    ),
    body: <p className={styles.lead}>{NO_ACCOUNT_COPY.body}</p>,
  });
  return null;
});
