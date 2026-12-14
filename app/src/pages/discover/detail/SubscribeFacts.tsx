// 发现页详情中的平台链接订阅核对面板：展示工程 ID、创建日期、下载量、作者与团队/组织、指定版本与完整网址。
// 短名解析出工程 ID 时提示与服主核对；链接片段的包哈希与平台当前文件不一致时给出停用说明。

import { AUTO_FOLLOW_COPY, PACK_LINK_COPY } from "../../../copy/pack-follow";
import { formatCount, formatDate } from "../../../domain/format";
import { cx } from "../../../lib/util";
import { describeError } from "../../../state/errors";
import { usePackLinkPreview, type PackLinkPreviewDto } from "../../../state/queries/pack-link";
import type { DiscoverSubscribe } from "../../../state/route";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Skeleton } from "../../../ui/Skeleton";
import { ThirdPartyText } from "../../shared/ThirdPartyText";
import styles from "./SubscribeFacts.module.css";

export interface SubscribeFactsProps {
  /** 从平台链接订阅进入详情时携带的上下文；普通浏览为 null。 */
  subscribe: DiscoverSubscribe | null;
}

function formatCreatedAt(value: string | null): string | null {
  if (value === null || value.trim() === "") return null;
  const ts = Date.parse(value);
  return Number.isNaN(ts) ? value : formatDate(ts);
}

export function SubscribeFacts({ subscribe }: SubscribeFactsProps) {
  const preview = usePackLinkPreview(subscribe === null ? null : subscribe.url);
  if (subscribe === null) return null;

  return (
    <section className={styles.box} aria-label={PACK_LINK_COPY.factsTitle}>
      <h3 className={styles.title}>{PACK_LINK_COPY.factsTitle}</h3>
      {preview.status === "loading" ? (
        <div className={styles.skeleton}>
          <Skeleton shape="text" lines={3} />
        </div>
      ) : preview.status === "error" ? (
        <Callout
          tone="warn"
          fullText
          action={
            <Button size="sm" variant="ghost" onClick={preview.reload}>
              {AUTO_FOLLOW_COPY.retry}
            </Button>
          }
        >
          <span className={styles.alertTitle}>{PACK_LINK_COPY.resolveFailed}</span>
          <span className={styles.alertBody}>{describeError(preview.error)}</span>
        </Callout>
      ) : (
        <SubscribeFactsBody preview={preview.data} subscribe={subscribe} />
      )}
    </section>
  );
}

function SubscribeFactsBody({ preview, subscribe }: { preview: PackLinkPreviewDto; subscribe: DiscoverSubscribe }) {
  const createdAt = formatCreatedAt(preview.created_at);
  const hashMismatch = preview.pack_hash_matches === false;
  const hashPending = preview.pack_hash_prefix !== null && preview.pack_hash_matches === null;

  return (
    <>
      {hashMismatch && (
        <Callout tone="danger" fullText announce>
          <span className={styles.alertTitle}>{PACK_LINK_COPY.hashMismatchTitle}</span>
          <span className={styles.alertBody}>{PACK_LINK_COPY.hashMismatchBody}</span>
        </Callout>
      )}
      {preview.resolved_from_slug && (
        <Callout tone="warn" fullText>
          {PACK_LINK_COPY.slugNotice}
        </Callout>
      )}
      <dl className={styles.facts}>
        <div className={styles.item}>
          <dt className={styles.key}>{PACK_LINK_COPY.kvProjectId}</dt>
          <dd className={cx(styles.value, styles.mono)}>{preview.project_id}</dd>
        </div>
        {createdAt !== null && (
          <div className={styles.item}>
            <dt className={styles.key}>{PACK_LINK_COPY.kvCreatedAt}</dt>
            <dd className={styles.value}>{createdAt}</dd>
          </div>
        )}
        <div className={styles.item}>
          <dt className={styles.key}>{PACK_LINK_COPY.kvDownloads}</dt>
          <dd className={styles.value}>{formatCount(preview.downloads)}</dd>
        </div>
        {preview.author !== null && (
          <div className={styles.item}>
            <dt className={styles.key}>{PACK_LINK_COPY.kvAuthor}</dt>
            <dd className={styles.value}>
              <ThirdPartyText text={preview.author} field="member" />
            </dd>
          </div>
        )}
        {preview.members.length > 0 && (
          <div className={cx(styles.item, styles.itemFull)}>
            <dt className={styles.key}>{PACK_LINK_COPY.kvMembers}</dt>
            <dd className={styles.value}>
              <span className={styles.members}>
                {preview.members.map((member, index) => (
                  <ThirdPartyText key={`${member}:${index}`} text={member} field="member" />
                ))}
              </span>
            </dd>
          </div>
        )}
        {preview.organization !== null && (
          <div className={styles.item}>
            <dt className={styles.key}>{PACK_LINK_COPY.kvOrganization}</dt>
            <dd className={styles.value}>
              <ThirdPartyText text={preview.organization} field="member" />
            </dd>
          </div>
        )}
        {preview.version_label !== null && (
          <div className={styles.item}>
            <dt className={styles.key}>{PACK_LINK_COPY.kvVersion}</dt>
            <dd className={styles.value}>
              <ThirdPartyText text={preview.version_label} field="version" />
            </dd>
          </div>
        )}
        <div className={cx(styles.item, styles.itemFull)}>
          <dt className={styles.key}>{PACK_LINK_COPY.kvFullUrl}</dt>
          <dd className={cx(styles.value, styles.url)}>{preview.page_url}</dd>
        </div>
      </dl>
      {hashPending && <p className={styles.note}>{PACK_LINK_COPY.hashPendingNote}</p>}
      {/* 工程链接装完是否引导开启自动更新，由安装面板里预先勾上、可以取消的「启动前自动更新」决定，这里写死会与取消勾选后的结果对不上 */}
      {!hashMismatch && subscribe.follow !== "auto" && <p className={styles.note}>{PACK_LINK_COPY.followPromptNote}</p>}
    </>
  );
}
