// 引导程序界面文案的繁体中文译表，与 copy.zh-CN.ts 同形。

import { APP_LICENSE, APP_NAME_EN, APP_NAME_ZH_TW, ASSET_LICENSE, COPYRIGHT_HOLDER, FIRST_RELEASE_YEAR } from "../lib/app-info";
import type { SetupCopy } from "./copy";

// 只说代码按 AGPL 开源：美术素材另按素材许可授权，说成整个程序都按 AGPL 就成了对素材的默示许可
const LEGAL_NOTE = `${APP_NAME_ZH_TW}的程式碼依 ${APP_LICENSE} 及其附加條款開放原始碼，美術素材依 ${ASSET_LICENSE} 授權。不提供任何擔保，可依授權條款散布。`;
const DATA_UNTOUCHED = "設定、帳號與遊戲檔案保持不變。";
/** 换到更慢通道装上的是更早的版本：「换到」页确认之前与完成页说同一句。 */
const SWITCH_KEPT = (ci: string, cp: string) => `帳號與遊戲檔案保持不變。${ci}中新增的設定項目，在${cp}中變更設定後可能重設為預設值。`;
/** 覆盖安装换位置等于搬数据目录，这时不能叫人换文件夹。 */
const LOCKED_LOCATION = "現有安裝的位置無法變更。";

