// 设置页的文案：Java 与显卡、游戏、依赖版本与插件。按界面语言选表；挑句子的逻辑与选项的取值只写这一份。

import { formatRelative } from "../../domain/format";
import { selectCopy } from "../../lib/i18n";
import type { UnresolvedVersionDto } from "../../state/disk-usage";
import * as enUS from "./game-copy.en-US";
import * as zhCN from "./game-copy.zh-CN";
import * as zhTW from "./game-copy.zh-TW";

const copy = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { JAVA_COPY, GPU_COPY, MEMORY_COPY, ISOLATION_COPY, GAME_DIR_COPY, LAUNCH_DEFAULTS_COPY, GLOBAL_BACKUPS_COPY, WORLD_BACKUP_COPY, PLUGINS_COPY } = copy;

export const NEW_INSTANCE_COPY = {
  ...copy.NEW_INSTANCE_TEXT,
  /** 默认设置取自哪个实例的前后两段；没有保存时刻时不写相对时间。 */
  source: (savedAt: number | null, now: number): { before: string; after: string } =>
    savedAt === null ? copy.NEW_INSTANCE_TEXT.sourceUnsaved : copy.NEW_INSTANCE_TEXT.sourceSaved(formatRelative(savedAt, now)),
} as const;

export const DISK_USAGE_COPY = {
  ...copy.DISK_USAGE_TEXT,
  /** 推不出用到哪些文件的一个版本：按原因挑一句，再按它是实例、依赖版本还是联接进来的写明去哪里处理。 */
  unresolvedLine: ({ id, reason, kind }: UnresolvedVersionDto): string => {
    const text = copy.DISK_USAGE_TEXT;
    const where = text.unresolvedWhere[kind];
    switch (reason) {
      case "version_json":
        return where(text.unresolvedVersionJson(id));
      case "missing_parent":
        return where(text.unresolvedMissingParent(id));
      case "files":
        return where(text.unresolvedFiles(id));
    }
  },
} as const;

/** 「自动选择」的说明：majors 是实例要求的主版本，没有实例时为空；句尾随自动下载的开关换说法。 */
export function autoJavaDesc(majors: readonly number[], autoDownload: boolean): string {
  return autoDownload ? JAVA_COPY.autoDesc.download(majors) : JAVA_COPY.autoDesc.prompt(majors);
}

/** 隔离档位在下拉里的顺序：从不隔离到全部隔离。 */
const ISOLATION_LEVELS = ["disabled", "mod_loaders_only", "non_release_only", "mod_loaders_and_non_release", "all"] as const;

export const ISOLATION_OPTIONS = ISOLATION_LEVELS.map((value) => ({ value, ...copy.ISOLATION_LEVEL[value] }));

/** 隔离档位的名称：实例设置「跟随全局」的说明行也用它，玩家照着名字能在这里的下拉中找到同名选项。 */
export function isolationLabel(value: (typeof ISOLATION_LEVELS)[number]): string {
  return copy.ISOLATION_LEVEL[value].label;
}

export const RECOMMENDED_ISOLATION = "mod_loaders_and_non_release";

/** 改隔离档位的确认框正文：换到自己文件夹的实例在前，换回共用 .minecraft 的在后，没有的那一种不写。 */
export function isolationConfirmBody(isolated: number, shared: number, saves: string): string {
  const sentences = [isolated > 0 ? ISOLATION_COPY.confirmIsolated(isolated, saves) : "", shared > 0 ? ISOLATION_COPY.confirmShared(shared) : ""].filter((sentence) => sentence !== "");
  return ISOLATION_COPY.confirmBody(sentences);
}

/** 两个下拉的常用取值；配置里是别的值（手改过配置）时把它作为额外一项列出。 */
export const KEEP_PER_WORLD_OPTIONS: readonly number[] = [3, 5, 10, 20];
export const MAX_TOTAL_GB_OPTIONS: readonly number[] = [5, 10, 20, 50, 100];

export const HIDDEN_VERSIONS_COPY = {
  ...copy.HIDDEN_VERSIONS_TEXT,
  /** 实例库里看得见、靠这个版本运行的实例，至多写出前两个的名字。 */
  usedBy: (users: readonly string[]): string => {
    if (users.length === 0) throw new Error("没有使用者时不写「使用中」");
    if (users.length === 1) return copy.HIDDEN_VERSIONS_TEXT.usedByOne(users[0]);
    if (users.length === 2) return copy.HIDDEN_VERSIONS_TEXT.usedByTwo(users[0], users[1]);
    return copy.HIDDEN_VERSIONS_TEXT.usedByMany(users[0], users[1], users.length);
  },
} as const;
