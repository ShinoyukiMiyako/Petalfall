// 第三方文字（整合包作者写的名称、版本号、文件名、路径）经过滤后在界面上的说法：简体中文源表。过滤规则在 domain/third-party-text。

const AUTHORED = "作者写的名称";

export const THIRD_PARTY_COPY = {
  hidden: "已隐藏可疑内容",
  hiddenWhy: "此处文字含有微软登录地址或登录代码，已隐藏。他人提供的登录代码均为骗局。",
  /** 跟在名称后面的标签。 */
  authored: AUTHORED,
  /** 只能写纯文字的地方：隐去过冒充字样的名称，后面带上说明。 */
  authoredText: (text: string) => `${text}（${AUTHORED}）`,
  authoredWhy: "名称中冒充他人的字样已隐去。",
  /** 同上，跟在说明、更新日志这类不是名称的文字后面。 */
  authoredDescription: "作者写的说明",
  authoredDescriptionWhy: "说明中冒充他人的字样已隐去。",
  commandWhy: "此处文字提到了系统命令。请勿按他人要求运行命令。",
} as const;
