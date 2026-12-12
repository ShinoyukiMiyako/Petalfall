// 落位判定对不上或拿不准的原因（简体中文，源表）。每条是一句不带句号的话：单独成行，也接在「……只是可能可行：」后面。
// 按种类挑句子的逻辑在 compat-reasons.ts。

export const COMPAT_REASON_COPY = {
  noModLoader: "该实例未安装 Mod 加载器",
  /** needed 是这个版本支持的加载器，任有其一即可；installed 是实例里装着的。 */
  loaderMismatch: (needed: readonly string[], installed: readonly string[]) => `需要 ${needed.join("/")}，该实例安装的是 ${installed.join("/")}`,
  gameVersionMismatch: (mcVersion: string) => `不支持 MC ${mcVersion}`,
  /** 工程一个版本都没有。 */
  noVersions: "该工程暂无可用版本",
  loadersUnlisted: "平台未标注此版本支持的加载器",
  gameVersionsUnlisted: "平台未标注此版本支持的 MC 版本",
  instanceVersionUnknown: "未能识别该实例基于的 MC 版本，无法确认是否适配",
} as const;