export const SETUP_COPY: SetupCopy = {
  channel: { dev: "預覽版", beta: "測試版", stable: "正式版" },
  frame: {
    minimize: "最小化",
    close: "關閉",
    closeBlocked: "安裝過程中無法關閉",
    versionLine: (version) => `版本 ${version}`,
    legalLink: "授權條款與原始碼",
  },
  welcome: {
    title: `將${APP_NAME_ZH_TW}安裝到此電腦`,
    lead: "下載、管理並啟動 Minecraft: Java 版。模組、存檔與帳號集中在一處。",
    interrupted: "上次安裝未完成。",
    locationLabel: "安裝位置",
    change: "變更",
    legalNote: LEGAL_NOTE,
    install: "安裝",
  },
  location: {
    title: "選擇安裝位置",
    lead: "程式、設定、帳號與預設遊戲目錄將存放在此位置。",
    inputLabel: "安裝位置",
    browse: "瀏覽",
    shortcut: "建立桌面捷徑",
    useDefault: "使用預設位置",
    back: "返回",
    installHere: "安裝到此處",
    issue: {
      empty: "安裝位置不能為空",
      relative: "請輸入從磁碟機代號開始的完整路徑",
      bang: "路徑中不能包含「!」，否則 Java 無法讀取該位置的遊戲檔案",
      forbidden: "此位置不適合存放程式與遊戲檔案，請選擇其他資料夾",
      minecraft: `此處是遊戲資料夾，不能作為安裝位置。安裝完成後，請在${APP_NAME_ZH_TW}中將此資料夾新增為遊戲目錄`,
      network: "無法安裝到網路位置，請選擇本機磁碟",
      unwritable: "無法寫入此位置，請選擇有寫入權限的資料夾",
      no_space: "此磁碟空間不足",
    },
    dataIncompatible: {
      named: (channel, writtenBy) => `此處的資料已由較新版本的${APP_NAME_ZH_TW}使用，此安裝檔無法讀取。請選擇其他位置，或安裝${channel} ${writtenBy} 或更新的版本`,
      unnamed: `此處的資料已由較新版本的${APP_NAME_ZH_TW}使用，此安裝檔無法讀取。請選擇其他位置，或安裝較新的版本`,
      unreadable: "無法解析此處的資料格式記錄，請選擇其他位置",
    },
    resume: "此處有先前的設定與遊戲檔案，安裝後將繼續使用。",
    nested: `此資料夾中已有其他檔案，將建立 ${APP_NAME_EN} 子資料夾並安裝於其中`,
    notEmpty: "此資料夾中已有其他檔案，建議使用空資料夾",
    finalPath: (path) => `實際將安裝到 ${path}`,
    space: (needed, free) => `約需 ${needed}，此磁碟可用空間 ${free}`,
  },
  blocked: {
    title: `${APP_NAME_ZH_TW}正在執行`,
    lead: `繼續安裝將直接結束${APP_NAME_ZH_TW}，正在進行的下載與未儲存的變更將遺失。請先關閉${APP_NAME_ZH_TW}，關閉後將自動繼續安裝。`,
    checkAgain: "重新檢查",
    back: "返回",
  },
  installing: {
    title: {
      fresh: () => `正在安裝${APP_NAME_ZH_TW}`,
      upgrade: (version) => `正在升級到 ${version}`,
      repair: () => `正在重新安裝${APP_NAME_ZH_TW}`,
      switch: (channel, version) => `正在切換至${channel} ${version}`,
    },
    phase: {
      unpack: "解壓縮安裝檔",
      write: "寫入檔案",
      verify: "檢查結果",
    },
    slow: "安裝時間比平時長。防毒軟體掃描期間，安裝速度較慢",
    progressLabel: "安裝進度",
  },
  done: {
    title: {
      fresh: () => "安裝完成",
      upgrade: (version) => `已升級到 ${version}`,
      repair: () => "重新安裝完成",
      switch: (channel, version) => `已切換至${channel} ${version}`,
    },
    firstRun: `首次開啟時，${APP_NAME_ZH_TW}將引導完成遊戲目錄、Java 與帳號的設定。`,
    kept: "設定、帳號與遊戲檔案均已保留。",
    switchKept: SWITCH_KEPT,
    elevated: `安裝程式以系統管理員身分執行，因此不會直接開啟${APP_NAME_ZH_TW}。請從「開始」功能表開啟。`,
    open: `開啟${APP_NAME_ZH_TW}`,
    close: "關閉",
  },
  failed: {
    reason: {
      dir_unwritable: { title: "無法寫入此位置", body: (_, recovery) => (recovery === "retry" ? `${LOCKED_LOCATION}請確認對此資料夾有寫入權限後重試。` : "請選擇有寫入權限的資料夾後重試。") },
      disk_full: { title: "磁碟空間不足", body: (_, recovery) => (recovery === "retry" ? `${LOCKED_LOCATION}請釋出磁碟空間後重試。` : "請釋出磁碟空間或選擇其他磁碟後重試。") },
      exe_in_use: { title: "程式檔案正在使用中", body: () => `另一個程式正在使用${APP_NAME_ZH_TW}的程式檔案，無法覆寫。請關閉該程式後重試，使用情況見下方。` },
      extract_failed: { title: "無法解壓縮安裝檔", body: () => "安裝檔可能已遭防毒軟體封鎖。請在防毒軟體中允許後重試，或重新下載安裝檔。" },
      payload_exit: { title: "安裝未完成", body: (detail) => `安裝程式提前結束，結束代碼 ${detail}。` },
      verify_failed: { title: "安裝未完成", body: () => "安裝程式回報成功，但安裝後檢查未通過。未通過的項目見下方。" },
    },
    channelRevert: (body) => `${body}如需留在原本的通道，請在${APP_NAME_ZH_TW}的「設定 > 關於」中將更新通道改回。`,
    retry: "重試",
    changeLocation: "變更位置",
    openLog: "開啟記錄檔",
    report: "回報問題",
    standardInstaller: "改用標準安裝程式",
    back: "返回",
  },
  installed: {
    kind: {
      upgrade: {
        title: (installed) => `偵測到${APP_NAME_ZH_TW} ${installed}`,
        lead: (_, payload) => `可升級到 ${payload}。${DATA_UNTOUCHED}`,
        cross: (cp, payload) => `可升級到${cp} ${payload}。${DATA_UNTOUCHED}升級後，${APP_NAME_ZH_TW}將依設定中選擇的更新通道檢查更新。如未選擇，則依${cp}檢查。`,
        switching: (ci, installed, cp, payload) => `此電腦已安裝${ci} ${installed}，可切換至${cp} ${payload}。切換後，${APP_NAME_ZH_TW}將依${cp}檢查更新。${DATA_UNTOUCHED}`,
      },
      same: {
        title: (installed) => `${APP_NAME_ZH_TW} ${installed} 已安裝`,
        lead: () => `重新安裝可修復損毀的檔案。${DATA_UNTOUCHED}`,
      },
      newer: {
        title: () => `此電腦上已安裝較新版本的${APP_NAME_ZH_TW}`,
        lead: {
          same_channel: (installed, payload) => `已安裝 ${installed}，此安裝檔為較舊的 ${payload}，無法安裝。`,
          slower_channel: (ci, installed, cp, payload) =>
            `已安裝${ci} ${installed}，此安裝檔為較舊的${cp} ${payload}。自動更新不會以此方式切換通道，因此未安裝。如需切換至${cp}，請直接執行${cp}的安裝檔。`,
          faster_channel: (ci, installed, cp, payload) =>
            `已安裝${ci} ${installed}，此安裝檔為較舊的${cp} ${payload}，無法以此方式切換。如需切換至${cp}，請在${APP_NAME_ZH_TW}的「設定 > 關於」中將更新通道設為${cp}。${cp}發布比 ${installed} 新的版本後，可在${APP_NAME_ZH_TW}中檢查更新並安裝。`,
          unknown_channel: (installed, payload) => `已安裝 ${installed}，此安裝檔為 ${payload}，無法安裝較舊的版本。`,
        },
      },
      broken: {
        title: () => "上次安裝不完整",
        lead: () => `重新安裝可補齊缺少的檔案。${DATA_UNTOUCHED}`,
      },
      switch: {
        title: (cp) => `切換至${cp}`,
        lead: (ci, installed, cp, payload) =>
          `此電腦已安裝${ci} ${installed}，此安裝檔為較舊的${cp} ${payload}。切換後，${APP_NAME_ZH_TW}將依${cp}檢查更新。${SWITCH_KEPT(ci, cp)}`,
      },
    },
    dataTooNew: {
      title: "此安裝檔無法讀取目前的資料",
      named: (channel, writtenBy, payload) =>
        `此電腦上的資料已由${channel} ${writtenBy} 使用，此安裝檔（${payload}）無法讀取，因此未安裝。${APP_NAME_ZH_TW}的程式與資料均未變動。如需繼續使用這些資料，請安裝${channel} ${writtenBy} 或更新的版本。`,
      unnamed: (payload) =>
        `此電腦上的資料已由較新版本的${APP_NAME_ZH_TW}使用，此安裝檔（${payload}）無法讀取，因此未安裝。${APP_NAME_ZH_TW}的程式與資料均未變動。如需繼續使用這些資料，請安裝較新的版本。`,
    },
    dataUnreadable: {
      title: "無法解析此電腦上的資料格式記錄",
      lead: (path, reason) => `${path}：${reason}。無法判斷此處的資料是否適用於此安裝檔，因此未安裝。${APP_NAME_ZH_TW}的程式與資料均未變動。回報問題時，請附上此路徑與原因。`,
      reason: {
        read_failed: (error) => `讀取檔案時發生錯誤：${error}`,
        not_json: (error) => `不是 JSON：${error}`,
        not_object: (found) => `不是 JSON 物件，而是${found}`,
        no_number: "缺少 data_format",
        not_integer: (found) => `data_format 是${found}，不是整數`,
        out_of_range: (found) => `data_format 不是 1 到 4294967295 之間的整數：${found}`,
      },
      // null 前面空一格，与前面的汉字隔开
      jsonKind: { null: " null", bool: "布林值", number: "數字", string: "字串", array: "陣列", object: "物件" },
    },
    closedForUpdate: (lead) => `${lead}${APP_NAME_ZH_TW}已為此次更新關閉，可在此處重新開啟。`,
    locationLabel: "安裝位置",
    update: "升級",
    switchTo: (cp) => `切換至${cp}`,
    reinstall: "重新安裝",
    open: `開啟${APP_NAME_ZH_TW}`,
    legalNote: LEGAL_NOTE,
  },
  legal: {
    title: "授權條款與原始碼",
    freeSoftware: `${APP_NAME_ZH_TW}的程式碼是自由軟體，可依 ${APP_LICENSE} 及附加條款散布與修改。程式碼依現狀提供，不提供任何擔保。`,
    documents: "授權條款原文",
    licenseHeading: "授權條款全文",
    englishOnly: "授權條款全文只有英文版",
    licenseFailed: "無法讀取授權條款全文",
    termsHeading: "附加條款",
    termsFailed: "無法讀取附加條款",
    assetsHeading: "素材授權",
    assetsFailed: "無法讀取素材授權",
    chinesePrevails: "以簡體中文版為準，附英文對照",
    sourceLink: "檢視原始碼",
    thirdPartyHeading: "第三方授權",
    thirdPartyLoading: "正在讀取授權清單…",
    thirdPartyFailed: "無法讀取第三方授權清單",
    // 版权符号写成转义：它在 Unicode 里属于 Extended_Pictographic，令牌守卫的 Emoji 规则按码位判断会把它算进去
    copyright: `Copyright \u00A9 ${FIRST_RELEASE_YEAR} ${COPYRIGHT_HOLDER}`,
    assets: `應用程式圖示、像素花瓣徽記等列於素材授權中的美術素材另依 ${ASSET_LICENSE} 授權：標示作者姓名後即可依原樣散布，但不可用於商業用途，也不可散布改作後的版本。`,
    trademark: `Minecraft 是 Mojang Studios 的商標。${APP_NAME_ZH_TW}是社群開源專案，與 Mojang Studios 和 Microsoft 無關聯。`,
    back: "返回",
  },
  fatal: {
    title: "安裝程式無法繼續",
    lead: "請重新開啟安裝程式。錯誤原文見下方，回報問題時請附上。",
    close: "關閉",
  },
};
