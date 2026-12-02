import type { SkinModel } from "../../art";
import { IpcError } from "../../errors";
import type { PreviousSkinDto, SkinChangeDto, SkinDraftDto, SkinFormat, SkinUploadOptionsDto } from "../../skins";
import type { MockArgs, MockHandlers } from "../types";
import { fallbackSkin } from "./art";
import { hasMockAccount, mockCredentialAccount } from "./accounts";

// 浏览器里没有材质协议，草稿只记路径与格式，预览取图照样失败、立绘画人偶，这是预期。草稿与「上一张」与后端一样只在内存，
// 不持久化。图片内容一概不读，靠文件名约定看到各种失败态。

/** 约定的魔法主机前缀：外置账户的验证服务器主机以它开头时，服务器不允许从启动器上传任何材质。 */
export const MOCK_NO_UPLOAD_HOST_PREFIX = "no-upload.";
/** 约定的魔法路径片段：草稿路径含它时上传撞上限流。 */
export const MOCK_RATE_LIMITED_MARK = "ratelimit";

interface MockDraft {
  path: string;
  format: SkinFormat;
}

/** 草稿键 -> 草稿。 */
let drafts = new Map<string, MockDraft>();
/** 账户 -> 它在假后端上最近一次上传的草稿键与体型；恢复默认后删掉。 */
let uploaded = new Map<string, { key: string; model: SkinModel }>();

async function sha1Hex(text: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-1", new TextEncoder().encode(text));
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

function stringArg(args: MockArgs, key: string, cmd: string): string {
  const value = args[key];
  // 缺参数是 Tauri 自己的参数错误，到前端是纯字符串，归一后为 unknown。
  if (typeof value !== "string") throw new IpcError("unknown", `invalid args \`${key}\` for command \`${cmd}\`: missing required key ${key}`);
  return value;
}

function modelArg(args: MockArgs, cmd: string): SkinModel {
  const value = args.model;
  if (value !== "wide" && value !== "slim") {
    throw new IpcError("unknown", `invalid args \`model\` for command \`${cmd}\`: unknown variant \`${String(value)}\`, expected \`wide\` or \`slim\``);
  }
  return value;
}

function invalid(field: string, reason: string, message: string, extra: Record<string, unknown> = {}): IpcError {
  return new IpcError("invalid_argument", message, { field, reason, ...extra });
}

function fileName(path: string): string {
  return path.slice(Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1);
}

/** 与后端同一套账户校验：不存在报 AccountNotFound，离线与已失效报 invalid_argument；通过时给凭据账户的记录。 */
function changeableAccount(uuid: string) {
  if (!hasMockAccount(uuid)) throw new IpcError("AccountNotFound", `账户不存在: ${uuid}`, { uuid });
  const account = mockCredentialAccount(uuid);
  if (account === undefined) throw invalid("accountUuid", "offline", "离线账户不能更换皮肤", { uuid });
  if (account.status === "expired") throw invalid("accountUuid", "expired", "账户登录已失效，请重新登录后再更换皮肤", { uuid });
  return account;
}

function uploadOptions(uuid: string): SkinUploadOptionsDto {
  const account = changeableAccount(uuid);
  if (account.account_type === "microsoft") return { skin: true, cape: false };
  if (account.server_url === null) throw new Error(`mock 里的外置账户 ${uuid} 没有服务器地址`);
  const blocked = new URL(account.server_url).hostname.startsWith(MOCK_NO_UPLOAD_HOST_PREFIX);
  return blocked ? { skin: false, cape: false } : { skin: true, cape: true };
}

/** 换之前的那一张：这个账户在假后端上传过就是它，否则是「之前没有皮肤」。 */
function previousOf(uuid: string): PreviousSkinDto {
  const last = uploaded.get(uuid);
  return last === undefined ? { kind: "default" } : { kind: "skin", key: last.key, model: last.model };
}

export const handlers: MockHandlers = {
  prepare_skin_file: async (args): Promise<SkinDraftDto> => {
    const path = stringArg(args, "path", "prepare_skin_file");
    if (!/^([A-Za-z]:[\\/]|\\\\|\/)/.test(path)) throw invalid("path", "not_absolute", `图片路径须是绝对路径：${path}`);
    const name = fileName(path);
    if (!name.toLowerCase().endsWith(".png")) throw invalid("path", "unsupported_format", `皮肤只支持 PNG 图片：${path}`);
    if (name.includes("128")) {
      throw invalid("path", "bad_size", `皮肤尺寸为 128x128，只支持 64x64 或 64x32：${path}`, { width: 128, height: 128 });
    }
    const format: SkinFormat = name.includes("64x32") ? "legacy" : "modern";
    const key = await sha1Hex(path);
    drafts.set(key, { path, format });
    return { key, format, suggested_model: format === "modern" && name.includes("slim") ? "slim" : "wide", hat: true };
  },

  skin_upload_options: (args) => uploadOptions(stringArg(args, "accountUuid", "skin_upload_options")),

  upload_skin: (args): SkinChangeDto => {
    const uuid = stringArg(args, "accountUuid", "upload_skin");
    const draftKey = stringArg(args, "draftKey", "upload_skin");
    const model = modelArg(args, "upload_skin");
    const options = uploadOptions(uuid);
    const draft = drafts.get(draftKey);
    if (draft === undefined) throw invalid("draftKey", "unknown_draft", `皮肤草稿 ${draftKey} 不存在或已失效，请重新选择图片`);
    if (draft.format === "legacy" && model === "slim") throw invalid("model", "slim_needs_modern", "64x32 的旧格式皮肤只支持宽臂");
    // 后端原文带产品名；ipc/ 引不到品牌常量，假后端的原文略去它
    if (!options.skin) throw new IpcError("TextureUploadNotAllowed", "验证服务器不允许上传皮肤", { texture: "skin" });
    if (draft.path.includes(MOCK_RATE_LIMITED_MARK)) {
      throw new IpcError("RateLimited", "更换皮肤的请求过于频繁，服务器暂时拒绝，请稍后重试", { step: "更换皮肤", retry_after: 90 });
    }
    const previous = previousOf(uuid);
    uploaded.set(uuid, { key: draftKey, model });
    return { skin: fallbackSkin(uuid), previous, notes: [] };
  },

  reset_skin: (args): SkinChangeDto => {
    const uuid = stringArg(args, "accountUuid", "reset_skin");
    changeableAccount(uuid);
    const previous = previousOf(uuid);
    uploaded.delete(uuid);
    return { skin: fallbackSkin(uuid), previous, notes: [] };
  },
};

export function reset(): void {
  drafts = new Map();
  uploaded = new Map();
}
