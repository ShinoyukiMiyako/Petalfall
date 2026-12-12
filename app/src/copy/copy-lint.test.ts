// 全站文案的横向检查：全部非测试源码里的中文字符串字面量与 JSX 文本，逐条过禁用词、标点与中西文混排。
// 陈列页只在开发构建出现，假后端的句子模仿的是后端，都不扫。
// 只看字面量的正文：注释、代码、模板字符串的插值都不算；插值位换成一个既非中文也非字母数字的占位符，免得误判混排。
// 给开发者看的 new Error、console 文案不是界面文字，也不算。
// 英文与繁体的译表不扫：禁用词、术语与标点规则是按简体中文写的。
// 文案表以外的中文字面量按文件数着，只许变少：新的界面文字都写进文案表。
// 另把任务失败原因认的错误码与后端码表对齐：码改了名，统一说法就会悄悄失效，界面退回后端原文而没人发现。
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { APP_NAME } from "../lib/app-info";
import { REPEATS_ON_RETRY_CODES } from "../state/tasks";
import { MOVE_INTERRUPTED_CODE, TASK_INTERRUPTED_CODE, taskFailureReason } from "./flows";
import { AUTO_FOLLOW_COPY, PACK_GATE_COPY, PACK_LINK_COPY } from "./pack-follow";

/** 插值位的占位符。 */
const HOLE = "◇";

interface Literal {
  line: number;
  text: string;
}

