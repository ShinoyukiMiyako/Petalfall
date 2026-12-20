// 引导程序的全部界面文案：形状、按语言收齐的三张表，与挑句子的逻辑。启动器的文案表带着状态层的依赖进不来，这里单独一份。
// 语言跟随系统，不提供切换。三张表都标注 SetupCopy，缺键由 tsc 报错。

import type { Channel, DataBlock, DirIssue, FailureCode, InstallMode, JsonKind, NewerReason, Phase, StampProblem } from "./contract";
import { SETUP_COPY as enUS } from "./copy.en-US";
import { SETUP_COPY as zhCN } from "./copy.zh-CN";
import { SETUP_COPY as zhTW } from "./copy.zh-TW";
import type { FailureRecovery } from "./model";

export type Lang = "zh" | "zh-TW" | "en";

/** 标签里这几个子标签说明是繁体：写明文字的 Hant，或用繁体的地区。 */
const TRADITIONAL_SUBTAGS: ReadonlySet<string> = new Set(["hant", "tw", "hk", "mo"]);

/**
 * 系统语言到界面语言，规则与启动器首次启动时的预选一致（petalfall-core 的 UiLanguage::from_system_tag）：
 * 主标签不是 zh 的为英文，zh 按文字与地区分繁简。空串说明环境坏了，抛错而不是落到某个语言上。
 */
export function pickLang(language: string): Lang {
  if (language === "") throw new Error("系统语言是空串");
  const [primary, ...subtags] = language.toLowerCase().split(/[-_]/);
  if (primary !== "zh") return "en";
  // zh-Hans-HK 是香港用户选的简体：写明了文字就不看地区
  return subtags.some((subtag) => TRADITIONAL_SUBTAGS.has(subtag)) && !subtags.includes("hans") ? "zh-TW" : "zh";
}

const MIB = 1024 * 1024;
const GIB = 1024 * MIB;

/** 选目录页的空间提示：只到 GB。到不了 1 MB 的量这里用不上。 */
export function formatBytes(bytes: number): string {
  if (bytes >= GIB) return `${(bytes / GIB).toFixed(1)} GB`;
  return `${Math.ceil(bytes / MIB)} MB`;
}

export interface FailureText {
  title: string;
  /** detail 是 Failure.detail：payload_exit 时是退出码。recovery 是这一页给的退路，话要和按钮对得上。 */
  body(detail: string, recovery: FailureRecovery): string;
}

export interface InstalledText {
  /** installed 是现有安装的版本。 */
  title(installed: string): string;
  /** payload 是这个安装包的版本。 */
  lead(installed: string, payload: string): string;
}

/** 两边的通道都要说出来的说明：ci、cp 是已装的与这个安装包的通道名，installed、payload 是两边的版本。 */
export type CrossLead = (ci: string, installed: string, cp: string, payload: string) => string;

/** newer 的说明按后端给的原因挑：跨通道的两种要写出两边的通道，同通道与认不出通道的只写版本。 */
export type NewerLeads = { readonly [R in NewerReason]: R extends "faster_channel" | "slower_channel" ? CrossLead : (installed: string, payload: string) => string };

/**
 * 安装中、完成页按模式的标题。switch 是「换到」的说法，channel 是换到的通道名：换通道安装、以及在「换到」页上确认的升级都用它，
 * 由 modeTitle 按这次是不是换通道来挑。
 */
export type ModeTitles = { readonly [M in InstallMode]: M extends "switch" ? (channel: string, version: string) => string : (version: string) => string };

/** 数据格式记录读不懂的原因，不带句号；found 填 JSON 值的种类在这种语言里的说法。 */
export interface StampProblemPhrases {
  read_failed(error: string): string;
  not_json(error: string): string;
  not_object(found: string): string;
  no_number: string;
  not_integer(found: string): string;
  out_of_range(found: string): string;
}

