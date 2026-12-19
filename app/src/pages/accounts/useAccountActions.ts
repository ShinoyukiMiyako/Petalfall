// 账户页上各处共用的动作：切换、删除、刷新、重新登录、复制 UUID、开关「更换皮肤」弹窗。全部经 useRunner 或外壳的 copyText 走外层统一错误处理，
// 页面不自己捕获。切换的结果在本页原位可见（聚光卡换人、描边移动），所以不弹通知；删除的通知由状态层发。

import { useState } from "react";
import { ACTION_ERROR } from "../../copy/flows";
import type { Account } from "../../domain/adapt";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { shallowArrayEqual, useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { MANUAL_LOGIN } from "../../state/login";
import { activeSessions } from "../../state/selectors";
import { ACCOUNTS_COPY } from "./copy";
import { deleteConfirm } from "./model";

export interface AccountActions {
  switchTo(uuid: string): void;
  remove(account: Account): void;
  refresh(uuid: string): void;
  relogin(uuid: string): void;
  /** 复制按钮用：写进去为 true；失败已经弹过「复制失败」，为 false，按钮不显示「已复制」。永不 reject。 */
  copyText(text: string): Promise<boolean>;
  /** 菜单项用：菜单选中即关闭，没有原位反馈的位置，只在失败时报错。 */
  copyFromMenu(text: string): void;
  /** 正在刷新的账户（按钮显示进行中）。 */
  refreshing: ReadonlySet<string>;
  /** 正开着「更换皮肤」弹窗的账户；没开为 null。 */
  skinDialog: string | null;
  /** 打开某个账户的「更换皮肤」弹窗，不用先设为当前账户。 */
  openSkinDialog(uuid: string): void;
  closeSkinDialog(): void;
}

/**
 * accounts 与 currentAccountId 是页面正在画的那份（延后的快照），不在这里另订阅：删除确认的文案按眼前的列表算，
 * 账户列表一变时页面正文也不会因为这里的订阅在同步提交里跟着重渲染。
 */
export function useAccountActions(accounts: readonly Account[], currentAccountId: string | null): AccountActions {
  // 加载或运行中的各局用的账户：删除其中任一个时确认要说明游戏不受影响。只取账户 uuid 这串原始值，
  // 会话因日志与进度换引用时不跟着重渲染
  const gameAccounts = useLauncherSelector((s) => activeSessions(s).map((session) => session.accountUuid), shallowArrayEqual);
  const actions = useLauncherActions();
  const { confirm, copyText } = useShell();
  const run = useRunner();
  const [refreshing, setRefreshing] = useState<ReadonlySet<string>>(() => new Set());
  const [skinDialog, setSkinDialog] = useState<string | null>(null);

  const switchTo = (uuid: string) => void run(() => actions.selectAccount(uuid), ACTION_ERROR.selectAccount);

  const remove = (account: Account) => {
    const copy = deleteConfirm(account, accounts, currentAccountId, gameAccounts.includes(account.uuid));
    void confirm({ ...copy, tone: "danger" }).then((ok) => {
      if (ok) void run(() => actions.removeAccount(account.uuid), ACTION_ERROR.removeAccount);
    });
  };

  const refresh = (uuid: string) => {
    setRefreshing((prev) => new Set(prev).add(uuid));
    void run(async () => {
      // 凭据失效时账户已转为 expired、原位给出重新登录，不算失败也不弹成功；皮肤缓存由状态层作废
      if ((await actions.refreshAccount(uuid)) === "refreshed") actions.toast("success", ACCOUNTS_COPY.refreshed);
    }, ACTION_ERROR.refreshAccount).then(() =>
      setRefreshing((prev) => {
        const next = new Set(prev);
        next.delete(uuid);
        return next;
      }),
    );
  };

  const relogin = (uuid: string) => void run(() => actions.relogin(uuid, MANUAL_LOGIN), ACTION_ERROR.relogin);

  const copyFromMenu = (text: string) => void copyText(text);

  const openSkinDialog = (uuid: string) => setSkinDialog(uuid);
  const closeSkinDialog = () => setSkinDialog(null);

  return { switchTo, remove, refresh, relogin, copyText, copyFromMenu, refreshing, skinDialog, openSkinDialog, closeSkinDialog };
}
