// 披风的查询：正版账户拥有的披风。换披风的动作在 state/skin-change，与换皮肤共用限流冷却与分流。

import { useEffect } from "react";
import { listOwnedCapes, type OwnedCapeDto } from "../../ipc/capes";
import { asSkinServiceError } from "../errors";
import { resources, useResource, type ResourceResult } from "../resource";

export type { CapeInfoDto } from "../../ipc/art";
export type { OwnedCapeDto } from "../../ipc/capes";

export function capesKey(accountUuid: string): string {
  return `capes:${accountUuid}`;
}

/**
 * capes:<uuid> —— 正版账户拥有的披风：读一次档案，不写回账户；换披风成功后失效重取。accountUuid 为 null 时不请求。
 * 每次挂上都向服务器现查：上次打开弹窗读过的列表还留在缓存里时先给它、后台重读，账户在别处换过披风也能看到。
 */
export function useOwnedCapes(accountUuid: string | null): ResourceResult<OwnedCapeDto[]> {
  const key = accountUuid === null ? null : capesKey(accountUuid);
  const owned = useResource(key, () => {
    if (accountUuid === null) throw new Error("未启用的查询不应发出请求");
    return listOwnedCapes(accountUuid).catch((error: unknown) => {
      throw asSkinServiceError(error);
    });
  });
  // 订阅先于这个 effect 建好：首次挂上时条目还在 loading，订阅本身就会去取，这里只管缓存里已有的那份
  useEffect(() => {
    if (key !== null && resources.snapshot(key).status === "ready") resources.refresh(key);
  }, [key]);
  return owned;
}
