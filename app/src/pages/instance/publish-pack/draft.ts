import { taskFailureReason } from "../../../copy/flows";
import { errorRecord, errorText } from "../../../state/errors";
import {
  PACK_SIGNED_ERROR,
  type PublishFileDto,
  type PublishGroupArg,
  type PublishOptionsArg,
  type PublishPreviewDto,
  type PublisherDto,
  type SignedServerDto,
  type SyncPolicy,
} from "../../../state/queries/pack-publish";
import { PUBLISH_COPY } from "../publish-copy";

const PACK_ID_RE = /^[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$/;

export interface PublishDraft {
  packId: string;
  name: string;
  summary: string;
  homepage: string;
  manifestUrl: string;
  filesBase: string;
  include: ReadonlySet<string>;
  policies: Readonly<Record<string, SyncPolicy>>;
  groups: readonly PublishGroupArg[];
  fileGroups: Readonly<Record<string, string>>;
  servers: readonly SignedServerDto[];
  version: string;
  notes: string;
  validDaysEnabled: boolean;
  validDays: string;
  retired: boolean;
  movedTo: string;
  memoryMb: string;
  javaMajor: string;
  selfHostAll: boolean;
}

/** 从实例名推导合法的默认 pack_id；含非 ASCII 字符导致为空时退回 server-pack。 */
export function suggestPackId(name: string): string {
  const slug = name
    .toLowerCase()
    .replace(/[^a-z0-9-]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 64)
    .replace(/-+$/g, "");
  return PACK_ID_RE.test(slug) ? slug : "server-pack";
}

export function validatePackId(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed === "") return PUBLISH_COPY.validation.needPackId;
  if (!PACK_ID_RE.test(trimmed)) return PUBLISH_COPY.validation.badPackId;
  return null;
}

function parseHttpUrl(raw: string): URL | null {
  try {
    const url = new URL(raw);
    if (url.protocol !== "http:" && url.protocol !== "https:") return null;
    if (url.username !== "" || url.password !== "") return null;
    return url;
  } catch {
    return null;
  }
}

// 末尾只有一个「#」或「?」时 hash 与 search 都是空串，后端的 Url 却算作带有片段或查询参数，所以看序列化后的整个地址。
function hasFragment(url: URL): boolean {
  return url.href.includes("#");
}

