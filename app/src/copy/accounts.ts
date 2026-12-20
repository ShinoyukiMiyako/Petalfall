// 账户与登录的文案：账户类型、微软登录、外置登录与没有账户时的引导。按界面语言选表；挑句子的逻辑只写这一份。

import type { AccountKind } from "../domain/types";
import { selectCopy } from "../lib/i18n";
import * as enUS from "./accounts.en-US";
import * as zhCN from "./accounts.zh-CN";
import * as zhTW from "./accounts.zh-TW";
import { APP_NOT_APPROVED, MSA_CLIENT_ID_MISSING } from "./session";

const tables = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { MICROSOFT_LOGIN_COPY, AUTHLIB_COPY, NO_ACCOUNT_COPY, SKIN_DIALOG_SHORTCUT } = tables;

const { ACCOUNT_KIND_COPY, MICROSOFT_FAILURE_COPY: FAILURE } = tables;

export function accountKindLabel(kind: AccountKind, authServer: string | null): string {
  if (kind !== "authlib") return ACCOUNT_KIND_COPY[kind];
  if (authServer === null) throw new Error("外置登录账户缺少服务器名");
  return ACCOUNT_KIND_COPY.authlib(authServer);
}

// ---------------------------------------------------------------- 登录

/** 前端判定的失败：发起登录后 15 s 内没收到设备码。 */
export const DEVICE_CODE_TIMEOUT_CODE = "device_code_timeout";

export type LoginFailureActionKind = "retry" | "use_offline" | "copy_error" | "close" | "open_client_id_settings";

export interface LoginFailureAction {
  kind: LoginFailureActionKind;
  label: string;
}

/** 要到网页上处理的失败：打开对应网页的按钮。 */
export interface LoginFailurePage {
  url: string;
  label: string;
}

export interface LoginFailureCopy {
  title: string;
  body: string | null;
  primary: LoginFailureAction | null;
  secondary: LoginFailureAction | null;
  page: LoginFailurePage | null;
  /** 没有主按钮：初始焦点落在「关闭」上。 */
  closeOnly: boolean;
}

const LOGIN_RETRY: LoginFailureAction = { kind: "retry", label: FAILURE.action.retry };
const COPY_ERROR: LoginFailureAction = { kind: "copy_error", label: FAILURE.action.copyError };

/** 各种失败该去的官方网页。都不带地区，网站按浏览器语言自己跳。 */
const FAILURE_PAGE = {
  xbox: { url: "https://www.xbox.com", label: FAILURE.action.openXbox },
  // Microsoft 支持「将成员添加到家庭组」给出的入口
  family: { url: "https://account.microsoft.com/family", label: FAILURE.action.openFamily },
  // Xbox 支持对错误 0x8015DC0C（即 XErr 2148916236）给出的年龄验证入口
  ageVerification: { url: "https://aka.ms/XboxAgeVerification", label: FAILURE.action.openXboxSite },
  // Minecraft 帮助中心对「已购买却没有 Java 版档案」给出的设置档案名称页
  javaProfile: { url: "https://www.minecraft.net/msaprofile/mygames/editprofile", label: FAILURE.action.openMinecraftSite },
} as const satisfies Readonly<Record<string, LoginFailurePage>>;

function xerrOf(detail: unknown): number | null {
  if (typeof detail !== "object" || detail === null) return null;
  const value = (detail as Record<string, unknown>).xerr;
  return typeof value === "number" ? value : null;
}

/**
 * 微软登录失败对照：code 取后端账户错误枚举名；其余一律「微软登录失败」+ 原文与错误码。
 * message 由调用方经 state/errors 的 errorRecordText 取，跟着界面语言走。
 */
export function microsoftLoginFailure(code: string, message: string, detail: unknown): LoginFailureCopy {
  const card = (
    text: { title: string; body: string | null },
    primary: LoginFailureAction | null,
    secondary: LoginFailureAction | null = null,
    page: LoginFailurePage | null = null,
  ): LoginFailureCopy => ({
    title: text.title,
    body: text.body,
    primary,
    secondary,
    page,
    closeOnly: primary === null,
  });
  switch (code) {
    case DEVICE_CODE_TIMEOUT_CODE:
      return card({ title: FAILURE.unreachable.title, body: null }, LOGIN_RETRY);
    case "DeviceCodeExpired":
      return card(FAILURE.codeExpired, { kind: "retry", label: FAILURE.action.reacquire });
    case "AuthorizationDeclined":
      return card(FAILURE.declined, { kind: "retry", label: FAILURE.action.signInAgain });
    case "Http":
      return card(FAILURE.network, LOGIN_RETRY);
    case "XstsNoXboxAccount":
      return card(FAILURE.noXboxAccount, LOGIN_RETRY, null, FAILURE_PAGE.xbox);
    case "XstsChildAccount":
      return card(FAILURE.childAccount, LOGIN_RETRY, null, FAILURE_PAGE.family);
    case "XstsRegionUnavailable":
      return card(FAILURE.regionUnavailable, null);
    case "XstsAdultVerificationRequired":
      return card({ title: FAILURE.adultVerification.title, body: FAILURE.adultVerification.body(xerrOf(detail)) }, LOGIN_RETRY, null, FAILURE_PAGE.ageVerification);
    case "XstsBanned":
      return card(FAILURE.banned, null);
    case "MinecraftProfileNotFound":
      return card(FAILURE.noMinecraft, LOGIN_RETRY, { kind: "use_offline", label: FAILURE.action.useOffline }, FAILURE_PAGE.javaProfile);
    case "ServiceUnavailable":
      return card(FAILURE.serviceUnavailable, LOGIN_RETRY);
    // 不给「重试」：同一个 client_id 重试只会得到同样的结果
    case "AppNotApproved":
      return card(APP_NOT_APPROVED, { kind: "open_client_id_settings", label: APP_NOT_APPROVED.fixLabel }, COPY_ERROR);
    // 同上不给「重试」：填上 client_id 之前结果不会变
    case "MsaClientIdMissing":
      return card(MSA_CLIENT_ID_MISSING, { kind: "open_client_id_settings", label: MSA_CLIENT_ID_MISSING.fixLabel });
    default:
      return card({ title: FAILURE.other.title, body: FAILURE.other.body(message, code) }, LOGIN_RETRY, COPY_ERROR);
  }
}

/**
 * 首次启动向导期间主界面没挂上，「打开设置」去不了设置页：主次按钮里都去掉它，正文补一句先走完向导。
 * 没有这个动作的失败原样返回。
 */
export function withoutSettingsAction(copy: LoginFailureCopy): LoginFailureCopy {
  const opensSettings = (action: LoginFailureAction | null) => action !== null && action.kind === "open_client_id_settings";
  if (!opensSettings(copy.primary) && !opensSettings(copy.secondary)) return copy;
  const primary = opensSettings(copy.primary) ? null : copy.primary;
  return {
    ...copy,
    body: FAILURE.finishSetupFirst(copy.body),
    primary,
    secondary: opensSettings(copy.secondary) ? null : copy.secondary,
    closeOnly: primary === null,
  };
}

export const LITTLESKIN_API = "https://littleskin.cn/api/yggdrasil";
