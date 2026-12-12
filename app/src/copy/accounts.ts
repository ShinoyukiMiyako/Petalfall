// 账户与登录的文案：账户类型、微软登录、外置登录与没有账户时的引导。

import { formatElapsed } from "../domain/format";
import type { AccountKind } from "../domain/types";
import { APP_NAME } from "../lib/app-info";
import { APP_NOT_APPROVED, MSA_CLIENT_ID_MISSING } from "./session";

export function accountKindLabel(kind: AccountKind, authServer: string | null): string {
  if (kind === "microsoft") return "微软账户";
  if (kind === "offline") return "离线账户";
  if (authServer === null) throw new Error("外置登录账户缺少服务器名");
  return `外置登录 · ${authServer}`;
}

// ---------------------------------------------------------------- 登录

export const MICROSOFT_LOGIN_COPY = {
  fetching: "正在向微软获取登录代码…",
  stepOpen: "打开验证页面",
  copyLink: "复制链接",
  stepCode: "输入下方的代码",
  copyAndOpen: "复制并打开网页",
  waiting: "正在等待在浏览器中完成登录…",
  expiresIn: (remainingMs: number) => `${formatElapsed(remainingMs)} 后过期`,
  expired: "代码已过期",
  reacquire: "重新获取代码",
  success: (name: string) => `已登录 ${name}`,
  updated: (name: string) => `已更新 ${name} 的登录`,
  setCurrent: "已设为当前账户",
  done: "完成",
  cancel: "取消",
} as const;

/** 前端判定的失败：发起登录后 15 s 内没收到设备码。 */
export const DEVICE_CODE_TIMEOUT_CODE = "device_code_timeout";

export type LoginFailureActionKind = "retry" | "open_xbox" | "use_offline" | "copy_error" | "close" | "open_client_id_settings";

export interface LoginFailureAction {
  kind: LoginFailureActionKind;
  label: string;
}

export interface LoginFailureCopy {
  title: string;
  body: string | null;
  primary: LoginFailureAction | null;
  secondary: LoginFailureAction | null;
  /** 没有主按钮：初始焦点落在「关闭」上。 */
  closeOnly: boolean;
}

const LOGIN_RETRY: LoginFailureAction = { kind: "retry", label: "重试" };

function xerrOf(detail: unknown): number | null {
  if (typeof detail !== "object" || detail === null) return null;
  const value = (detail as Record<string, unknown>).xerr;
  return typeof value === "number" ? value : null;
}

/** 微软登录失败对照：code 取后端账户错误枚举名；其余一律「微软登录失败」+ 原文与错误码。 */
export function microsoftLoginFailure(code: string, message: string, detail: unknown): LoginFailureCopy {
  const plain = (title: string, body: string | null, primary: LoginFailureAction | null, secondary: LoginFailureAction | null = null) => ({
    title,
    body,
    primary,
    secondary,
    closeOnly: primary === null,
  });
  switch (code) {
    case DEVICE_CODE_TIMEOUT_CODE:
      return plain("无法连接微软登录服务", null, LOGIN_RETRY);
    case "DeviceCodeExpired":
      return plain("代码已过期", "请重新获取代码后重试。", { kind: "retry", label: "重新获取代码" });
    case "AuthorizationDeclined":
      return plain("授权被拒绝", "已在浏览器中拒绝此次登录。", { kind: "retry", label: "重新登录" });
    case "Http":
      return plain("网络连接失败", "请检查网络后重试。", LOGIN_RETRY);
    case "XstsNoXboxAccount":
      return plain(
        "尚未创建 Xbox 档案",
        "此微软账户尚未创建 Xbox 档案。请先在浏览器中登录一次 xbox.com，然后重试。",
        LOGIN_RETRY,
        { kind: "open_xbox", label: "打开 xbox.com" },
      );
    case "XstsChildAccount":
      return plain("未成年账户需要家长许可", "请家庭组管理员在 Microsoft 家庭中将此账户加入家庭组，然后重试。", LOGIN_RETRY);
    case "XstsRegionUnavailable":
      return plain("所在地区不支持 Xbox Live", "此账户所在的国家或地区无法使用 Xbox Live 服务。", null);
    case "XstsAdultVerificationRequired": {
      const xerr = xerrOf(detail);
      const suffix = xerr === null ? "" : `（XErr ${xerr}）`;
      return plain("需要完成成人身份验证", `请先在 Xbox 官网完成身份验证，然后重试${suffix}。`, LOGIN_RETRY);
    }
    case "XstsBanned":
      return plain("此 Xbox 账户已被封禁", "无法使用该账户登录 Minecraft（XErr 2148916227）。", null);
    case "MinecraftProfileNotFound":
      return plain(
        "此账户没有 Minecraft",
        "未找到 Minecraft Java 版的购买记录或游戏档案。如已购买，请先在官方启动器中创建一次档案。",
        LOGIN_RETRY,
        { kind: "use_offline", label: "改用离线账户" },
      );
    case "ServiceUnavailable":
      return plain("微软登录服务暂时不可用", "微软服务出现故障，并非账户或网络问题。请稍后重试。", LOGIN_RETRY);
    // 不给「重试」：同一个 client_id 重试只会得到同样的结果
    case "AppNotApproved":
      return plain(APP_NOT_APPROVED.title, APP_NOT_APPROVED.body, { kind: "open_client_id_settings", label: APP_NOT_APPROVED.fixLabel }, { kind: "copy_error", label: "复制错误信息" });
    // 同上不给「重试」：填上 client_id 之前结果不会变
    case "MsaClientIdMissing":
      return plain(MSA_CLIENT_ID_MISSING.title, MSA_CLIENT_ID_MISSING.body, { kind: "open_client_id_settings", label: MSA_CLIENT_ID_MISSING.fixLabel });
    default:
      return plain("微软登录失败", `${message}（${code}）`, LOGIN_RETRY, { kind: "copy_error", label: "复制错误信息" });
  }
}