/** 字面量是这些调用的第一个参数：给开发者看的，到不了界面。 */
const DEVELOPER_TEXT = /(?:new Error|console\.\w+)\(\s*$/;

/** 取出源码里全部字符串字面量的正文（单引号、双引号与模板字符串，含插值里嵌套的字面量）和含中文的 JSX 文本，跳过注释与正则。 */
function stringLiterals(source: string): Literal[] {
  const found: Literal[] = [];
  let pos = 0;
  const lineAt = (index: number) => source.slice(0, index).split("\n").length;

  function quoted(quote: string): string {
    let text = "";
    for (;;) {
      if (pos >= source.length) throw new Error(`第 ${lineAt(pos)} 行的字符串没有闭合`);
      const ch = source[pos];
      if (ch === "\\") {
        text += source.slice(pos, pos + 2);
        pos += 2;
        continue;
      }
      pos += 1;
      if (ch === quote) return text;
      text += ch;
    }
  }

  function template(): string {
    let text = "";
    for (;;) {
      if (pos >= source.length) throw new Error(`第 ${lineAt(pos)} 行的模板字符串没有闭合`);
      const ch = source[pos];
      if (ch === "\\") {
        text += source.slice(pos, pos + 2);
        pos += 2;
        continue;
      }
      if (ch === "`") {
        pos += 1;
        return text;
      }
      if (ch === "$" && source[pos + 1] === "{") {
        pos += 2;
        code(true);
        text += HOLE;
        continue;
      }
      text += ch;
      pos += 1;
    }
  }

  /** 这个 / 在表达式开头：前面是运算符、括号或 return。JSX 的 /> 与 </ 不算。 */
  function startsRegex(): boolean {
    if (source[pos + 1] === ">") return false;
    const before = source.slice(0, pos).trimEnd();
    return before !== "" && !before.endsWith("<") && (/[(,=:[!&|?{]$/.test(before) || /\breturn$/.test(before));
  }

  function skipRegex(): void {
    let inClass = false;
    pos += 1;
    for (;;) {
      if (pos >= source.length) throw new Error(`第 ${lineAt(pos)} 行的正则没有闭合`);
      const ch = source[pos];
      if (ch === "\\") pos += 1;
      else if (ch === "[") inClass = true;
      else if (ch === "]") inClass = false;
      else if (ch === "/" && !inClass) {
        pos += 1;
        return;
      }
      pos += 1;
    }
  }

  function jsxTextEnd(from: number): number {
    const rest = source.slice(from).search(/[<{]/);
    if (rest < 0) throw new Error(`第 ${lineAt(from)} 行的 JSX 文本没有闭合`);
    return from + rest;
  }

  /** 读代码；untilClose 时读到与开头配对的右花括号为止（模板插值），否则读到文件尾。 */
  function code(untilClose: boolean): void {
    let depth = 0;
    while (pos < source.length) {
      const ch = source[pos];
      const next = source[pos + 1];
      if (ch === "/" && next === "/") {
        const end = source.indexOf("\n", pos);
        pos = end < 0 ? source.length : end;
        continue;
      }
      if (ch === "/" && next === "*") {
        const end = source.indexOf("*/", pos + 2);
        if (end < 0) throw new Error(`第 ${lineAt(pos)} 行的注释没有闭合`);
        pos = end + 2;
        continue;
      }
      if (ch === "/" && startsRegex()) {
        skipRegex();
        continue;
      }
      // 注释、引号与正则都整段跳过了，代码里再碰到中文就是 JSX 文本。它可能以字母、数字开头，也可能接在插值后面，从上一个标签或插值的结尾取起
      if (CJK.test(ch)) {
        const start = Math.max(source.lastIndexOf(">", pos), source.lastIndexOf("}", pos)) + 1;
        pos = jsxTextEnd(pos);
        found.push({ line: lineAt(start), text: source.slice(start, pos).trim() });
        continue;
      }
      if (ch === '"' || ch === "'" || ch === "`") {
        const start = pos;
        const forDevelopers = DEVELOPER_TEXT.test(source.slice(0, start));
        pos += 1;
        const text = ch === "`" ? template() : quoted(ch);
        if (!forDevelopers) found.push({ line: lineAt(start), text });
        continue;
      }
      if (ch === "{") depth += 1;
      if (ch === "}") {
        if (untilClose && depth === 0) {
          pos += 1;
          return;
        }
        depth -= 1;
      }
      pos += 1;
    }
    if (untilClose) throw new Error("模板插值没有闭合");
  }

  code(false);
  return found;
}

const CJK = /[㐀-鿿]/;

/** 「启动器」泛指别家或这一类软件的说法：官方与其他启动器，以及平台上作者对启动器下载的限制。 */
const LAUNCHER_GENERIC = /官方启动器|其他启动器|不允许在?启动器/g;

/** 不要用的说法（语气词、客套、空泛的结果与按钮、占位说法、错别字），以及术语表里各术语的禁用叫法。 */
const BANNED = [
  "您",
  "你",
  "请稍候",
  "请耐心等待",
  "操作成功",
  "操作失败",
  "未知错误",
  "发生错误",
  "确定",
  "OK",
  "抱歉",
  "对不起",
  "哎呀",
  "糟糕",
  "啦",
  "哦",
  "呢",
  "～",
  "！",
  "一键修复",
  "敬请期待",
  "即将推出",
  "点击这里",
  "点此",
  "帐户",
  "帐号",
  "账号",
  "登陆",
  "模组",
  "MOD",
  "Mod 加载器",
  "本启动器",
  "我们",
  "知道了",
  "回档",
  "存盘",
  "懒人包",
  "材质包",
  "纹理包",
  "光影包",
  "着色器",
  "依赖项",
  "前置库",
  "验证码",
  "授权码",
  "下载项",
  "运行内存",
  "堆内存",
  "Java 运行库",
  "崩溃分析",
  "错误报告",
  "禁用",
  "卸载",
  "拷贝",
  "撤回",
  "没有世界",
  "开始游戏",
  "关闭游戏",
  "停止游戏",
  "退出游戏",
  "强制结束",
  "修复游戏",
  "修复文件",
  "校验文件",
  "设备码",
  "模组包",
  "行为包",
  "受限文件",
  "纯净版",
  "官方版",
  "内测版",
  "存档点",
  "隔离模式",
  "版本独立",
  "独立文件夹",
  "根目录",
  "安装目录",
  "默认实例",
  "选中实例",
  "收藏",
  "置顶",
  "钉住",
  "正版账户",
  "本地账户",
  "离线模式账户",
  "皮肤站账户",
  "第三方登录",
  "统一通行证",
  "镜像站",
  "JRE",
  "JDK",
  "运行环境",
  "Java 参数",
  "控制台",
  "操作记录",
  "资源中心",
] as const;

/** 一条字面量里的标点与混排问题，每条写成「规则：片段」。 */
function punctuationIssues(text: string): string[] {
  const issues: string[] = [];
  if (text.includes("...")) issues.push("省略号用「…」");
  if (/[“”‘’]/.test(text)) issues.push("引号用直角引号");
  if (text.includes('"')) issues.push("中文里不用英文双引号");
  if (text.includes("—")) issues.push("不用破折号");
  if (new RegExp(`[0-9${HOLE}] / [0-9${HOLE}]`).test(text)) issues.push("比值两侧不空格");
  const half = /[㐀-鿿][,:;?!()]|[,:;?!(][㐀-鿿]/.exec(text);
  if (half !== null) issues.push(`中文旁用全角标点：${half[0]}`);
  // 日期是例外：「2026年10月30日」不加空格
  const mixed = /[㐀-鿿][A-Za-z0-9]|[A-Za-z0-9][㐀-鿿]/g;
  for (const m of text.matchAll(mixed)) {
    if (/^[0-9][年月日]$|^[年月日][0-9]$/.test(m[0])) continue;
    issues.push(`中西文之间加空格：${m[0]}`);
  }
  // 间隔号与箭头两侧本来就空一格，紧挨的直角引号不算
  for (const m of text.matchAll(/ [，。：；？、（）「」『』]|[，。：；？、（）「」『』] /g)) {
    const at = m.index;
    const around = text.slice(Math.max(0, at - 1), at + 3);
    if (/[·→] 「/.test(around) || /」 [·→]/.test(around)) continue;
    issues.push(`全角标点旁不加空格：${m[0]}`);
  }
  return issues;
}

/** 文案表里所有含中文的字面量的问题，每条写成「文件:行：问题：正文」。 */
function lint(file: string, source: string): string[] {
  const out: string[] = [];
  for (const { line, text } of stringLiterals(source)) {
    if (!CJK.test(text)) continue;
    for (const word of BANNED) if (text.includes(word)) out.push(`${file}:${line}：禁用词「${word}」：${text}`);
    // 术语表里「撤销」只指刚做的一键调整的复原，也就是诊断页那一个按钮
    if (text.includes("撤销") && text !== "撤销") out.push(`${file}:${line}：「撤销」只用于一键调整的复原：${text}`);
    // 「启动器」只泛指别家或这一类软件，自称一律走产品名
    if (text.replace(LAUNCHER_GENERIC, "").includes("启动器")) out.push(`${file}:${line}：产品自称用产品名：${text}`);
    // 「世界」是游戏里的说法（创建新世界、进入世界），数的是存储时用「个存档」
    if (new RegExp(`[0-9${HOLE}] 个世界`).test(text)) out.push(`${file}:${line}：数存档用「个存档」：${text}`);
    // 用备份替换存档叫「恢复」；「还原」只沿用 Windows 自己的两处叫法：窗口还原、从回收站还原
    if (text.includes("还原") && !/窗口|回收站/.test(text)) out.push(`${file}:${line}：「还原」只用于窗口与回收站：${text}`);
    for (const issue of punctuationIssues(text)) out.push(`${file}:${line}：${issue}：${text}`);
  }
  return out;
}

const COPY_SOURCES = import.meta.glob<string>(["../**/*.{ts,tsx}", "!../**/*.test.{ts,tsx}", "!../**/*.en-US.ts", "!../**/*.zh-TW.ts", "!../**/*.gallery.tsx", "!../ipc/mock/**", "!../test/**"], {
  query: "?raw",
  import: "default",
  eager: true,
});

/** 文案模块 X.ts 按语言分表之后，简体中文的句子在 X.zh-CN.ts 里。各处登记文案模块一律写 X.ts，分没分表都认。 */
const zhTable = (file: string) => file.replace(/\.ts$/, ".zh-CN.ts");

/** 登记为 file 的文案模块里的全部字面量，含它的简体中文表。 */
function literalsOf(file: string): string[] {
  return [zhTable(file), file].flatMap((f) => (Object.hasOwn(COPY_SOURCES, f) ? stringLiterals(COPY_SOURCES[f]).map((l) => l.text) : []));
}

/** 本来就该这么写的例外；text 是源码里的原样（转义保留）。每条都必须还能在原文件里找到：改掉了就从这里删掉，免得豁免越积越多。 */
const EXCEPTIONS: readonly { file: string; text: string; why: string }[] = [
  { file: "./shell.ts", text: "还原", why: "标题栏窗口按钮沿用 Windows 自己的叫法，与存档的「恢复」不是一回事" },
  { file: "./crash.ts", text: "你认真的吗...?", why: "彩蛋台词，半角的省略号和问号就是这句话的语气" },
  { file: "./common.ts", text: '名称中不能包含 \\\\ / : * ? " < > | 这些字符', why: "列出的就是 Windows 文件名里不能用的字符本身" },
  { file: "./accounts.ts", text: "请家庭组管理员在 Microsoft 家庭中将此账户加入家庭组，然后重试。", why: "要家庭组管理员在微软那边操作" },
  { file: "./notices.ts", text: `将直接结束「${HOLE}」的游戏进程，未保存的进度可能丢失。如需正常退出，请在游戏菜单中保存并退出。`, why: "要用户在游戏里操作" },
  { file: "../pages/discover/copy.ts", text: "CurseForge 上的文件过多，此处只列出其中一部分。未找到的版本请到 CurseForge 网页查看", why: "要用户到 CurseForge 网页上看" },
  { file: "./updater.ts", text: `${HOLE} / ${HOLE}`, why: "两边是带单位的字节量，贴在一起的 MB/612 读着像速率" },
  { file: "../pages/tasks/copy.ts", text: `${HOLE} / ${HOLE}`, why: "两边是带单位的字节量，贴在一起的 MB/612 读着像速率" },
  { file: "../ui/ConfirmDialog.tsx", text: "确定", why: "列的就是确认键不许用的泛称" },
  { file: "./backend-reasons.ts", text: `解析 游玩记录 失败: ${HOLE}：${HOLE}`, why: "与后端错误原文逐字相同，半角冒号是后端的原样" },
  { file: "./backend-reasons.ts", text: `解析 崩溃报告 失败: ${HOLE}：${HOLE}`, why: "与后端错误原文逐字相同，半角冒号是后端的原样" },
  { file: "./backend-reasons.ts", text: `解析 游玩记录 失败: ${HOLE}：格式版本是 ${HOLE}，当前只能识别 ${HOLE}`, why: "与后端错误原文逐字相同，半角冒号是后端的原样" },
  { file: "./backend-reasons.ts", text: `解析 崩溃报告 失败: ${HOLE}：格式版本为 ${HOLE}，当前只支持 [${HOLE}]`, why: "与后端错误原文逐字相同，半角冒号是后端的原样" },
  { file: "../pages/settings/commands.ts", text: "打开启动器日志目录", why: "设置页没接上真实命令时抛给开发者的动作名" },
  { file: "../state/errors.ts", text: "文件 IO 失败: ", why: "比对后端 Io 错误正文的前缀，不是界面文案，半角冒号是后端的原样" },
];

function isExempt(entry: string): boolean {
  return EXCEPTIONS.some((l) => (entry.startsWith(`${l.file}:`) || entry.startsWith(`${zhTable(l.file)}:`)) && entry.endsWith(`：${l.text}`));
}

describe("文案字面量的提取", () => {
  it("取出三种引号的正文，插值换成占位符、插值里嵌套的字面量另算一条，注释里的不算", () => {
    const source = [
      "// 注释里的「您」不算",
      'const a = "已安装 Sodium";',
      "const b = '单引号';",
      "/* 块注释 `也不算` */",
      "const c = (n: number) => `${n} 个 Mod${[1].map(() => `「x」`).join(\"、\")}，共 ${f({ a: 1 })} 个`;",
    ].join("\n");
    expect(stringLiterals(source)).toEqual([
      { line: 2, text: "已安装 Sodium" },
      { line: 3, text: "单引号" },
      { line: 5, text: "「x」" },
      { line: 5, text: "、" },
      { line: 5, text: `${HOLE} 个 Mod${HOLE}，共 ${HOLE} 个` },
    ]);
  });

  it("引号里的转义不算结束", () => {
    expect(stringLiterals('const a = "带 \\" 引号";')).toEqual([{ line: 1, text: '带 \\" 引号' }]);
  });

  it("正则里的引号不开字符串，除号和 JSX 的斜杠不开正则", () => {
    const source = [
      "const a = text.replace(/[\"'`]/g, \"\");",
      "const b = /[/\"]/.test(x) ? \"甲\" : \"乙\";",
      "const c = w / 2 + h / 2;",
      "const d = <Foo a={x} />;",
      "const e = (<p></p>);",
      "const f = \"丙\";",
    ].join("\n");
    expect(stringLiterals(source).map((l) => l.text)).toEqual(["", "甲", "乙", "丙"]);
  });

  it("取出含中文的 JSX 文本，到两侧的标签或插值为止，以字母开头或接在插值后面的也算；箭头与比较不算", () => {
    const source = ["const a = <p>已就绪 ，下次启动生效</p>;", "const b = <p className=\"x\">", "  还有 {n} 个</p>;", "const c = (n: number) => n > 1;", "const d = <b>Mod 列表</b>;"].join("\n");
    expect(stringLiterals(source)).toEqual([
      { line: 1, text: "已就绪 ，下次启动生效" },
      { line: 2, text: "x" },
      { line: 2, text: "还有" },
      { line: 3, text: "个" },
      { line: 5, text: "Mod 列表" },
    ]);
  });

  it("new Error 与 console 的第一个参数给开发者看，不算文案；别的调用照算", () => {
    const source = ["throw new Error(`状态 ${s} 不对`);", 'console.warn("读不到配置", error);', 'toast("已保存");'].join("\n");
    expect(stringLiterals(source).map((l) => l.text)).toEqual(["已保存"]);
  });
});

describe("文案检查本身", () => {
  it("能扫出禁用词、标点与混排问题，干净的句子扫不出东西", () => {
    const source = [
      'const ok = "已安装 Sodium，进度见下载任务";',
      'const bad1 = "请稍候...";',
      'const bad2 = "安装Sodium完成！";',
      'const bad3 = "“生存”已就绪 ，下次启动生效";',
      'const undo = "撤销";',
      'const bad4 = "关掉后不会撤销这项设置";',
      'const date = "2026年10月30日";',
      "const sep = (a: string) => `更新 0.5.8 → 0.6.0 · 「${a}」 · 已就绪`;",
      'const bad5 = "打开启动器时检查一次";',
      'const other = "其他启动器的文件夹";',
      'const blocked = "作者不允许启动器直接下载";',
      'const bad6 = "换一个你喜欢的名字";',
      'const ask = "已存在同名实例，请使用其他名称";',
      'const bad9 = "还原到备份时的状态";',
      'const win = "游戏退出后还原窗口";',
      'const bin = "需要时可从回收站还原";',
      'const net = "请求超时";',
      "const bad7 = (a: number, b: number) => `已勾选 ${a} / ${b}`;",
      'const options = "微软 / 离线";',
      'const ratio = "已勾选 2/3";',
      'const bad8 = "2 个世界";',
      'const game = "创建一个世界";',
    ].join("\n");
    expect(lint("x.ts", source)).toEqual([
      "x.ts:2：禁用词「请稍候」：请稍候...",
      "x.ts:2：省略号用「…」：请稍候...",
      "x.ts:3：禁用词「！」：安装Sodium完成！",
      "x.ts:3：中西文之间加空格：装S：安装Sodium完成！",
      "x.ts:3：中西文之间加空格：m完：安装Sodium完成！",
      "x.ts:4：引号用直角引号：“生存”已就绪 ，下次启动生效",
      "x.ts:4：全角标点旁不加空格： ，：“生存”已就绪 ，下次启动生效",
      "x.ts:6：「撤销」只用于一键调整的复原：关掉后不会撤销这项设置",
      "x.ts:9：产品自称用产品名：打开启动器时检查一次",
      "x.ts:12：禁用词「你」：换一个你喜欢的名字",
      "x.ts:14：「还原」只用于窗口与回收站：还原到备份时的状态",
      `x.ts:18：比值两侧不空格：已勾选 ${HOLE} / ${HOLE}`,
      "x.ts:21：数存档用「个存档」：2 个世界",
    ]);
  });
});

describe("全站文案表", () => {
  const files = Object.keys(COPY_SOURCES).sort();

  it("收齐了公共文案与各页、各流程的文案表", () => {
    for (const file of ["./flows.ts", "./common.ts", "./session.ts", "./crash.ts", "./tasks.ts", "./notices.ts", "./accounts.ts", "./instance-state.ts", "./shell.ts", "./settings.ts", "./pack-follow.ts", "../pages/instance/overview-copy.ts", "../pages/instance/mods-copy.ts", "../pages/instance/logs-copy.ts", "../pages/home/copy.ts", "../pages/discover/copy.ts", "../pages/settings/general-copy.ts", "../pages/settings/game-copy.ts", "../flows/create-instance/copy.ts"])
      expect(files).toContain(file);
    expect(files.filter((f) => /\.test\.tsx?$|\.gallery\.tsx$|\/ipc\/mock\//.test(f))).toEqual([]);
    expect(files).toContain("../shell/shell.tsx");
    expect(files).toContain("../state/store.ts");
    expect(files).toContain("../ui/Menu.tsx");
  });

  it("没有禁用词与标点、混排问题（例外单独列出）", () => {
    const issues = files.flatMap((file) => lint(file, COPY_SOURCES[file]));
    expect(issues.filter((entry) => !isExempt(entry))).toEqual([]);
  });

  it.each(EXCEPTIONS.map((l) => [l.file, l.text] as const))("豁免的 %s「%s」还在原处", (file, text) => {
    expect(literalsOf(file)).toContain(text);
  });
});

// ---------------------------------------------------------------- 文案表以外的中文

/** 文案表：copy/ 目录下的模块，各页、各流程的 copy.ts 与 <主题>-copy.ts，以及它们的简体中文表。 */
const COPY_TABLE = /^\.\/|\/(?:[\w-]+-)?copy\.ts$|\.zh-CN\.ts$/;

/**
 * 文案表以外的文件现有的中文字面量条数：一部分是还没收进文案表的界面文字，其余是给开发者看的（解析时的称呼、日志标签）。
 * 只许变少；改名或删掉其中的文件时把这里的条目一起改掉。
 */
const OUTSIDE_COPY_BASELINE: Readonly<Record<string, number>> = {
  "../App.tsx": 1,
  "../art/Spinner.tsx": 1,
  "../art/iso/render.ts": 3,
  "../art/petals/color.ts": 8,
  "../art/skin/useSkin.ts": 2,
  "../boot.tsx": 1,
  "../dev/Gallery.tsx": 16,
  "../dev/diagnostics.ts": 7,
  "../domain/adapt.ts": 21,
  "../domain/format.ts": 13,
  "../domain/third-party-text.ts": 3,
  "../flows/login/skin.ts": 2,
  "../ipc/errors.ts": 1,
  "../ipc/instances.ts": 1,
  "../ipc/modpack-sync.ts": 19,
  "../ipc/modpack.ts": 1,
  "../launch/PackGateDialog.tsx": 28,
  "../launch/SignedSyncNotice.tsx": 37,
  "../launch/cover.ts": 2,
  "../lib/app-info.ts": 11,
  "../lib/bundled-file.ts": 1,
  "../lib/legal-notice.ts": 1,
  "../lib/reflow.ts": 2,
  "../mc/binding.ts": 1,
  "../pages/accounts/Stage.tsx": 2,
  "../pages/discover/fixtures.ts": 4,
  "../pages/home/GreetingCard.tsx": 2,
  "../pages/instance/OverviewTab.tsx": 5,
  "../pages/instance/SettingsTab.tsx": 4,
  "../pages/instance/modpack/ModpackCard.tsx": 5,
  "../pages/settings/commands.ts": 3,
  "../setup/App.tsx": 13,
  "../setup/fake-bridge.ts": 5,
  "../setup/main.tsx": 1,
  "../setup/model.ts": 3,
  "../shell/AppShell.tsx": 1,
  "../shell/CommandPalette.tsx": 1,
  "../shell/PageError.tsx": 1,
  "../shell/platform.ts": 11,
  "../shell/window.ts": 5,
  "../state/crash-bisect.ts": 4,
  "../state/errors.ts": 5,
  "../state/queries/modpack.ts": 4,
  "../state/store.ts": 18,
  "../state/ui-shape.tsx": 1,
  "../ui/Banner.tsx": 1,
  "../ui/CalendarHeatmap.tsx": 16,
  "../ui/ConfirmDialog.tsx": 5,
  "../ui/Field.tsx": 1,
  "../ui/KV.tsx": 2,
  "../ui/LoaderTag.tsx": 1,
  "../ui/LogConsole.tsx": 15,
  "../ui/MemorySlider.tsx": 3,
  "../ui/Modal.tsx": 1,
  "../ui/MoreMenu.tsx": 1,
  "../ui/ProgressRing.tsx": 1,
  "../ui/SearchInput.tsx": 1,
  "../ui/SegmentedControl.tsx": 1,
  "../ui/Select.tsx": 4,
  "../ui/TextInput.tsx": 1,
  "../ui/Toast.tsx": 2,
};

describe("文案表以外不新增中文", () => {
  const files = Object.keys(COPY_SOURCES).filter((file) => !COPY_TABLE.test(file));

  it("每个文件的中文字面量不超过基线，没有登记的文件一条也没有", () => {
    const over = files.flatMap((file) => {
      const lines = stringLiterals(COPY_SOURCES[file]).filter(({ text }) => CJK.test(text)).map(({ line }) => line);
      const allowed = Object.hasOwn(OUTSIDE_COPY_BASELINE, file) ? OUTSIDE_COPY_BASELINE[file] : 0;
      return lines.length > allowed ? [`${file}：原有 ${allowed} 条，现在 ${lines.length} 条，在第 ${lines.join("、")} 行。界面文字写进文案表`] : [];
    });
    expect(over).toEqual([]);
  });

  it("基线里的文件都还在，且不是文案表", () => {
    expect(Object.keys(OUTSIDE_COPY_BASELINE).filter((file) => !files.includes(file))).toEqual([]);
  });
});

// 整合包里的文件由作者提供、未经审核：整合包卡与就地更新的界面、第三方文字的说法都不许暗示审核过。
// 「安全」在设置、账户与更新器里有正当用法，所以只对这几处文件查，不进全站的禁用词表。
describe("整合包就地更新的文案不暗示审核过", () => {
  const scoped = Object.keys(COPY_SOURCES)
    .filter((file) => file.startsWith("../pages/instance/modpack/") || file === "./third-party.ts" || file === zhTable("./third-party.ts"))
    .sort();
  const PROMISES = ["已过审", "已验证", "安全", "审核通过"] as const;

  it("收齐了整合包卡与弹窗的文案、第三方文字的说法", () => {
    expect(scoped).toContain("../pages/instance/modpack/copy.ts");
    expect(scoped).toContain("./third-party.ts");
  });

  it("不含「已过审」「已验证」「安全」「审核通过」", () => {
    const issues = scoped.flatMap((file) =>
      stringLiterals(COPY_SOURCES[file]).flatMap(({ line, text }) => PROMISES.filter((word) => text.includes(word)).map((word) => `${file}:${line}：「${word}」：${text}`)),
    );
    expect(issues).toEqual([]);
  });

  /** 递归收集文案对象里的字符串值，以及函数体内的全部字符串字面量（覆盖所有分支）。 */
  function collectCopyStrings(value: unknown, path: string): { path: string; text: string }[] {
    if (typeof value === "string") return [{ path, text: value }];
    if (typeof value === "function") return stringLiterals(value.toString()).map(({ text }) => ({ path, text }));
    if (typeof value === "object" && value !== null) {
      return Object.entries(value).flatMap(([key, entry]) => collectCopyStrings(entry, `${path}.${key}`));
    }
    return [];
  }

  function findAuditPromises(entries: readonly { path: string; text: string }[]): string[] {
    return entries.flatMap(({ path, text }) => PROMISES.filter((word) => text.includes(word)).map((word) => `${path}：「${word}」：${text}`));
  }

  // 下架安全提示与吊销拦截卡涉及账户安全与安全列表，不在此列；自动跟随确认页、链接订阅与启动前确认卡严禁暗示审核过。
  it("自动跟随、链接订阅与启动前确认卡文案不含「已过审」「已验证」「安全」「审核通过」", () => {
    const confirmEntries = Object.entries(PACK_GATE_COPY).filter(([key]) => key.startsWith("confirm"));
    expect(confirmEntries.length).toBeGreaterThan(0);
    const entries = [
      ...collectCopyStrings(AUTO_FOLLOW_COPY, "AUTO_FOLLOW_COPY"),
      ...collectCopyStrings(PACK_LINK_COPY, "PACK_LINK_COPY"),
      ...confirmEntries.flatMap(([key, value]) => collectCopyStrings(value, `PACK_GATE_COPY.${key}`)),
    ];
    expect(entries.length).toBeGreaterThan(0);
    expect(findAuditPromises(entries)).toEqual([]);
  });

  it("文案对象禁词守卫能检出嵌套字符串与函数分支里的禁用说法", () => {
    const sample = {
      plain: "此整合包已过审",
      nested: { note: "已验证无异常" },
      fn: (ok: boolean) => (ok ? "安全可用" : "审核通过"),
    };
    expect(findAuditPromises(collectCopyStrings(sample, "SAMPLE"))).toEqual([
      "SAMPLE.plain：「已过审」：此整合包已过审",
      "SAMPLE.nested.note：「已验证」：已验证无异常",
      "SAMPLE.fn：「安全」：安全可用",
      "SAMPLE.fn：「审核通过」：审核通过",
    ]);
  });
});

// ---------------------------------------------------------------- 任务失败原因与后端码表

const errorRs = readFileSync(new URL("../../src-tauri/src/commands/error.rs", import.meta.url), "utf8");

/** 后端码表：error.rs 里 `pub const NAME: &str = "code";` 的全部取值。 */
function backendCodes(source: string): string[] {
  return [...source.matchAll(/pub const [A-Z0-9_]+: &str = "([a-z0-9_]+)";/g)].map((m) => m[1]);
}

describe("任务失败原因与后端码表对齐", () => {
  const codes = backendCodes(errorRs);
  const RAW = "后端原文";

  it("码表读出来了，且没有重复的码", () => {
    expect(codes.length).toBeGreaterThan(60);
    expect(new Set(codes).size).toBe(codes.length);
  });

  it("给统一说法的码都在后端码表里，一个不少", () => {
    const mapped = Object.fromEntries(
      codes.flatMap((code) => {
        const reason = taskFailureReason({ code, message: RAW, blocked_files: [] });
        return reason === RAW ? [] : [[code, reason]];
      }),
    );
    expect(mapped).toEqual({
      hash_mismatch: "下载的文件与官方记录不一致",
      curseforge_key_rejected: "CurseForge 拒绝了下载密钥。请在环境变量 PETALFALL_CURSEFORGE_API_KEY 中设置可用的密钥后重试",
      curseforge_key_missing: "部分文件只能从 CurseForge 下载。请先设置环境变量 PETALFALL_CURSEFORGE_API_KEY",
      distribution_blocked: "有 0 个文件需要到 CurseForge 网页手动下载",
      modpack_unsupported_compression: "整合包使用了不支持的压缩方式。请使用整合包作者发布的原始文件重试",
      network_failed: "网络连接失败",
      modpack_export_check_failed: "导出的文件未通过校验，已删除",
      world_backup_not_found: "此备份已不存在",
      world_backup_corrupt: "备份文件已损坏，无法恢复",
      world_in_use: "此存档正被游戏打开",
      install_unsafe_path: "版本文件中有指向游戏目录以外的路径，已拒绝写入",
      instance_move_verify_failed: "复制出的文件与原件不一致，已放弃本次移动，原件未改动",
      game_dir_changed: "当前游戏目录已更换，请切换回发起任务时的游戏目录后重试",
      loader_library_missing: "加载器自带的文件缺失或已损坏，只能由加载器安装器生成，需要重新安装加载器",
      game_dir_data_too_new: `当前游戏目录已被更高版本的${APP_NAME}使用过，此版本无法读取目录中的实例`,
      data_format_unreadable: "当前游戏目录中的格式记录无法解析。为避免损坏目录中的实例，本次未改动该目录",
      mod_file_unsupported: "要安装的文件不是 .jar，当前版本只支持 .jar 格式的 Mod",
      signed_link_invalid: "订阅链接格式无效。请向服主确认完整链接后重试",
      signed_manifest_unreachable: "无法获取整合包清单。请检查网络连接，或稍后重试",
      signed_manifest_invalid: "整合包清单格式无效，无法应用。请联系服主修正后重试",
      signed_needs_newer_launcher: `此整合包清单需要更新版本的${APP_NAME}，请先更新${APP_NAME}后重试`,
      signed_signature_invalid: "整合包清单的签名校验未通过，已拒绝应用",
      signed_unknown_signer: "此整合包清单的签名者与当前订阅不匹配，已拒绝应用",
      signed_signer_revoked: "此整合包的签名密钥已被吊销，无法同步。请在整合包卡片中取消订阅",
      signed_preview_stale: "整合包清单在确认后已发生变化，请重新核对预览后再订阅",
      signed_host_refused: "下载地址指向未允许的主机或地址，已拒绝下载",
      signed_not_subscribed: "此实例未订阅签名整合包",
      publisher_passphrase_wrong: "私钥口令不正确，请重新输入",
      publisher_backup_required: "尚未导出发布密钥备份文件，请先完成备份后再发布",
      publisher_backup_invalid: "无法解析发布密钥备份文件，请确认所选文件是否完整",
      publisher_key_mismatch: "备份文件中的私钥与当前整合包的签名密钥不匹配",
      publisher_exists: "本机已有此整合包标识的发布密钥，请更换整合包标识后重试",
      publisher_key_failed: "生成或解密发布密钥时出错，请重试",
      publisher_signer_corrupt: "本机保存的发布私钥已损坏，请从备份文件恢复或用备用密钥换钥后再发布",
      publish_destination_not_empty: "发布目标文件夹不为空，请选择空文件夹或新建文件夹",
    });
  });

  it("关闭时中断是前端自己记的码，不与后端的码撞名", () => {
    expect(codes).not.toContain(TASK_INTERRUPTED_CODE);
    expect(taskFailureReason({ code: TASK_INTERRUPTED_CODE, message: RAW })).toBe(`${APP_NAME}关闭时中断`);
  });

  it("关闭时中断的移动同样是前端自己记的码，不与后端的码撞名，也不与能重试的中断码相同", () => {
    expect(codes).not.toContain(MOVE_INTERRUPTED_CODE);
    expect(MOVE_INTERRUPTED_CODE).not.toBe(TASK_INTERRUPTED_CODE);
    expect(taskFailureReason({ code: MOVE_INTERRUPTED_CODE, message: RAW })).toBe(`${APP_NAME}关闭时中断，重新打开时已自动收尾：实例已在目标游戏目录，或仍在原处`);
  });

  it("移动被拦下：带着拦截项时按种类写，没带（较早的日志）时照后端原文", () => {
    expect(codes).toContain("instance_move_blocked");
    expect(taskFailureReason({ code: "instance_move_blocked", message: RAW, move_blocker: { kind: "name_taken" } })).toBe("目标游戏目录中已存在同名版本，请先重命名此实例再移动");
    expect(taskFailureReason({ code: "instance_move_blocked", message: RAW })).toBe(RAW);
  });

  it("原样再试必然同样失败、因此不给重试的码都在后端码表里：码改了名，这类失败就会悄悄又能重试", () => {
    expect([...REPEATS_ON_RETRY_CODES].filter((code) => !codes.includes(code))).toEqual([]);
  });

  it("码表解析本身：只认字符串常量", () => {
    expect(backendCodes('pub const A: &str = "a_b";\npub const N: u32 = 3;\npub const B2: &str = "c2";')).toEqual(["a_b", "c2"]);
  });
});
