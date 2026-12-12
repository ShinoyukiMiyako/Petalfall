// 新建实例流程的文案：按界面语言选表；挑句子的逻辑只写这一份。

import { selectCopy } from "../../lib/i18n";
import type { StarterMissingDto } from "../../state/queries/starter";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

export const { STEP_LABEL, RELEASE_TYPE_LABEL, LOADER_DESCRIPTION, CREATE_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

/** 开局 Mod 缺项的说明：没有这个版本的、平台上已经找不到的各一行，都不会装上；没有缺项时为空。 */
export function starterMissingLines(missing: readonly Pick<StarterMissingDto, "name" | "reason">[], mcVersion: string): string[] {
  const { missingVersion, missingProject } = CREATE_COPY.confirm.starter;
  const namesOf = (reason: StarterMissingDto["reason"]) => missing.filter((m) => m.reason === reason).map((m) => m.name);
  const noVersion = namesOf("no_version");
  const notFound = namesOf("not_found");
  return [...(noVersion.length === 0 ? [] : [missingVersion(noVersion, mcVersion)]), ...(notFound.length === 0 ? [] : [missingProject(notFound)])];
}
