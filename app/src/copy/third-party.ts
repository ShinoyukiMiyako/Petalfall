// 第三方文字（整合包作者写的名称、版本号、文件名、路径）经过滤后在界面上的说法。过滤规则在 domain/third-party-text。

export const THIRD_PARTY_COPY = {
  hidden: "已隐藏可疑内容",
  hiddenWhy: "此处文字含有微软登录地址或登录代码，已隐藏。他人提供的登录代码均为骗局。",
  authored: "作者写的名称",
  authoredWhy: "名称中冒充他人的字样已隐去。",
  commandWhy: "此处文字提到了系统命令。请勿按他人要求运行命令。",
  /** 冒充性字样逐字换成它。 */
  mask: "＊",
} as const;