function hasQueryOrFragment(url: URL): boolean {
  return /[?#]/.test(url.href);
}

export function validateManifestUrl(raw: string): string | null {
  const trimmed = raw.trim();
  if (trimmed === "") return PUBLISH_COPY.validation.needManifestUrl;
  const url = parseHttpUrl(trimmed);
  if (url !== null && hasFragment(url)) return PUBLISH_COPY.validation.manifestUrlFragment;
  if (url === null || url.pathname.endsWith("/")) return PUBLISH_COPY.validation.badManifestUrl;
  return null;
}

export function validateFilesBaseUrl(raw: string, manifestUrl: string): string | null {
  const trimmed = raw.trim();
  if (trimmed === "") return null;
  const url = parseHttpUrl(trimmed);
  if (url !== null && hasQueryOrFragment(url)) return PUBLISH_COPY.validation.filesBaseQueryOrFragment;
  if (url === null || !url.pathname.endsWith("/")) return PUBLISH_COPY.validation.badFilesBase;
  // 订阅端只按清单的协议决定允不允许 http，HTTPS 清单配 http 基址时玩家下不了自托管文件。
  if (url.protocol === "http:" && parseHttpUrl(manifestUrl.trim())?.protocol === "https:") return PUBLISH_COPY.validation.filesBaseNeedsHttps;
  return null;
}

export function validateOptionalUrl(raw: string, kind: "homepage" | "movedTo"): string | null {
  const trimmed = raw.trim();
  if (trimmed === "") return null;
  const url = parseHttpUrl(trimmed);
  if (url === null) return kind === "homepage" ? PUBLISH_COPY.validation.badHomepage : PUBLISH_COPY.validation.badMovedTo;
  if (kind === "movedTo" && hasFragment(url)) return PUBLISH_COPY.validation.movedToFragment;
  return null;
}

function parseOptionalInt(raw: string): number | null | "invalid" {
  const trimmed = raw.trim();
  if (trimmed === "") return null;
  if (!/^\d+$/.test(trimmed)) return "invalid";
  const value = Number.parseInt(trimmed, 10);
  return Number.isSafeInteger(value) ? value : "invalid";
}

export function validateValidDays(raw: string): string | null {
  const days = parseOptionalInt(raw);
  if (days === "invalid" || days === null || days < 1 || days > 3650) return PUBLISH_COPY.validation.badValidDays;
  return null;
}

function validateMemory(raw: string): string | null {
  const mem = parseOptionalInt(raw);
  if (mem === "invalid" || (mem !== null && (mem < 1 || mem > 262144))) return PUBLISH_COPY.validation.badMemory;
  return null;
}

function validateJavaMajor(raw: string): string | null {
  const java = parseOptionalInt(raw);
  if (java === "invalid" || (java !== null && (java < 8 || java > 64))) return PUBLISH_COPY.validation.badJava;
  return null;
}

export function initialPublishDraft(preview: PublishPreviewDto, instName: string): PublishDraft {
  const saved = preview.saved;
  const include = new Set<string>(saved !== null ? saved.include : preview.entries.filter((e) => e.included).map((e) => e.entry));
  const policies: Record<string, SyncPolicy> = {};
  for (const entry of preview.entries) {
    const savedPolicy = saved?.policies[entry.entry];
    policies[entry.entry] = savedPolicy !== undefined && entry.allowed.includes(savedPolicy) ? savedPolicy : entry.policy;
  }
  const fileGroups: Record<string, string> = {};
  if (saved !== null) {
    Object.assign(fileGroups, saved.file_groups);
  } else {
    for (const file of preview.files) {
      if (file.group !== null) fileGroups[file.path] = file.group;
    }
  }
  return {
    packId: preview.publisher?.pack_id ?? saved?.pack_id ?? suggestPackId(instName),
    name: saved?.name ?? instName,
    summary: saved?.summary ?? "",
    homepage: saved?.homepage ?? "",
    manifestUrl: saved?.manifest_url ?? preview.publisher?.manifest_url ?? "",
    filesBase: saved?.files_base ?? preview.publisher?.files_base ?? "",
    include,
    policies,
    groups: saved?.groups ?? [],
    fileGroups,
    servers: saved?.servers ?? [],
    version: saved?.version ?? "",
    notes: saved?.notes ?? "",
    validDaysEnabled: saved !== null && saved.valid_days !== null,
    validDays: saved?.valid_days !== null && saved?.valid_days !== undefined ? String(saved.valid_days) : "30",
    retired: saved?.retired ?? false,
    movedTo: saved?.moved_to ?? "",
    memoryMb: saved?.memory_mb !== null && saved?.memory_mb !== undefined ? String(saved.memory_mb) : "",
    javaMajor: saved?.java_major !== null && saved?.java_major !== undefined ? String(saved.java_major) : "",
    selfHostAll: saved?.self_host_all ?? false,
  };
}

/** 属于当前勾选目录或顶层文件的文件清单。 */
export function includedFilesOf(files: readonly PublishFileDto[], include: ReadonlySet<string>): PublishFileDto[] {
  return files.filter((file) => {
    const first = file.path.split("/")[0];
    return include.has(first) || include.has(file.path);
  });
}

/** 纳入的文件里作者不允许第三方分发的 CurseForge 文件数。 */
export function restrictedFileCount(files: readonly PublishFileDto[], include: ReadonlySet<string>, selfHostAll: boolean): number {
  if (selfHostAll) return 0;
  return includedFilesOf(files, include).filter((file) => file.restricted).length;
}

/** 文件在清单里的实际来源：选了全部自己托管时平台文件也由服主托管。 */
export function effectiveSource(file: PublishFileDto, selfHostAll: boolean): PublishFileDto["source"] {
  return selfHostAll ? "owner" : file.source;
}

/** 第一步里会校验的字段与各自所在的分页，按画面上从前到后排：首条原因取最靠前的一项。 */
export const CONFIGURE_FIELD_TAB = {
  packId: "basics",
  name: "basics",
  manifestUrl: "basics",
  filesBase: "basics",
  homepage: "basics",
  validDays: "release",
  memoryMb: "release",
  javaMajor: "release",
  movedTo: "release",
} as const satisfies Partial<Record<keyof PublishDraft, string>>;

export type ConfigureField = keyof typeof CONFIGURE_FIELD_TAB;

export const CONFIGURE_FIELDS = Object.keys(CONFIGURE_FIELD_TAB) as readonly ConfigureField[];

export interface ConfigureIssue {
  field: ConfigureField;
  tab: (typeof CONFIGURE_FIELD_TAB)[ConfigureField];
  message: string;
  /** 还空着，不是填错。 */
  missing: boolean;
}

function configureFieldError(draft: PublishDraft, field: ConfigureField): string | null {
  switch (field) {
    case "packId":
      return validatePackId(draft.packId);
    case "name":
      return draft.name.trim() === "" ? PUBLISH_COPY.validation.needName : null;
    case "manifestUrl":
      return validateManifestUrl(draft.manifestUrl);
    case "filesBase":
      return validateFilesBaseUrl(draft.filesBase, draft.manifestUrl);
    case "homepage":
      return validateOptionalUrl(draft.homepage, "homepage");
    case "validDays":
      return draft.validDaysEnabled ? validateValidDays(draft.validDays) : null;
    case "memoryMb":
      return validateMemory(draft.memoryMb);
    case "javaMajor":
      return validateJavaMajor(draft.javaMajor);
    case "movedTo":
      return validateOptionalUrl(draft.movedTo, "movedTo");
  }
}

/** 第一步表单校验：全部阻止进入下一步的原因，最靠前的在前。 */
export function configureIssues(draft: PublishDraft): ConfigureIssue[] {
  return CONFIGURE_FIELDS.flatMap((field) => {
    const message = configureFieldError(draft, field);
    return message === null ? [] : [{ field, tab: CONFIGURE_FIELD_TAB[field], message, missing: draft[field].trim() === "" }];
  });
}

/** 第一步表单校验：返回首条阻止进入下一步的原因，通过返回 null。 */
export function configureValidationError(draft: PublishDraft): string | null {
  return configureIssues(draft)[0]?.message ?? null;
}

/** 要标红的问题：填错的立即标；还空着的等改动过此项或离开过所在分页才标，刚打开时不把没填的都标红。 */
export function flaggedIssues(issues: readonly ConfigureIssue[], touched: ReadonlySet<ConfigureField>): ConfigureIssue[] {
  return issues.filter((issue) => !issue.missing || touched.has(issue.field));
}

/** 第二步主发布按钮的禁用原因：备份未导出前主按钮必须不可用。 */
export function publishSubmitReason(params: {
  publisher: PublisherDto | null;
  destination: string;
  passphrase: string;
  gameDir: string | null;
  lockReason: string | undefined;
  blocked: string | null;
}): string | undefined {
  if (params.blocked !== null) return params.blocked;
  if (params.publisher === null || !params.publisher.backup_exported) return PUBLISH_COPY.validation.needBackupExport;
  if (params.destination.trim() === "") return PUBLISH_COPY.validation.needDestination;
  if (params.passphrase === "") return PUBLISH_COPY.validation.needPassphrase;
  if (params.gameDir === null) return PUBLISH_COPY.validation.needGameDir;
  return params.lockReason;
}

export function buildPublishOptions(draft: PublishDraft, preview: PublishPreviewDto): PublishOptionsArg {
  const include = preview.entries.filter((e) => draft.include.has(e.entry)).map((e) => e.entry);
  const policies: Record<string, SyncPolicy> = {};
  for (const entry of include) {
    policies[entry] = draft.policies[entry] ?? "soft";
  }
  const groupIds = new Set(draft.groups.map((g) => g.id));
  const includedSet = new Set(include);
  const file_groups: Record<string, string> = {};
  for (const [path, gid] of Object.entries(draft.fileGroups)) {
    const first = path.split("/")[0];
    if (groupIds.has(gid) && (includedSet.has(first) || includedSet.has(path))) {
      file_groups[path] = gid;
    }
  }
  const trimOrNull = (v: string): string | null => {
    const trimmed = v.trim();
    return trimmed === "" ? null : trimmed;
  };
  const validDaysParsed = draft.validDaysEnabled ? parseOptionalInt(draft.validDays) : null;
  const memParsed = parseOptionalInt(draft.memoryMb);
  const javaParsed = parseOptionalInt(draft.javaMajor);

  return {
    pack_id: draft.packId.trim(),
    name: draft.name.trim(),
    summary: trimOrNull(draft.summary),
    homepage: trimOrNull(draft.homepage),
    manifest_url: draft.manifestUrl.trim(),
    files_base: trimOrNull(draft.filesBase),
    include,
    policies,
    groups: draft.groups.map((g) => ({
      id: g.id.trim(),
      name: g.name.trim(),
      summary: g.summary === null ? null : trimOrNull(g.summary),
      default: g.default,
    })),
    file_groups,
    servers: draft.servers.map((s) => ({ name: s.name.trim(), address: s.address.trim() })),
    version: trimOrNull(draft.version),
    notes: trimOrNull(draft.notes),
    valid_days: typeof validDaysParsed === "number" ? validDaysParsed : null,
    retired: draft.retired,
    moved_to: trimOrNull(draft.movedTo),
    memory_mb: typeof memParsed === "number" ? memParsed : null,
    java_major: typeof javaParsed === "number" ? javaParsed : null,
    self_host_all: draft.selfHostAll,
  };
}

export function friendlyErrorMessage(error: unknown): string {
  const record = errorRecord(error);
  // 任务中心对这个码说的是「请联系服主」，给订阅的玩家看；在这里报出来的是服主自己填的、选的内容，要写明是哪一项
  return record.code === PACK_SIGNED_ERROR.manifestInvalid ? errorText(error) : taskFailureReason(record);
}