/**
 * 首次启动向导期间主界面没挂上，「打开设置」去不了设置页：主次按钮里都去掉它，正文补一句先走完向导。
 * 没有这个动作的失败原样返回。
 */
export function withoutSettingsAction(copy: LoginFailureCopy): LoginFailureCopy {
  const opensSettings = (action: LoginFailureAction | null) => action !== null && action.kind === "open_client_id_settings";
  if (!opensSettings(copy.primary) && !opensSettings(copy.secondary)) return copy;
  const hint = "请先完成向导，再到设置中填写或更换。";
  const primary = opensSettings(copy.primary) ? null : copy.primary;
  return {
    ...copy,
    body: copy.body === null ? hint : `${copy.body}${hint}`,
    primary,
    secondary: opensSettings(copy.secondary) ? null : copy.secondary,
    closeOnly: primary === null,
  };
}

export const LITTLESKIN_API = "https://littleskin.cn/api/yggdrasil";

export const AUTHLIB_COPY = {
  title: "添加外置登录账户",
  serverLabel: "认证服务器地址",
  serverPlaceholder: `例如 ${LITTLESKIN_API}`,
  preset: "LittleSkin",
  httpWarning: "此地址未使用 https，密码将以明文传输",
  next: "下一步",
  unreachable: { title: "无法连接此地址", body: "请检查地址是否正确，或稍后重试。" },
  notYggdrasil: { title: "此地址不是外置登录服务器", body: "需要支持 authlib-injector 的认证服务器地址。皮肤站的说明页中通常会提供该地址。" },
  serverDown: { title: "此服务器暂时不可用", body: "服务器出现故障，地址填写无误。请稍后重试。" },
  loginServiceDown: { title: "登录服务暂时不可用", body: "服务器出现故障，并非账户或密码问题。请稍后重试。" },
  username: "邮箱或用户名",
  password: "密码",
  passwordNote: `密码只用于此次登录，${APP_NAME}不会保存`,
  login: "登录",
  badCredentials: "账户或密码不正确",
  network: "网络连接失败",
  retry: "重试",
  pickProfile: "使用此角色",
  noProfile: { title: "此账户下暂无角色", body: "请先在皮肤站中创建一个角色，然后再登录。" },
} as const;

export const NO_ACCOUNT_COPY = {
  title: "暂无账户",
  body: "启动游戏需要一个账户。正版玩家请添加微软账户，单人游戏或离线服务器可使用离线账户。",
  addOffline: "添加离线账户",
  addMicrosoft: "添加微软账户",
} as const;
