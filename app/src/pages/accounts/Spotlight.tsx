// 当前账户聚光卡：左侧舞台站着角色立绘，右侧是名称、类型、UUID、验证信息与动作。
// 凭据失效时动作换成「重新登录」主按钮，页头的「添加微软账户」随之降为次按钮，保证每屏一个主按钮。

import { motion, useAnimationControls } from "framer-motion";
import { useLayoutEffect, useRef, type ReactNode } from "react";
import { Icon } from "../../art/Icon";
import { formatDate, formatRelativeLabel } from "../../domain/format";
import type { Account } from "../../domain/adapt";
import { COPY_FEEDBACK_MS } from "../../domain/limits";
import { tabPanel } from "../../lib/motion";
import { canChangeSkin } from "../../state/account-intent";
import { useNow } from "../../state/launcher";
import { useSkinChanging } from "../../state/skin-change";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { CopyButton } from "../../ui/KV";
import type { MenuEntry } from "../../ui/Menu";
import { MoreMenu } from "../../ui/MoreMenu";
import { Tag } from "../../ui/Tag";
import styles from "./accounts.module.css";
import { ACCOUNTS_COPY, SKIN_COPY } from "./copy";
import { displayUuid, isCredential, KIND_ICON, kindLine } from "./model";
import { Stage } from "./Stage";
import type { AccountActions } from "./useAccountActions";

/** 相对时间每 30 s 刷新一次。 */
const RELATIVE_REFRESH_MS = 30_000;

export interface SpotlightProps {
  account: Account;
  online: boolean;
  act: AccountActions;
}

export function Spotlight({ account, online, act }: SpotlightProps) {
  const now = useNow(RELATIVE_REFRESH_MS);
  // 换了当前账户：信息列原地换人，再从下方 6px 淡入落位；挂载时就在的跟着页面入场，不另播。
  // 不按账户给这一列换 key 重挂：里面的刷新、重新登录、更多菜单的触发器会跟着重建，键盘焦点掉回 body
  // （从聚光卡的更多菜单删除当前账户，确认框关上、焦点还给触发器之后，下一个账户顶上来的那一刻）
  const swap = useAnimationControls();
  const shownUuid = useRef(account.uuid);
  useLayoutEffect(() => {
    if (shownUuid.current === account.uuid) return;
    shownUuid.current = account.uuid;
    swap.set("hidden");
    void swap.start("show");
  }, [account.uuid, swap]);
  const line = kindLine(account);
  const uuid = displayUuid(account.uuid);
  const credential = isCredential(account);
  const expired = account.status === "expired";
  const offlineReason = online ? undefined : ACCOUNTS_COPY.offline.needsNetwork;
  // 只在这里订阅换皮肤的进行中集合：页面与账户卡不随它重渲染
  const changingSkin = useSkinChanging().has(account.uuid);
  const skinChangeable = canChangeSkin(account);
  const skinReason = online ? undefined : SKIN_COPY.needsNetwork;

  const menu: MenuEntry[] = [];
  if (skinChangeable) menu.push({ label: SKIN_COPY.entry, icon: "image", disabled: !online, disabledReason: skinReason, onSelect: () => act.openSkinDialog(account.uuid) });
  menu.push(
    { label: ACCOUNTS_COPY.copyUuid, icon: "copy", onSelect: () => act.copyFromMenu(uuid) },
    { kind: "separator" },
    { label: ACCOUNTS_COPY.deleteAccount, icon: "trash", danger: true, onSelect: () => act.remove(account) },
  );

  return (
    <Card as="section" padding="none" clip selected className={styles.spot}>
      <div className={styles.spotGrid}>
        <Stage account={account} variant="spot" />
        <motion.div className={styles.spotInfo} variants={tabPanel} initial={false} animate={swap}>
          <div className={styles.nameRow}>
            <h2 className={styles.spotName}>{account.name}</h2>
            <Tag tone="accent" icon="check" size="sm">
              {ACCOUNTS_COPY.currentTag}
            </Tag>
          </div>
          <p className={styles.kindLine} data-tone={line.tone}>
            <Icon name={KIND_ICON[account.kind]} size={16} />
            <span>{line.text}</span>
          </p>
          <div className={styles.uuid}>
            <code className={styles.uuidText}>{uuid}</code>
            {/* 按账户重挂：换人时不带着上一位的「已复制」 */}
            <CopyButton key={account.uuid} text={uuid} label={ACCOUNTS_COPY.copyUuid} onCopy={act.copyText} feedbackMs={COPY_FEEDBACK_MS} />
          </div>
          <dl className={styles.facts}>
            {/* 离线账户不经过验证，没有「上次验证」；凭据账户还没有成功验证过时这一项不出现，而不是写一个假时间 */}
            {credential && account.lastVerifiedAt !== null && <Fact label={ACCOUNTS_COPY.kvLastVerified}>{formatRelativeLabel(account.lastVerifiedAt, now)}</Fact>}
            <Fact label={ACCOUNTS_COPY.kvAdded}>{formatDate(account.addedAt)}</Fact>
          </dl>
          <div className={styles.spotActions}>
            {credential &&
              (expired ? (
                <Button variant="primary" size="sm" icon="key" disabledReason={offlineReason} onClick={() => act.relogin(account.uuid)}>
                  {ACCOUNTS_COPY.relogin}
                </Button>
              ) : (
                <Button
                  size="sm"
                  icon="refresh"
                  loading={act.refreshing.has(account.uuid)}
                  disabledReason={offlineReason}
                  onClick={() => act.refresh(account.uuid)}
                >
                  {ACCOUNTS_COPY.refresh}
                </Button>
              ))}
            {skinChangeable && (
              <Button size="sm" icon="image" loading={changingSkin} disabledReason={skinReason} onClick={() => act.openSkinDialog(account.uuid)}>
                {SKIN_COPY.entry}
              </Button>
            )}
            <MoreMenu size="sm" label={ACCOUNTS_COPY.moreActions(account.name)} items={menu} />
          </div>
        </motion.div>
      </div>
    </Card>
  );
}

/** 一项「标签 值」：值紧跟在标签后面。信息区宽，两端对齐的键值表会把值推到几百像素之外。 */
function Fact({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className={styles.fact}>
      <dt className={styles.factLabel}>{label}</dt>
      <dd className={styles.factValue}>{children}</dd>
    </div>
  );
}
