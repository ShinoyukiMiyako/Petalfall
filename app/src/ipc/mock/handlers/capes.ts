import type { AccountDto } from "../../accounts";
import type { CapeChangeDto, CapeDraftDto, OwnedCapeDto } from "../../capes";
import { IpcError } from "../../errors";
import type { SkinUploadOptionsDto } from "../../skins";
import type { MockArgs, MockHandlers } from "../types";
import { hasMockAccount, mockCredentialAccount } from "./accounts";
import { sha1Hex } from "./art";
import { MOCK_RATE_LIMITED_MARK, handlers as skinHandlers } from "./skins";

// 浏览器里没有材质协议，拥有的披风的预览一律为 null，草稿只记路径；图片内容一概不读，靠文件名约定看到尺寸不对、
// 限流这些失败态。外置能不能传披风照换皮肤假后端的 skin_upload_options 回答。

/** 正版假账户拥有的两件披风。 */
const OWNED: readonly { id: string; alias: string }[] = [
  { id: "mock-cape-migrator", alias: "Migrator" },
  { id: "mock-cape-cherry", alias: "Cherry Blossom" },
];

/** 正版账户 -> 启用的那件的 id，null 为不显示；没登记过的账户启用第一件。 */
let active = new Map<string, string | null>();
/** 草稿键 -> 选的路径。 */
let drafts = new Map<string, string>();

function stringArg(args: MockArgs, key: string, cmd: string): string {
  const value = args[key];
  // 缺参数是 Tauri 自己的参数错误，到前端是纯字符串，归一后为 unknown。
  if (typeof value !== "string") throw new IpcError("unknown", `invalid args \`${key}\` for command \`${cmd}\`: missing required key ${key}`);
  return value;
}

function invalid(field: string, reason: string, message: string, extra: Record<string, unknown> = {}): IpcError {
  return new IpcError("invalid_argument", message, { field, reason, ...extra });
}

function fileName(path: string): string {
  return path.slice(Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1);
}

/**
 * 与后端同一先后：账户不存在报 AccountNotFound；离线账户报 offline；正版、外置对不上命令报 unsupported_account；
 * 最后才看登录是否已失效。
 */
function capeAccount(uuid: string, kind: "microsoft" | "authlib_injector"): AccountDto {
  if (!hasMockAccount(uuid)) throw new IpcError("AccountNotFound", `账户不存在: ${uuid}`, { uuid });
  const account = mockCredentialAccount(uuid);
  if (account === undefined) throw invalid("accountUuid", "offline", "离线账户不能更换皮肤", { uuid });
  if (account.account_type !== kind) {
    const message = kind === "microsoft" ? "外置登录账户的披风只能上传或清除" : "正版账户的披风只能在已拥有的披风里切换";
    throw invalid("accountUuid", "unsupported_account", message);
  }
  if (account.status === "expired") throw invalid("accountUuid", "expired", "账户登录已失效，请重新登录后再更换皮肤", { uuid });
  return account;
}

function activeOf(uuid: string): string | null {
  const chosen = active.get(uuid);
  return chosen === undefined ? OWNED[0].id : chosen;
}

const done = (): CapeChangeDto => ({ notes: [] });

export const handlers: MockHandlers = {
  list_owned_capes: (args): OwnedCapeDto[] => {
    const uuid = stringArg(args, "accountUuid", "list_owned_capes");
    capeAccount(uuid, "microsoft");
    const current = activeOf(uuid);
    return OWNED.map((cape) => ({ id: cape.id, alias: cape.alias, active: cape.id === current, preview: null }));
  },

  set_cape: (args): CapeChangeDto => {
    const uuid = stringArg(args, "accountUuid", "set_cape");
    const capeId = args.capeId;
    if (capeId !== null && typeof capeId !== "string") {
      throw new IpcError("unknown", `invalid args \`capeId\` for command \`set_cape\`: invalid type: ${typeof capeId}, expected a string or null`);
    }
    capeAccount(uuid, "microsoft");
    if (capeId !== null && !OWNED.some((cape) => cape.id === capeId)) {
      throw new IpcError("TextureRejected", "皮肤服务拒绝了这次更换（HTTP 400）：profile does not own cape", {
        status: 400,
        error: null,
        error_message: "profile does not own cape",
      });
    }
    active.set(uuid, capeId);
    return done();
  },

  prepare_cape_file: async (args): Promise<CapeDraftDto> => {
    const path = stringArg(args, "path", "prepare_cape_file");
    if (!/^([A-Za-z]:[\\/]|\\\\|\/)/.test(path)) throw invalid("path", "not_absolute", `图片路径须是绝对路径：${path}`);
    const name = fileName(path);
    if (!name.toLowerCase().endsWith(".png")) throw invalid("path", "unsupported_format", `披风只支持 PNG 图片：${path}`);
    const size = name.includes("64x64") ? { width: 64, height: 64 } : name.includes("128") ? { width: 128, height: 64 } : null;
    if (size !== null) {
      throw invalid("path", "bad_size", `披风尺寸为 ${size.width}x${size.height}，只支持 64x32：${path}`, size);
    }
    const key = await sha1Hex(path);
    drafts.set(key, path);
    return { key };
  },

  upload_cape: (args): CapeChangeDto => {
    const uuid = stringArg(args, "accountUuid", "upload_cape");
    const draftKey = stringArg(args, "draftKey", "upload_cape");
    // 与后端同一先后：草稿在命令层先查，账户随后
    const path = drafts.get(draftKey);
    if (path === undefined) throw invalid("draftKey", "unknown_draft", "所选图片已失效，请重新选择图片");
    capeAccount(uuid, "authlib_injector");
    const options = skinHandlers.skin_upload_options({ accountUuid: uuid }) as SkinUploadOptionsDto;
    // 后端原文带产品名；ipc/ 引不到品牌常量，假后端的原文略去它
    if (!options.cape) throw new IpcError("TextureUploadNotAllowed", "验证服务器不允许上传披风", { texture: "cape" });
    if (path.includes(MOCK_RATE_LIMITED_MARK)) {
      throw new IpcError("RateLimited", "更换披风的请求过于频繁，服务器暂时拒绝，请稍后重试", { step: "更换披风", retry_after: 90 });
    }
    return done();
  },

  reset_cape: (args): CapeChangeDto => {
    capeAccount(stringArg(args, "accountUuid", "reset_cape"), "authlib_injector");
    return done();
  },
};

export function reset(): void {
  active = new Map();
  drafts = new Map();
}
