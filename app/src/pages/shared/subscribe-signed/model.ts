// 自托管签名整合包订阅确认页与重新订阅页的纯派生模型与表单状态辅助函数。

import { LOADER_NAME } from "../../../copy/flows";
import { instanceNameError } from "../../../domain/rules";
import type { SignedMode, SignedPreviewDto, SignerDto } from "../../../state/queries/pack-signed";

/**
 * 粗筛是否为自托管签名整合包订阅链接：包含 # 片段且片段中带有 petalfall-key= 键。
 * 协议、路径与公钥的完整校验仍由后端执行，此处仅用于在入口处将签名档链接分流至确认页。
 */
export function isSignedSubscriptionLink(raw: string): boolean {
  const trimmed = raw.trim();
  const hashIndex = trimmed.indexOf("#");
  if (hashIndex < 0) return false;
  const fragment = trimmed.slice(hashIndex + 1);
  return fragment.split("&").some((part) => {
    const eq = part.indexOf("=");
    return eq > 0 && part.slice(0, eq) === "petalfall-key";
  });
}

/**
 * 像服务器整合包的订阅链接、却没有 petalfall-key= 这一段：http 或 https 网址，路径以 .json 结尾。
 * 与后端认拖入链接的规则一致（app/src-tauri/src/drop.rs 的 parse_pack_link）。
 */
export function lacksSignerKey(raw: string): boolean {
  if (isSignedSubscriptionLink(raw) || !URL.canParse(raw)) return false;
  const url = new URL(raw);
  return (url.protocol === "http:" || url.protocol === "https:") && url.pathname.toLowerCase().endsWith(".json");
}

/** 首次订阅确认页的可勾选配置。 */
export interface SignedSelection {
  name: string;
  groups: string[];
  pinServers: number[];
  mode: SignedMode;
}

/** 根据预览生成默认勾选状态：可选组按 default 预选，固定服务器默认全选，更新模式默认自动。 */
export function initialSelection(preview: SignedPreviewDto): SignedSelection {
  return {
    name: preview.suggested_name,
    groups: preview.groups.filter((g) => g.default).map((g) => g.id),
    pinServers: preview.servers.map((_, index) => index),
    mode: "auto",
  };
}

/** 切换一个可选组的勾选状态，保持原顺序去重。 */
export function toggleGroup(selected: readonly string[], groupId: string): string[] {
  return selected.includes(groupId) ? selected.filter((id) => id !== groupId) : [...selected, groupId];
}

/** 切换一个固定服务器的下标勾选状态，按升序保持稳定。 */
export function toggleServer(selected: readonly number[], index: number): number[] {
  if (selected.includes(index)) return selected.filter((i) => i !== index);
  return [...selected, index].sort((a, b) => a - b);
}

/** 从 SignedPreviewDto 派生的展示摘要，供首次订阅与重新订阅共用。 */
export interface SignedSummaryModel {
  hasUnencryptedHost: boolean;
  hasLanHost: boolean;
  totalFiles: number;
  totalBytes: number;
  hasOwnerJars: boolean;
  hasRecommendation: boolean;
  loaderLabel: string;
  releaseLabel: string;
  groupNameById: ReadonlyMap<string, string>;
}

export function buildSummaryModel(preview: SignedPreviewDto): SignedSummaryModel {
  const loaderLabel = preview.loader === null ? LOADER_NAME.vanilla : `${LOADER_NAME[preview.loader.kind]} ${preview.loader.version}`;
  const releaseLabel = preview.release.version !== null ? preview.release.version : `#${preview.release.serial}`;
  return {
    hasUnencryptedHost: preview.hosts.some((h) => !h.encrypted),
    hasLanHost: preview.hosts.some((h) => h.lan),
    totalFiles: preview.platform_files.count + preview.owner_files.count,
    totalBytes: preview.platform_files.bytes + preview.owner_files.bytes,
    hasOwnerJars: preview.owner_files.jars.length > 0,
    hasRecommendation: preview.recommended.memory_mb !== null || preview.recommended.java_major !== null,
    loaderLabel,
    releaseLabel,
    groupNameById: new Map(preview.groups.map((g) => [g.id, g.name])),
  };
}

/**
 * 所选内容里依赖「自动下载受限的 CurseForge 文件」的文件数：不属于任何可选组的，加上勾选的可选组里的。
 * 与后端首次订阅时的判定口径一致，未勾选的可选组不计入。
 */
export function restrictedFilesForSelection(preview: SignedPreviewDto, selectedGroups: readonly string[]): number {
  return preview.groups.reduce((sum, group) => (selectedGroups.includes(group.id) ? sum + group.restricted_files : sum), preview.restricted_files);
}

/** 校验新实例名称（先去除首尾空格，避免前导/尾随空格绕过重名校验），合法为 null。 */
export function validateSubscribeName(name: string, existingIds: readonly string[]): string | null {
  return instanceNameError(name.trim(), existingIds);
}

/** 首次订阅主按钮是否可提交。 */
export function canConfirmSubscribe(
  preview: SignedPreviewDto | null,
  nameError: string | null,
  submitting: boolean,
  gameDir: string | null,
  loading = false,
): boolean {
  return preview !== null && nameError === null && !submitting && !loading && gameDir !== null;
}

/** 比较两把签名密钥是否不同（以公钥文本与指纹双重判断，避免只比密钥号）。 */
export function signersDiffer(oldSigner: SignerDto, nextSigner: SignerDto): boolean {
  return oldSigner.key !== nextSigner.key || oldSigner.fingerprint !== nextSigner.fingerprint;
}