export interface SetupCopy {
  /** 通道名另放一份，不用启动器的那张表：那张只有中文，还被 Mod 的版本档标签引用着。 */
  channel: Readonly<Record<Channel, string>>;
  frame: {
    minimize: string;
    close: string;
    closeBlocked: string;
    /**
     * 左栏底部一行，只写版本号。不跟许可名：代码与美术素材的许可不同，单写一个许可名读起来像整个程序都按它授权，
     * 两份许可由下面的「协议与源代码」交代。
     */
    versionLine(version: string): string;
    legalLink: string;
  };
  welcome: {
    title: string;
    lead: string;
    interrupted: string;
    locationLabel: string;
    change: string;
    legalNote: string;
    install: string;
  };
  location: {
    title: string;
    lead: string;
    inputLabel: string;
    browse: string;
    shortcut: string;
    useDefault: string;
    back: string;
    installHere: string;
    issue: Readonly<Record<Exclude<DirIssue, "data_incompatible">, string>>;
    /** 被数据关拦下：说法看目录校验带回的拦截详情，用过这份数据的版本写得出来就写。 */
    dataIncompatible: {
      named(channel: string, writtenBy: string): string;
      unnamed: string;
      unreadable: string;
    };
    resume: string;
    /** 目录里有别的文件、在里面另建了一层：说清楚会新建文件夹，实际路径由 finalPath 另起一行。 */
    nested: string;
    notEmpty: string;
    /** 另建了一层时，用户要看到实际落在哪。 */
    finalPath(path: string): string;
    space(needed: string, free: string): string;
  };
  blocked: {
    title: string;
    lead: string;
    checkAgain: string;
    back: string;
  };
  installing: {
    title: ModeTitles;
    phase: Readonly<Record<Phase, string>>;
    slow: string;
    progressLabel: string;
  };
  done: {
    title: ModeTitles;
    firstRun: string;
    kept: string;
    /**
     * 换到更慢通道（switch）后的说明：装上的是更早的版本，ci 里新加的设置项可能回到默认值，不能说设置都还在。
     * ci、cp 是原来的与换到的通道名，说法与「换到」页的那句相同。
     */
    switchKept(ci: string, cp: string): string;
    elevated: string;
    open: string;
    close: string;
  };
  failed: {
    reason: Readonly<Record<FailureCode, FailureText>>;
    /**
     * 在原因说明末尾补一句怎么回到原来的通道：启动器带换通道开关拉起的那次装失败时，更新通道已经改成了目标通道。
     * 文案冻结在每个安装包里，只指向启动器设置里一直都在的那个入口。
     */
    channelRevert(body: string): string;
    retry: string;
    changeLocation: string;
    openLog: string;
    report: string;
    standardInstaller: string;
    back: string;
  };
  installed: {
    kind: {
      /** lead 是同通道或认不出通道的升级。 */
      upgrade: InstalledText & {
        /** 升到另一个通道上更新的版本、不换通道：之后照设置里选的更新通道检查更新，标题同 upgrade。 */
        cross(cp: string, payload: string): string;
        /** 升级时换到更快的通道，确认后落樱按 cp 检查更新；标题与按钮同 switch。 */
        switching: CrossLead;
      };
      same: InstalledText;
      newer: { title(installed: string): string; lead: NewerLeads };
      broken: InstalledText;
      /** 已装的更新，安装包是更慢通道上更早的版本：确认后换过去。 */
      switch: { title(cp: string): string; lead: CrossLead };
    };
    /** 数据被更新的落樱用过，这个安装包读不了。 */
    dataTooNew: {
      title: string;
      /** 用过这份数据的版本写得出来时：channel 是它的通道名。 */
      named(channel: string, writtenBy: string, payload: string): string;
      unnamed(payload: string): string;
    };
    /** 数据格式记录读不懂。path 是那个记号文件，页面把这段说明做成可选中的文字，反馈时好复制。 */
    dataUnreadable: {
      title: string;
      lead(path: string, reason: string): string;
      /** 填进 lead 的原因，由 stampProblemText 按种类挑。 */
      reason: StampProblemPhrases;
      jsonKind: Readonly<Record<JsonKind, string>>;
    };
    /** 更新模式下停在什么都装不了的那几页时，在说明末尾补一句：落樱是为这次更新关掉的，可以从这里重新打开。 */
    closedForUpdate(lead: string): string;
    locationLabel: string;
    update: string;
    /** 「换到」页的主按钮。 */
    switchTo(cp: string): string;
    reinstall: string;
    open: string;
    legalNote: string;
  };
  legal: {
    title: string;
    freeSoftware: string;
    /** 三份原文之间切换的标签组的名字。 */
    documents: string;
    licenseHeading: string;
    englishOnly: string;
    licenseFailed: string;
    termsHeading: string;
    termsFailed: string;
    assetsHeading: string;
    assetsFailed: string;
    /** 附加条款与素材许可两份原文的语言说明。 */
    chinesePrevails: string;
    sourceLink: string;
    thirdPartyHeading: string;
    thirdPartyLoading: string;
    thirdPartyFailed: string;
    /** 附加条款第 2 节要求在适当法律声明里显示的版权行，与启动器关于页同一行。 */
    copyright: string;
    assets: string;
    trademark: string;
    back: string;
  };
  fatal: {
    title: string;
    lead: string;
    close: string;
  };
}

/** 安装中、完成页的标题：这次是换到某个通道（model 的 switchingTo 给出）时说「换到」，否则按模式说。 */
export function modeTitle(copy: SetupCopy, titles: ModeTitles, mode: InstallMode, switching: Channel | null, version: string): string {
  if (switching !== null) return titles.switch(copy.channel[switching], version);
  if (mode === "switch") throw new Error("换通道安装却没给出换到的通道");
  return titles[mode](version);
}

/**
 * 用过这份数据的那一版：后端只在版本号形状合格时给，连同它的通道一起；没给时说明改用笼统的说法。
 * 给了版本却没给通道是契约坏了，不拿通道名去猜。
 */
export function dataWriter(block: DataBlock): { channel: Channel; version: string } | null {
  if (block.writtenBy === null) return null;
  if (block.writtenByChannel === null) throw new Error(`拦截详情给了用过数据的版本 ${block.writtenBy}，却没给它的通道`);
  return { channel: block.writtenByChannel, version: block.writtenBy };
}

/** 数据格式记录读不懂的原因写成一句，填进已安装页的 dataUnreadable.lead。 */
export function stampProblemText(copy: SetupCopy, problem: StampProblem): string {
  const { reason, jsonKind } = copy.installed.dataUnreadable;
  switch (problem.kind) {
    case "read_failed":
    case "not_json":
      return reason[problem.kind](problem.error);
    case "not_object":
    case "not_integer":
      return reason[problem.kind](jsonKind[problem.found]);
    case "no_number":
      return reason.no_number;
    case "out_of_range":
      return reason.out_of_range(problem.found);
  }
}

export const COPY: Readonly<Record<Lang, SetupCopy>> = { zh: zhCN, "zh-TW": zhTW, en: enUS };
