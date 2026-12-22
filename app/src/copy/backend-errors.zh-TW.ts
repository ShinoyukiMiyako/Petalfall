// 后端错误码的繁体正文，与英文表逐码对应，写法见 backend-errors.en-US.ts。句末不加句号，与简体界面上的后端原文一致。

import { formatBytes } from "../domain/format";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type * as en from "./backend-errors.en-US";
import { INSTANCE_NAME_ERROR } from "./common";
import { INSTANCE_NAME_UNREADABLE, SETTINGS_SECTION_LABEL } from "./common.zh-TW";
import { DATA_FORMAT_TASK_FAILURE } from "./data-format";
import { byKind, withDetail, within, type ErrorText, type LaunchCauseText } from "./error-detail";
import { fileUnavailableText } from "./pack-source";

/** 一句话里最多点几个名字，其余写总数。 */
const NAMED = 3;

/** 点名：「A」、「B」、「C」等 5 個。 */
function listed(names: readonly string[]): string {
  const shown = names
    .slice(0, NAMED)
    .map((name) => `「${name}」`)
    .join("、");
  return names.length > NAMED ? `${shown}等 ${names.length} 個` : shown;
}

/** 实例名不满足的规则，一条规则一句。 */
const INSTANCE_NAME: Readonly<Record<string, ErrorText>> = {
  ...INSTANCE_NAME_ERROR,
  unreadable: withDetail({ char: "text" }, ({ char }) => INSTANCE_NAME_UNREADABLE.error(char), "實例名稱含有此電腦上的 Java 無法讀取的字元，請更換此字元"),
};

const INTERNAL = `${APP_NAME_ZH_TW}發生錯誤。問題反覆出現時，請回報問題並附上錯誤訊息`;
const APP_NOT_APPROVED = `${APP_NAME_ZH_TW}使用的 Microsoft 應用程式未獲准存取 Minecraft 服務（Invalid app registration）`;
const CLIENT_ID_MISSING = `此版本未內建 Microsoft 登入的 client_id。請在「設定 > ${SETTINGS_SECTION_LABEL.general} > 進階」中填入，或設定環境變數 PETALFALL_MSA_CLIENT_ID`;
const LOADER_REINSTALL = "這些檔案只能由載入器的安裝程式產生，需要重新安裝載入器";
const UPDATES_OFF = "已關閉自動更新";
const SOURCE_BEHIND = "更新來源尚未同步";
const LOCAL_MOD_REFUSED = "無法新增檔案：它不是可用的 .jar 檔案，或實例中已有此模組或同名檔案";
const LOCAL_PACK_REFUSED = "無法新增檔案：它不是可用的資源包或光影，或已有同名檔案";
const PACK_FOLDER_IS_POOL = "實例的套件資料夾就是共用池，請改為從共用池移除";
const SIGNED_MANIFEST_INVALID = "整合包清單無效，無法套用";
const WORLD_ENTRY_UNPACKABLE = "存檔中有無法打包的項目";

/** 账户不能以离线方式进单人的一种原因。 */
const offlineRefused = (why: string): ErrorText => withDetail({ account: "text" }, ({ account }) => `${account} 無法以離線方式進入單人遊戲：${why}`, `此帳號無法以離線方式進入單人遊戲：${why}`);

/** 实例被占着的一种情形。 */
const instanceBusy = (doing: string): ErrorText => withDetail({ id: "text" }, ({ id }) => `實例「${id}」${doing}，請稍後重試`, `此實例${doing}，請稍後重試`);

/** 会话表不收这次启动的一种情形：挡住它的那一局还在加载或已经在运行。 */
const gameBusy = (rule: string): ErrorText =>
  byKind(
    "phase",
    {
      loading: withDetail({ version_id: "text" }, ({ version_id }) => `「${version_id}」正在啟動，${rule}`, rule),
      running: withDetail({ version_id: "text" }, ({ version_id }) => `「${version_id}」正在執行，${rule}`, rule),
    },
    rule,
  );

/** 命令连不上与等不到响应的两种，who 是对方。 */
const unreachable = (who: string) => ({ connect: `無法連線到${who}`, timeout: `等候${who}回應逾時` });

const noSpace = (where: string): ErrorText =>
  withDetail({ needed: "number", available: "number" }, ({ needed, available }) => `${where}空間不足：需要 ${formatBytes(needed)}，可用 ${formatBytes(available)}`, `${where}空間不足`);

/** 用户填的、选的用不了：后端在 detail.reason 里说明是哪一种。 */
const INVALID_ARGUMENT: ErrorText = byKind(
  "reason",
  {
    offline_account: offlineRefused("離線帳號原本就不需要驗證"),
    relogin_required: offlineRefused("登入已失效，請重新登入"),
    no_recent_failure: offlineRefused("找不到此帳號最近一次驗證失敗的記錄，請先再次啟動遊戲"),
    unreadable: "無法讀取圖片",
    too_large: "圖片檔案過大",
    unsupported_format: "不支援此圖片格式",
    decode_failed: "無法解碼圖片。圖片可能已損毀，或尺寸過大",
    bad_size: withDetail({ width: "number", height: "number" }, ({ width, height }) => `圖片尺寸為 ${width} × ${height} 像素，不支援此尺寸`, "不支援此圖片尺寸"),
    unknown_draft: "所選的圖片已失效，請重新選擇圖片",
    expired: "帳號登入已失效，請重新登入後再更換皮膚或披風",
    scale_too_large: withDetail(
      { percent: "number" },
      ({ percent }) => `目前螢幕的可用區域不足，無法以 ${percent}% 顯示介面。請選擇較小的縮放比例`,
      "目前螢幕的可用區域不足，無法以此縮放比例顯示介面。請選擇較小的縮放比例",
    ),
    bad_auth_server: withDetail({ url: "text" }, ({ url }) => `「${url}」不是有效的網址`, "填寫的伺服器位址不是有效的網址"),
    bad_proxy_host: withDetail({ host: "text" }, ({ host }) => `代理伺服器主機「${host}」無效。請只填寫主機名稱或 IP，連接埠另外填寫`, "代理伺服器主機無效。請只填寫主機名稱或 IP，連接埠另外填寫"),
    bad_proxy_port: withDetail({ port: "number" }, ({ port }) => `代理伺服器連接埠須在 1 到 65535 之間，不能是 ${port}`, "代理伺服器連接埠須在 1 到 65535 之間"),
    proxy_incomplete: "請同時填寫代理伺服器的主機與連接埠",
    bad_proxy_address: withDetail({ url: "text" }, ({ url }) => `代理伺服器位址「${url}」無效，請檢查主機與連接埠`, "代理伺服器位址無效，請檢查主機與連接埠"),
    java_missing: withDetail({ path: "text" }, ({ path }) => `${path} 已不存在，請選擇其他 Java`, "此 Java 已不存在，請選擇其他 Java"),
    world_missing: withDetail({ world: "text" }, ({ world }) => `存檔「${world}」不存在`, "此存檔不存在"),
    screenshot_missing: withDetail({ file_name: "text" }, ({ file_name }) => `螢幕截圖 ${file_name} 已不存在，可能已移動或刪除`, "此螢幕截圖已不存在，可能已移動或刪除"),
    launch_log_missing: "該次啟動的記錄檔已不再保留",
    not_launcher_output: `只能定位由${APP_NAME_ZH_TW}產生的檔案。檔案可能已移動或刪除`,
    dest_parent_missing: "匯出位置所在的資料夾不存在",
    dest_inside_world: "不能匯出到此存檔自身的資料夾中，請選擇其他位置",
    plugin_preview_expired: "安裝預覽已過期，請重新選擇外掛",
    plugin_changed: withDetail({ id: "text" }, ({ id }) => `外掛 ${id} 剛剛有變更，請重試`, "此外掛剛剛有變更，請重試"),
  },
  withDetail({ address: "text" }, ({ address }) => `「${address}」不是有效的伺服器位址`, "填入的內容中有無法使用的值，請檢查後重試。問題反覆出現時，請回報問題並附上錯誤訊息"),
);

export const BACKEND_ERROR_TEXT = {
  // ---------------------------------------------------------------- 通用
  cancelled: "操作已取消",
  invalid_argument: byKind(
    "field",
    {
      name: byKind("rule", INSTANCE_NAME, INVALID_ARGUMENT),
      pack_name: byKind(
        "rule",
        {
          empty: "請填寫整合包名稱",
          too_long: withDetail({ max: "number" }, ({ max }) => `整合包名稱最多 ${max} 個字元`, "整合包名稱過長"),
          control_char: "整合包名稱含有定位字元或其他控制字元，請刪除後重試",
        },
        INVALID_ARGUMENT,
      ),
      version: byKind(
        "rule",
        {
          empty: "請填寫版本號碼",
          too_long: withDetail({ max: "number" }, ({ max }) => `版本號碼最多 ${max} 個字元`, "版本號碼過長"),
          control_char: "版本號碼含有定位字元或其他控制字元，請刪除後重試",
        },
        INVALID_ARGUMENT,
      ),
      summary: byKind("rule", { too_long: withDetail({ max: "number" }, ({ max }) => `簡介最多 ${max} 個字元`, "簡介過長") }, INVALID_ARGUMENT),
      destination: byKind("rule", { empty: "請選擇輸出位置", relative: "輸出位置必須是從磁碟機代號開始的完整路徑" }, INVALID_ARGUMENT),
      level_name: byKind("reason", { empty: "請填寫存檔名稱", too_long: "存檔名稱最多 128 個字元", control_char: "存檔名稱含有換行或其他控制字元，請刪除後重試" }, INVALID_ARGUMENT),
    },
    INVALID_ARGUMENT,
  ),
  internal: INTERNAL,
  // Tauri 自己的错误、前端记下的失败：没有后端错误码
  unknown: INTERNAL,
  task_conflict: "相同的任務正在進行，請等候完成",
  task_journal_invalid: withDetail({ path: "text" }, ({ path }) => `無法讀取任務記錄 ${path}：檔案已損毀，或由其他版本儲存`, "無法讀取任務記錄：檔案已損毀，或由其他版本儲存"),
  io: withDetail({ path: "text" }, ({ path }) => `無法讀寫 ${path}`, "無法讀寫檔案或資料夾"),
  hash_mismatch: "檔案未通過總和檢查碼驗證",
  data_dir_missing: "未設定環境變數 LOCALAPPDATA，無法確定資料目錄的位置",
  base: "無法啟動網路元件，或無法處理下載網址或檔案的總和檢查碼",
  version_json_invalid: "無法解析版本 JSON，或它所繼承的版本不存在，或繼承關係形成迴圈",
  json_file_invalid: withDetail({ path: "text" }, ({ path }) => `無法解析 ${path}`, "無法解析 JSON 檔案"),
  system_clock: "系統時間超出範圍，請校正此電腦的日期與時間",
  platform_unsupported: "目前的作業系統不支援此功能。Microsoft 登入憑證只能在 Windows 上加密",
  memory_unavailable: "無法讀取此電腦的記憶體資訊",
  open_failed: withDetail({ path: "text" }, ({ path }) => `無法開啟 ${path}`, withDetail({ url: "text" }, ({ url }) => `無法開啟 ${url}`, "無法開啟資料夾或連結")),
  clipboard_failed: "無法複製到剪貼簿，剪貼簿可能正被其他程式使用。請稍後再試",

  // ---------------------------------------------------------------- 配置
  config_io: withDetail({ path: "text" }, ({ path }) => `無法讀寫設定檔 ${path}`, "無法讀寫設定檔"),
  config_invalid: withDetail({ path: "text" }, ({ path }) => `無法解析設定檔 ${path}`, "無法解析設定檔"),
  config_serialize: "無法產生要儲存的設定內容",

  // ---------------------------------------------------------------- 下载与网络
  download_failed: byKind("network", unreachable("下載來源"), withDetail({ status: "number" }, ({ status }) => `下載失敗，伺服器傳回 HTTP ${status}`, "下載失敗")),
  network_failed: byKind(
    "network",
    {
      connect: withDetail({ url: "text" }, ({ url }) => `無法連線到 ${url}`, "無法連線到伺服器"),
      timeout: withDetail({ url: "text" }, ({ url }) => `等候 ${url} 回應逾時`, "等候伺服器回應逾時"),
    },
    withDetail({ url: "text" }, ({ url }) => `對 ${url} 的請求失敗`, "網路請求失敗"),
  ),
  feed_invalid: withDetail({ url: "text" }, ({ url }) => `${url} 傳回的內容過大或無法解析`, "伺服器傳回的內容過大或無法解析"),
  remote_pack_unreadable: withDetail({ url: "text" }, ({ url }) => `無法讀取 ${url} 的整合包清單`, "無法讀取伺服器上的整合包清單"),
  curseforge_key_missing: "未設定 CurseForge API 金鑰，無法使用 CurseForge。請先設定環境變數 PETALFALL_CURSEFORGE_API_KEY",
  curseforge_key_rejected: `無法連線到 CurseForge，更新${APP_NAME_ZH_TW}後可能恢復`,
  distribution_blocked: withDetail({ files: "files" }, ({ files }) => `部分檔案的作者不允許啟動器下載，請到 CurseForge 網站手動下載：${listed(files)}`, "部分檔案的作者不允許啟動器下載，請到 CurseForge 網站手動下載"),

  // ---------------------------------------------------------------- 安装与加载器
  install_failed: byKind(
    "network",
    unreachable("下載來源"),
    byKind(
      "reason",
      {
        optifine_build_not_found: withDetail(
          { mc_version: "text", edition: "text" },
          ({ mc_version, edition }) => `找不到適用於 Minecraft ${mc_version} 的 OptiFine ${edition}`,
          "找不到所選的 OptiFine 版本",
        ),
        optifine_loader_unsupported: withDetail(
          { loader: "text" },
          ({ loader }) => `OptiFine 無法與 ${loader} 一起安裝，只能單獨安裝或與 Forge、NeoForge 一起安裝`,
          "OptiFine 只能單獨安裝或與 Forge、NeoForge 一起安裝",
        ),
        optifine_loader_incompatible: withDetail(
          { edition: "text", loader: "text", loader_version: "text" },
          ({ edition, loader, loader_version }) => `OptiFine ${edition} 不支援 ${loader} ${loader_version}`,
          "此 OptiFine 版本不支援所選的載入器版本",
        ),
        optifine_jar_mismatch: withDetail(
          { expected: "text", found: "text" },
          ({ expected, found }) => `OptiFine 檔案與所選版本不符：應為 ${expected}，實際為 ${found}`,
          withDetail({ expected: "text" }, ({ expected }) => `OptiFine 檔案與所選版本不符：應為 ${expected}，無法讀取檔案中的版本`, "OptiFine 檔案與所選版本不符"),
        ),
        optifine_patch_failed: withDetail({ exit_code: "number" }, ({ exit_code }) => `OptiFine 修補程式執行失敗（結束代碼 ${exit_code}）`, "OptiFine 修補程式執行失敗"),
      },
      byKind("stage", { metadata: "下載來源未傳回可用的內容" }, "安裝未完成：部分檔案無法下載或處理，或載入器的安裝程式執行失敗。如有使用相同載入器版本的遊戲正在執行，請結束該遊戲後重試"),
    ),
  ),
  install_unsafe_path: withDetail({ path: "text" }, ({ path }) => `版本檔案中的路徑「${path}」指向遊戲目錄以外的位置，已拒絕寫入`, "版本檔案中有指向遊戲目錄以外的路徑，已拒絕寫入"),
  loader_version_not_found: "載入器尚無適用於此遊戲版本的版本",
  loader_library_missing: withDetail({ path: "text" }, ({ path }) => `載入器附帶的檔案遺失或已損毀（${path}）。${LOADER_REINSTALL}`, `載入器附帶的檔案遺失或已損毀。${LOADER_REINSTALL}`),
  version_not_installed: withDetail({ id: "text" }, ({ id }) => `「${id}」尚未安裝`, "此版本尚未安裝"),

  // ---------------------------------------------------------------- Java 与显卡
  java_failed: byKind("network", unreachable(" Java 下載來源"), "無法偵測 Java，或無法下載 Java 執行環境"),
  java_missing: withDetail(
    { major: "number" },
    ({ major }) => `找不到 Java ${major}，且自動下載 Java 已關閉。請開啟自動下載，或手動安裝 Java ${major}`,
    "找不到所需版本的 Java，且自動下載 Java 已關閉。請開啟自動下載，或手動安裝",
  ),
  java_path_invalid: byKind(
    "reason",
    {
      not_absolute: withDetail({ path: "text" }, ({ path }) => `Java 路徑必須是完整路徑：${path}`, "Java 路徑必須是完整路徑"),
      not_java_executable: withDetail({ path: "text" }, ({ path }) => `只能新增 java.exe 或 javaw.exe：${path}`, "只能新增 java.exe 或 javaw.exe"),
      not_found: withDetail({ path: "text" }, ({ path }) => `${path} 不存在`, "此檔案不存在"),
      probe_failed: withDetail({ path: "text" }, ({ path }) => `無法將 ${path} 辨識為 Java`, "無法將此檔案辨識為 Java"),
      probe_timeout: withDetail({ path: "text" }, ({ path }) => `等候 ${path} 回報版本逾時`, "等候此 Java 回報版本逾時"),
    },
    "此 Java 無法使用",
  ),
  java_runtime_incomplete: withDetail({ path: "text", missing: "names" }, ({ path, missing }) => `${path} 缺少${listed(missing)}，此 Java 可能未完整安裝`, "此 Java 缺少部分檔案，可能未完整安裝"),
  gpu_query_failed: withDetail({ hresult: "text" }, ({ hresult }) => `無法讀取顯示卡資訊（${hresult}）`, "無法讀取顯示卡資訊"),

  // ---------------------------------------------------------------- 启动
  launch_failed: "無法啟動或結束遊戲處理程序，或無法讀取工作階段記錄檔",
  precheck_failed: "啟動前檢查發現問題，遊戲未啟動",
  quick_play_unsupported: byKind(
    "mode",
    {
      singleplayer: withDetail({ version_id: "text" }, ({ version_id }) => `「${version_id}」不支援直接進入存檔，Quick Play 需要 Minecraft 1.20 或更新的版本`, "此版本不支援直接進入存檔，Quick Play 需要 Minecraft 1.20 或更新的版本"),
      multiplayer: withDetail({ version_id: "text" }, ({ version_id }) => `「${version_id}」不支援直接加入伺服器`, "此版本不支援直接加入伺服器"),
    },
    "此版本不支援直接進入存檔或加入伺服器",
  ),
  world_name_unencodable: withDetail(
    { char: "text" },
    ({ char }) => `無法直接進入存檔：資料夾名稱中的「${char}」不在系統字碼頁中。請啟動遊戲後從單人遊戲清單進入，或重新命名資料夾`,
    "無法直接進入存檔：資料夾名稱中有系統字碼頁不支援的字元。請啟動遊戲後從單人遊戲清單進入，或重新命名資料夾",
  ),
  busy: byKind(
    "reason",
    {
      limit: gameBusy("同一時間只能執行一個遊戲"),
      loading: gameBusy("載入完成後才能啟動其他實例"),
      working_dir: gameBusy("它與此實例使用同一個遊戲資料夾。如需同時執行，請為其中一個開啟版本隔離"),
      reattaching: `${APP_NAME_ZH_TW}正在重新連接上次關閉前已在執行的遊戲，請稍後重試`,
    },
    "有其他遊戲正在啟動或執行，請稍後重試",
  ),
  java_pinned_missing: withDetail({ path: "text" }, ({ path }) => `找不到指定的 Java：${path}`, "找不到指定的 Java"),
  java_too_old: withDetail(
    { mc_version: "text", major: "number", current: "number" },
    ({ mc_version, major, current }) => `Minecraft ${mc_version} 需要 Java ${major} 或更新的版本，目前指定的是 Java ${current}`,
    "指定的 Java 版本過舊，無法執行此版本的 Minecraft",
  ),
  account_relogin: withDetail({ account: "text" }, ({ account }) => `${account} 的登入已失效，請重新登入`, "登入已失效，請重新登入"),
  account_refresh_network: "沒有網路連線，無法驗證帳號。請連線後重試",
  account_service_down: withDetail({ status: "number" }, ({ status }) => `登入服務暫時無法使用（HTTP ${status}），無法驗證帳號`, "登入服務暫時無法使用，無法驗證帳號"),
  account_app_not_approved: APP_NOT_APPROVED,
  account_client_id_missing: CLIENT_ID_MISSING,
  files_offline: withDetail({ count: "number" }, ({ count }) => `仍缺少 ${count} 個檔案，且無法連線到任何下載來源`, "仍缺少部分檔案，且無法連線到任何下載來源"),
  files_failed: withDetail({ count: "number" }, ({ count }) => `${count} 個檔案下載失敗`, "部分檔案下載失敗"),
  disk_full: withDetail({ drive: "text", needed_bytes: "number" }, ({ drive, needed_bytes }) => `${drive} 空間不足，仍需 ${formatBytes(needed_bytes)}`, "磁碟空間不足"),
  version_broken: "版本 JSON 缺少啟動進入點，或已損毀而無法解析",
  path_unsupported: withDetail(
    { char: "text", path: "text" },
    ({ char, path }) => `Java 無法讀取 ${path}，其中的「${char}」不在系統字碼頁中。請重新命名實例或更換遊戲目錄，避開此字元`,
    "路徑中有系統字碼頁不支援的字元，Java 無法讀取。請重新命名實例或更換遊戲目錄",
  ),
  spawn_failed: "無法啟動遊戲處理程序",
  pre_launch_failed: withDetail({ exit_code: "number" }, ({ exit_code }) => `啟動前命令以結束代碼 ${exit_code} 結束，已停止啟動`, "無法執行啟動前命令，已停止啟動"),
  natives_in_use: withDetail(
    { instance: "text" },
    ({ instance }) => `「${instance}」正在執行，且與此實例共用原生程式庫，本次啟動需要更新這些檔案。請先結束「${instance}」`,
    "另一個執行中的遊戲與此實例共用原生程式庫，本次啟動需要更新這些檔案。請先結束該遊戲",
  ),

  // ---------------------------------------------------------------- 游戏目录与数据格式
  invalid_game_directory: byKind(
    "problem",
    {
      empty: "遊戲目錄不能為空",
      not_absolute: withDetail({ path: "text" }, ({ path }) => `遊戲目錄必須是完整路徑：${path}`, "遊戲目錄必須是完整路徑"),
      contains_bang: withDetail({ path: "text" }, ({ path }) => `${path} 不能作為遊戲目錄：路徑中包含「!」時，Java 無法讀取該位置的遊戲檔案`, "路徑中包含「!」時，Java 無法讀取該位置的遊戲檔案，請更換遊戲目錄"),
      unavailable: withDetail({ path: "text" }, ({ path }) => `目前無法存取遊戲目錄 ${path}`, "目前無法存取遊戲目錄"),
    },
    "此遊戲目錄無法使用",
  ),
  // 带着 detail 时由 state/errors 写出目录与版本，走到这里的是任务日志里只有码的那些
  game_dir_data_too_new: () => DATA_FORMAT_TASK_FAILURE.game_dir_data_too_new,
  data_format_unreadable: () => DATA_FORMAT_TASK_FAILURE.data_format_unreadable,
  game_dir_changed: withDetail(
    { expected: "text", current: "text" },
    ({ expected, current }) => `此操作是在遊戲目錄 ${expected} 中發起的，目前的遊戲目錄是 ${current}。未變更任何內容`,
    "發起此操作後已切換遊戲目錄。未變更任何內容",
  ),

  // ---------------------------------------------------------------- 实例
  // 升级后退不回来、读不懂版本 JSON 或补不全、移不进回收站三种各有自己的 detail，其余是读写实例目录失败
  instance_failed: withDetail(
    { id: "text", revert: "text" },
    ({ id }) => `「${id}」的升級未完成，且未能完全回到升級前的狀態`,
    withDetail(
      { id: "text", reason: "text" },
      ({ id }) => `「${id}」的版本檔案遺失或已損毀，無法使用`,
      withDetail({ path: "text", reason: "text" }, ({ path }) => `無法將 ${path} 移至資源回收筒`, "無法讀寫實例的檔案"),
    ),
  ),
  instance_busy: byKind(
    "activity",
    {
      installing: instanceBusy("正在安裝"),
      repairing: instanceBusy("正在補齊檔案"),
      renaming: instanceBusy("正在重新命名"),
      deleting: instanceBusy("正在刪除"),
      launching: instanceBusy("正在啟動"),
      running: instanceBusy("正在執行"),
      modifying: instanceBusy("正在變更或匯出"),
      inherited: withDetail({ id: "text", used_by: "text" }, ({ id, used_by }) => `實例「${id}」正由「${used_by}」使用，請稍後重試`, instanceBusy("正由其他實例使用")),
      backing_up: instanceBusy("正在處理存檔"),
      moving: instanceBusy("正在移動到其他遊戲目錄"),
      cloning: instanceBusy("正在複製"),
      upgrading: instanceBusy("正在升級到其他遊戲版本"),
    },
    instanceBusy("正在使用中"),
  ),
  instance_has_dependents: withDetail({ id: "text", dependents: "names" }, ({ id, dependents }) => `無法重新命名或刪除「${id}」，有其他實例依賴它：${listed(dependents)}`, "無法重新命名或刪除此實例，有其他實例依賴它"),
  game_dir_cleaning: "正在清理遊戲目錄中不再使用的檔案，請稍後重試",
  instance_name_invalid: byKind("rule", INSTANCE_NAME, withDetail({ name: "text" }, ({ name }) => `實例名稱「${name}」無法使用`, "此實例名稱無法使用")),
  play_records_failed: withDetail({ renamed_to: "text" }, ({ renamed_to }) => `實例已重新命名為「${renamed_to}」，但未能更新遊玩記錄`, "實例已重新命名或刪除，但未能更新遊玩記錄"),
  template_source_empty: withDetail(
    { id: "text" },
    ({ id }) => `「${id}」的遊戲資料夾中尚無 options.txt 或伺服器清單。請先啟動一次遊戲再儲存`,
    "此實例的遊戲資料夾中尚無 options.txt 或伺服器清單。請先啟動一次遊戲再儲存",
  ),
  server_list_invalid: withDetail({ path: "text" }, ({ path }) => `無法解析伺服器清單 ${path}`, "無法解析伺服器清單"),
  game_settings_backup_missing: withDetail(
    { id: "text" },
    ({ id }) => `無法還原「${id}」的遊戲設定：找不到套用之前的備份`,
    "無法還原遊戲設定：找不到套用之前的備份",
  ),
  server_not_pinned: withDetail({ address: "text" }, ({ address }) => `伺服器「${address}」未釘選`, "此伺服器未釘選"),
  instance_move_blocked: within(
    "blocker",
    byKind(
      "kind",
      {
        same_directory: "無法移動實例：它已在目標遊戲目錄中",
        target_inside_source: "無法移動實例：目標遊戲目錄位於實例自己的資料夾內",
        name_taken: "無法移動實例：目標遊戲目錄中已有同名的版本",
        has_dependents: withDetail({ dependents: "names" }, ({ dependents }) => `無法移動實例，有其他實例依賴它：${listed(dependents)}`, "無法移動實例，有其他實例依賴它"),
        links: withDetail({ paths: "names" }, ({ paths }) => `無法移動實例，其中包含符號連結或目錄連接點：${listed(paths)}`, "無法移動實例，其中包含符號連結或目錄連接點"),
        base_conflict: withDetail(
          { bases: "names" },
          ({ bases }) => `無法移動實例，它依賴的版本在目標遊戲目錄中有同名但內容不同或已損毀的版本：${listed(bases)}`,
          "無法移動實例，它依賴的版本在目標遊戲目錄中有同名但內容不同或已損毀的版本",
        ),
        insufficient_space: noSpace("目標磁碟"),
        pending: "無法移動實例：上次的移動尚未完成",
        source_changed: "無法移動實例：發起移動後已切換遊戲目錄",
        data_too_new: `無法移動實例：目標遊戲目錄曾由較新版本的${APP_NAME_ZH_TW}使用`,
        data_format_unreadable: "無法移動實例：無法解析目標遊戲目錄中的資料格式記錄",
      },
      "無法移動實例",
    ),
  ),
  instance_move_verify_failed: withDetail({ path: "text" }, ({ path }) => `複製出的檔案 ${path} 與原始檔案不一致`, "複製出的檔案與原始檔案不一致"),
  instance_clone_blocked: within(
    "blocker",
    byKind(
      "kind",
      {
        not_ready: "無法複製實例：需要先修復它",
        links: withDetail({ paths: "names" }, ({ paths }) => `無法複製實例，其資料夾中包含符號連結或目錄連接點：${listed(paths)}`, "無法複製實例，其資料夾中包含符號連結或目錄連接點"),
        insufficient_space: noSpace("磁碟"),
      },
      "無法複製實例",
    ),
  ),
  instance_upgrade_blocked: within(
    "blocker",
    byKind(
      "kind",
      {
        not_ready: "無法升級實例：需要先修復它",
        not_isolated: "無法升級實例：未開啟版本隔離，它的模組與存檔和其他實例共用",
        has_dependents: withDetail({ dependents: "names" }, ({ dependents }) => `無法升級實例，有其他實例依賴它：${listed(dependents)}`, "無法升級實例，有其他實例依賴它"),
        external_loader: withDetail(
          { name: "text" },
          ({ name }) => `無法升級實例：其中安裝了 ${name}，只支援 Fabric、Quilt、Forge 與 NeoForge`,
          "無法升級實例：只支援 Fabric、Quilt、Forge 與 NeoForge",
        ),
        current_unknown: "無法升級實例：無法讀取目前的遊戲版本或載入器",
        same_as_current: "目標與目前的版本相同",
      },
      "無法升級實例",
    ),
  ),
  upgrade_not_revertible: withDetail(
    { id: "text" },
    ({ id }) => `無法將「${id}」回復至升級前：升級後實例又有變更，或升級記錄遺失或已損毀`,
    "無法回復至升級前：升級後實例又有變更，或升級記錄遺失或已損毀",
  ),

  // ---------------------------------------------------------------- 存档与备份
  world_not_found: withDetail({ version_id: "text", world: "text" }, ({ version_id, world }) => `「${version_id}」中找不到存檔「${world}」`, "找不到此存檔"),
  world_backup_not_found: withDetail({ id: "text", world: "text", file: "text" }, ({ id, world, file }) => `找不到「${id}」中存檔「${world}」的備份 ${file}`, "找不到此存檔備份"),
  world_backup_corrupt: withDetail({ path: "text" }, ({ path }) => `存檔備份 ${path} 已損毀，或包含無法解壓縮的項目`, "存檔備份已損毀，或包含無法解壓縮的項目"),
  world_in_use: withDetail({ path: "text" }, ({ path }) => `存檔 ${path} 正在遊戲中開啟，請結束遊戲後重試`, "此存檔正在遊戲中開啟，請結束遊戲後重試"),
  level_dat_unreadable: withDetail({ path: "text" }, ({ path }) => `無法讀取存檔檔案 ${path}，或其中沒有記錄資料包的啟用狀態`, "無法讀取存檔檔案，或其中沒有記錄資料包的啟用狀態"),
  world_restore_incomplete: withDetail(
    { path: "text", staged: "text" },
    ({ path, staged }) => `原存檔已移至資源回收筒，但還原出的存檔未能移到 ${path}，仍在 ${staged}`,
    "原存檔已移至資源回收筒，但還原出的存檔未能移到原位，仍在暫存資料夾中",
  ),
  world_backups_not_moved: withDetail(
    { renamed_to: "text", path: "text" },
    ({ renamed_to, path }) => `實例已重新命名為「${renamed_to}」，但存檔備份未能隨之移動，仍在 ${path}`,
    "實例已重新命名，但存檔備份未能隨之移動",
  ),
  world_unusable: byKind(
    "problem",
    {
      archive: withDetail({ path: "text" }, ({ path }) => `無法讀取 ${path}，檔案可能已損毀或不是 .zip 檔案`, "無法讀取壓縮檔，檔案可能已損毀或不是 .zip 檔案"),
      no_world: withDetail({ path: "text" }, ({ path }) => `${path} 中未找到存檔。存檔資料夾中應有 level.dat 檔案`, "未找到存檔。存檔資料夾中應有 level.dat 檔案"),
      level: withDetail({ world: "text" }, ({ world }) => `無法讀取存檔「${world}」的 level.dat，存檔可能已損毀`, "無法讀取存檔的 level.dat，存檔可能已損毀"),
      entry: withDetail({ path: "text", entry: "text" }, ({ path, entry }) => `${path} 中的「${entry}」無法安全複製`, "來源中有無法安全複製的項目"),
      gone: withDetail({ path: "text", world: "text" }, ({ path, world }) => `${path} 中已沒有存檔「${world}」，請重新選擇`, "所選的存檔已不在原處，請重新選擇"),
    },
    "所選的存檔無法使用",
  ),
  world_entry_unpackable: byKind(
    "rule",
    {
      symlink: withDetail({ path: "text", entry: "text" }, ({ path, entry }) => `${path} 中的「${entry}」是符號連結，無法打包`, WORLD_ENTRY_UNPACKABLE),
      not_unicode: withDetail({ path: "text", entry: "text" }, ({ path, entry }) => `${path} 中的「${entry}」名稱不是有效的 Unicode，無法打包`, WORLD_ENTRY_UNPACKABLE),
    },
    WORLD_ENTRY_UNPACKABLE,
  ),

  // ---------------------------------------------------------------- Mod 与资源平台
  mod_platform_failed: byKind(
    "network",
    { connect: "無法連線到 Modrinth 或 CurseForge", timeout: "等候 Modrinth 或 CurseForge 回應逾時" },
    "對 Modrinth 或 CurseForge 的請求失敗，或無法讀寫模組檔案",
  ),
  mod_version_not_found: withDetail(
    { platform: "text", project_id: "text", version_id: "text" },
    ({ platform, project_id, version_id }) => `${platform} 上找不到專案 ${project_id} 的版本 ${version_id}`,
    "平台上找不到此版本",
  ),
  mod_state_conflict: "無法啟用或停用模組：已存在同名檔案",
  mod_file_busy: withDetail({ path: "text" }, ({ path }) => `${path} 正由其他程式使用，可能是執行中的遊戲。請結束遊戲後重試`, "模組檔案正由其他程式使用，可能是執行中的遊戲。請結束遊戲後重試"),
  local_mod_refused: byKind(
    "reason",
    {
      not_jar: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} 不是 .jar 檔案`, LOCAL_MOD_REFUSED),
      unusable_name: withDetail({ file_name: "text" }, ({ file_name }) => `「${file_name}」不是可放入 mods 資料夾的檔案名稱`, LOCAL_MOD_REFUSED),
      not_file: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} 不是檔案`, LOCAL_MOD_REFUSED),
      empty: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} 是空的檔案`, LOCAL_MOD_REFUSED),
      name_taken: withDetail({ file_name: "text" }, ({ file_name }) => `mods 資料夾中已有 ${file_name}。請先移除該檔案再新增`, LOCAL_MOD_REFUSED),
      mod_installed: withDetail({ existing: "text" }, ({ existing }) => `實例中已有相同的模組（${existing}）。請先移除該模組再新增`, LOCAL_MOD_REFUSED),
    },
    LOCAL_MOD_REFUSED,
  ),
  local_pack_refused: byKind(
    "reason",
    {
      not_pack: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} 不是資源包或光影`, LOCAL_PACK_REFUSED),
      data_pack: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} 是資料包。資料包需要放入存檔的 datapacks 資料夾`, LOCAL_PACK_REFUSED),
      modpack: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} 是整合包。請在探索頁匯入`, LOCAL_PACK_REFUSED),
      unreadable: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} 無法作為壓縮檔讀取`, LOCAL_PACK_REFUSED),
      unusable_name: withDetail({ file_name: "text", folder: "text" }, ({ file_name, folder }) => `「${file_name}」不是可放入 ${folder} 資料夾的名稱`, LOCAL_PACK_REFUSED),
      name_taken: withDetail({ file_name: "text", folder: "text" }, ({ file_name, folder }) => `${folder} 資料夾中已有 ${file_name}。請先移除該檔案再新增`, LOCAL_PACK_REFUSED),
    },
    LOCAL_PACK_REFUSED,
  ),
  pack_settings_missing: byKind(
    "kind",
    {
      resource_pack: "遊戲尚未產生 options.txt。請啟動一次遊戲後再啟用資源包",
      shader: "光影模組尚未產生設定檔。請啟動一次遊戲後再切換光影",
    },
    "遊戲尚未產生設定檔。請啟動一次遊戲後重試",
  ),
  pack_folder_is_pool: byKind(
    "kind",
    {
      resource_pack: withDetail({ instances: "names" }, ({ instances }) => `${listed(instances)}的資源包資料夾就是共用池，請改為從共用池移除`, PACK_FOLDER_IS_POOL),
      shader: withDetail({ instances: "names" }, ({ instances }) => `${listed(instances)}的光影資料夾就是共用池，請改為從共用池移除`, PACK_FOLDER_IS_POOL),
    },
    PACK_FOLDER_IS_POOL,
  ),
  unsafe_file_name: withDetail({ platform: "text", file_name: "text" }, ({ platform, file_name }) => `${platform} 傳回了不安全的檔案名稱「${file_name}」`, "平台傳回了不安全的檔案名稱"),
  mod_file_unsupported: withDetail(
    { platform: "text", file_name: "text" },
    ({ platform, file_name }) => `${platform} 的「${file_name}」不是 .jar 檔案，因此未安裝。此版本只支援 .jar 格式的模組`,
    "該檔案不是 .jar 檔案，因此未安裝。此版本只支援 .jar 格式的模組",
  ),

  // ---------------------------------------------------------------- 整合包导入与导出
  modpack_unsupported_extension: withDetail({ path: "text" }, ({ path }) => `不支援 ${path}，只能匯入 .mrpack 與 .zip 檔案`, "只能匯入 .mrpack 與 .zip 檔案"),
  modpack_manifest_missing: withDetail({ path: "text" }, ({ path }) => `${path} 中沒有可辨識的整合包清單`, "壓縮檔中沒有可辨識的整合包清單"),
  modpack_manifest_invalid: withDetail(
    { document: "text" },
    ({ document }) => `無法解析整合包中的 ${document}`,
    withDetail({ path: "text" }, ({ path }) => `整合包清單中有重複的路徑「${path}」`, "無法解析整合包清單，或其中有重複的路徑"),
  ),
  modpack_corrupt: withDetail({ path: "text" }, ({ path }) => `整合包檔案 ${path} 不完整或已損毀`, "整合包檔案不完整或已損毀"),
  modpack_unsupported_compression: withDetail(
    { entry: "text", method: "number" },
    ({ entry, method }) => `整合包中的「${entry}」使用了不支援的壓縮方式（方法編號 ${method}）。請使用整合包作者發布的原始檔案`,
    "整合包使用了不支援的壓縮方式。請使用整合包作者發布的原始檔案",
  ),
  modpack_unsafe_path: withDetail(
    { path: "text" },
    ({ path }) => `無法安裝整合包中的「${path}」：它是不安全的路徑或符號連結，或與實例自己的版本檔案衝突。如為衝突，請改用其他實例名稱重新匯入`,
    "整合包中有不安全的路徑或符號連結，或有檔案與實例自己的版本檔案衝突。如為衝突，請改用其他實例名稱重新匯入",
  ),
  modpack_base_occupied: withDetail(
    { id: "text", inherited_by: "names" },
    ({ id, inherited_by }) =>
      `遊戲目錄中已有名為「${id}」的版本，但不是此整合包需要的版本。匯入將取代它的檔案，而這些版本以它為基礎：${listed(inherited_by)}。如需匯入此整合包，請先移動或刪除這些版本；如仍無法匯入，再重新命名「${id}」`,
    withDetail(
      { id: "text" },
      ({ id }) => `遊戲目錄中已有名為「${id}」的版本，但不是此整合包需要的版本，匯入將取代它的檔案。請先重新命名該版本再匯入`,
      "遊戲目錄中已有與此整合包所需版本同名的另一個版本，匯入將取代它的檔案。請先重新命名該版本再匯入",
    ),
  ),
  modpack_export_unsupported: byKind(
    "reason",
    {
      version_unknown: "無法辨識此實例的遊戲版本，不能寫入整合包",
      loader_unsupported: withDetail(
        { loader: "text" },
        ({ loader }) => `整合包格式不支援 ${loader}，只支援 Fabric、Quilt、Forge 與 NeoForge`,
        "整合包格式只支援 Fabric、Quilt、Forge 與 NeoForge",
      ),
      loader_version_unknown: "無法辨識載入器版本，不能寫入整合包",
      multiple_loaders: "此實例安裝了多個載入器，整合包只能包含一個",
      incomplete: "此實例未完整安裝，請先修復再匯出",
    },
    "此實例無法匯出為整合包",
  ),
  modpack_export_check_failed: "匯出的整合包未通過驗證，已刪除",

  // ---------------------------------------------------------------- 从其他启动器导入
  foreign_instance_invalid: withDetail({ path: "text" }, ({ path }) => `無法解析 ${path}，內容無效`, "無法解析此實例的檔案"),
  foreign_instance_unsupported: withDetail(
    { dir: "text" },
    ({ dir }) => `無法匯入 ${dir}：它可能不是其他啟動器的實例，也可能不完整、使用了不支援的載入器，或有檔案與新實例的名稱衝突`,
    "無法匯入此實例：它可能不完整、使用了不支援的載入器，或有檔案與新實例的名稱衝突",
  ),

  // ---------------------------------------------------------------- 整合包就地更新
  modpack_sync_not_platform: withDetail({ id: "text" }, ({ id }) => `「${id}」不是由平台整合包匯入的，無法就地更新`, "此實例不是由平台整合包匯入的，無法就地更新"),
  modpack_sync_platform_unsupported: withDetail({ platform: "text" }, ({ platform }) => `尚不支援就地更新 ${platform} 的整合包`, "尚不支援就地更新此平台的整合包"),
  modpack_sync_isolation_off: withDetail({ id: "text" }, ({ id }) => `「${id}」未開啟版本隔離，就地更新會變更其他實例共用的檔案，已停止`, "此整合包需要開啟版本隔離"),
  modpack_sync_alias: withDetail({ path: "text" }, ({ path }) => `${path} 是目錄連接點或符號連結，已停止就地更新，未變更任何檔案`, "實例中有目錄連接點或符號連結，已停止就地更新，未變更任何檔案"),
  modpack_sync_protected_path: "整合包要寫入受保護的位置（存檔、螢幕截圖、記錄檔或實例自己的版本檔案），已拒絕",
  modpack_sync_pending: withDetail(
    { id: "text" },
    ({ id }) => `「${id}」上次的整合包操作未完成。請在實例頁面的整合包卡片中繼續，或回到中斷前的版本`,
    "此實例上次的整合包操作未完成。請在實例頁面的整合包卡片中繼續，或回到中斷前的版本",
  ),
  modpack_sync_plan_changed: "要更新的內容與先前確認的不同，請重新檢視後再確認",
  modpack_sync_unverified: "無法核對整合包的部分資訊，本次不更新",
  modpack_sync_version_mismatch: withDetail({ version_id: "text", project_id: "text" }, ({ version_id, project_id }) => `版本 ${version_id} 不屬於專案 ${project_id}`, "此版本不屬於此整合包"),
  modpack_sync_version_unavailable: withDetail({ version_id: "text" }, ({ version_id }) => `平台上已無法取得版本 ${version_id}`, "平台上已無法取得此版本"),
  modpack_sync_pack_mismatch: withDetail(
    { expected: "text", actual: "text" },
    ({ expected, actual }) => `下載的整合包與平台提供的總和檢查碼不符（應為 ${expected}，實際為 ${actual}）`,
    "下載的整合包與平台提供的總和檢查碼不符",
  ),
  modpack_sync_backfill_unavailable: withDetail(
    { version_id: "text" },
    ({ version_id }) => `當初匯入的版本（${version_id}）在平台上已無法取得，無法就地更新。可重新匯入整合包，建立新的實例`,
    "當初匯入的版本在平台上已無法取得，無法就地更新。可重新匯入整合包，建立新的實例",
  ),
  modpack_sync_no_backup: "沒有可以回到的上一版",
  modpack_sync_rollback_unlisted: "上一版已不在平台的版本清單中，需要確認後才能回到該版本",
  modpack_sync_disk_space: noSpace("磁碟"),
  modpack_sync_nothing_pending: withDetail({ id: "text" }, ({ id }) => `「${id}」沒有未完成的更新`, "此實例沒有未完成的更新"),
  modpack_sync_adopt_unavailable: "無法取得所選設定檔在整合包目前版本中的內容，請重新開啟更新記錄後再選取，或先更新整合包",
  // 带着 detail 时 state/errors 先按同一张表写好了
  pack_file_unavailable: (detail) => fileUnavailableText(String(detail.state)),
  pack_link_invalid: withDetail({ url: "text" }, ({ url }) => `無法將 ${url} 辨識為整合包連結`, "無法辨識整合包連結"),
  pack_hash_mismatch: withDetail(
    { expected: "text", actual: "text" },
    ({ expected, actual }) => `整合包與連結中的總和檢查碼不符（應以 ${expected} 開頭，實際為 ${actual}）`,
    "整合包與連結中的總和檢查碼不符",
  ),
  pack_updates_suspended: byKind(
    "scope",
    {
      auto: "目前已暫停整合包的自動更新",
      apply: "目前已暫停所有整合包更新",
      source: byKind("platform", { modrinth: "目前已暫停 Modrinth 整合包的更新", curseforge: "目前已暫停 CurseForge 整合包的更新" }, "目前已暫停此來源的整合包更新"),
    },
    "目前已暫停整合包更新",
  ),
  pack_preview_stale: withDetail({ id: "text" }, ({ id }) => `「${id}」的自動更新預覽已過期，請重新確認`, "自動更新預覽已過期，請重新確認"),
  pack_revoked: byKind(
    "scope",
    {
      project: withDetail({ id: "text" }, ({ id }) => `「${id}」對應的整合包已遭撤銷（所有版本）`, "此整合包已遭撤銷（所有版本）"),
      version: withDetail({ id: "text" }, ({ id }) => `「${id}」對應的整合包版本已遭撤銷`, "此整合包版本已遭撤銷"),
      file: withDetail({ id: "text" }, ({ id }) => `「${id}」對應的整合包中有檔案已遭撤銷`, "此整合包中有檔案已遭撤銷"),
      signer: withDetail({ id: "text" }, ({ id }) => `「${id}」對應整合包的簽章金鑰已遭撤銷`, "此整合包的簽章金鑰已遭撤銷"),
    },
    "此整合包已遭撤銷",
  ),

  // ---------------------------------------------------------------- 自托管的签名整合包
  signed_link_invalid: "訂閱連結無效，請向服主確認完整連結",
  signed_manifest_unreachable: withDetail({ url: "text" }, ({ url }) => `無法從 ${url} 取得整合包清單`, "無法取得整合包清單"),
  signed_manifest_invalid: byKind(
    "reason",
    {
      text_length: byKind(
        "field",
        { pack_name: withDetail({ max: "number" }, ({ max }) => `整合包名稱的長度須在 1 到 ${max} 個字元之間`, SIGNED_MANIFEST_INVALID) },
        SIGNED_MANIFEST_INVALID,
      ),
      control_char: byKind(
        "field",
        {
          pack_name: withDetail({ text: "text" }, ({ text }) => `整合包名稱「${text}」含有定位字元或其他控制字元，請刪除後重試`, SIGNED_MANIFEST_INVALID),
          group_name: withDetail({ text: "text" }, ({ text }) => `群組名稱「${text}」含有定位字元或其他控制字元，請刪除後重試`, SIGNED_MANIFEST_INVALID),
          server_name: withDetail({ text: "text" }, ({ text }) => `伺服器名稱「${text}」含有定位字元或其他控制字元，請刪除後重試`, SIGNED_MANIFEST_INVALID),
        },
        SIGNED_MANIFEST_INVALID,
      ),
      valid_days: withDetail({ max: "number" }, ({ max }) => `有效天數須在 1 到 ${max} 之間`, SIGNED_MANIFEST_INVALID),
      server_address: withDetail({ address: "text" }, ({ address }) => `「${address}」不是有效的伺服器位址，請檢查主機與連接埠`, SIGNED_MANIFEST_INVALID),
      file_too_large: withDetail(
        { path: "text", size: "number", max: "number" },
        ({ path, size, max }) => `檔案 ${path} 過大，無法發布：大小為 ${formatBytes(size)}，上限為 ${formatBytes(max)}`,
        SIGNED_MANIFEST_INVALID,
      ),
      file_changed: withDetail({ path: "text" }, ({ path }) => `發布期間檔案 ${path} 的內容有變更，已停止發布。請確認沒有其他程式正在使用此檔案，然後重試`, SIGNED_MANIFEST_INVALID),
    },
    SIGNED_MANIFEST_INVALID,
  ),
  signed_needs_newer_launcher: `此整合包需要較新版本的${APP_NAME_ZH_TW}，請先更新${APP_NAME_ZH_TW}`,
  signed_signature_invalid: "整合包清單未通過簽章驗證，已拒絕套用",
  signed_unknown_signer: withDetail({ key_id: "text" }, ({ key_id }) => `整合包清單由未知的簽署者簽署（金鑰識別碼 ${key_id}）`, "整合包清單由未知的簽署者簽署"),
  signed_signer_revoked: "此整合包的簽章金鑰已遭撤銷",
  signed_preview_stale: "訂閱預覽已過期，請重新確認",
  signed_host_refused: "網址指向未允許的主機，已拒絕下載",
  signed_not_subscribed: withDetail({ id: "text" }, ({ id }) => `「${id}」未訂閱自行託管的整合包`, "此實例未訂閱自行託管的整合包"),
  signed_restricted_files_disabled: withDetail(
    { count: "number" },
    ({ count }) => `此整合包有 ${count} 個檔案的作者不允許啟動器下載。如需同步，請在「設定 > ${SETTINGS_SECTION_LABEL.download}」中開啟「自動下載受限的 CurseForge 檔案」後重試`,
    `此整合包有部分檔案的作者不允許啟動器下載。如需同步，請在「設定 > ${SETTINGS_SECTION_LABEL.download}」中開啟「自動下載受限的 CurseForge 檔案」後重試`,
  ),
  signed_http_only_downloads: withDetail(
    { path: "text" },
    ({ path }) => `整合包清單使用 HTTPS，但「${path}」只有未加密的 HTTP 下載網址。HTTPS 訂閱不會以未加密的方式下載檔案，請聯絡服主改用 HTTPS 網址`,
    "整合包清單使用 HTTPS，但部分檔案只有未加密的 HTTP 下載網址。HTTPS 訂閱不會以未加密的方式下載檔案，請聯絡服主改用 HTTPS 網址",
  ),
  publisher_passphrase_wrong: "私密金鑰的通行碼不正確",
  publisher_backup_required: "簽章金鑰尚未匯出備份檔案，無法發布整合包",
  publisher_backup_invalid: "無法讀取簽章金鑰的備份檔案，請確認所選檔案是否完整",
  publisher_key_mismatch: "備份檔案中的金鑰與目前清單的簽署者不符",
  publisher_exists: withDetail({ pack_id: "text" }, ({ pack_id }) => `此電腦上已有整合包識別碼「${pack_id}」的簽章金鑰`, "此電腦上已有此整合包識別碼的簽章金鑰"),
  publisher_epoch_exhausted: "簽章金鑰的更換次數已達上限，無法再更換",
  publisher_key_failed: "無法產生或使用簽章金鑰",
  publisher_signer_corrupt: "此電腦上儲存的簽章私密金鑰已損毀",
  publish_destination_not_empty: withDetail({ path: "text" }, ({ path }) => `發布資料夾 ${path} 不是空的`, "發布資料夾不是空的"),

  // ---------------------------------------------------------------- 崩溃排查
  bisect_unsupported: byKind(
    "reason",
    {
      no_loader: withDetail({ id: "text" }, ({ id }) => `「${id}」未安裝載入器，沒有可排查的模組`, "此實例未安裝載入器，沒有可排查的模組"),
      no_enabled_mods: withDetail({ id: "text" }, ({ id }) => `「${id}」沒有已啟用的模組可排查`, "此實例沒有已啟用的模組可排查"),
    },
    "此實例無法排查問題模組",
  ),
  bisect_no_space: withDetail(
    { path: "text", needed: "number", available: "number" },
    ({ path, needed, available }) => `磁碟空間不足：排查需要複製約 ${formatBytes(needed)}，${path} 所在的磁碟只有 ${formatBytes(available)} 可用`,
    "磁碟空間不足，無法複製實例進行排查",
  ),
  bisect_busy: withDetail({ version_id: "text" }, ({ version_id }) => `「${version_id}」正在排查問題模組，同一時間只能進行一項排查`, "已有實例正在排查問題模組，同一時間只能進行一項排查"),

  // ---------------------------------------------------------------- 更新
  updater_unsupported: byKind(
    "reason",
    {
      debug_build: `${APP_NAME_ZH_TW}的開發組建無法自動更新`,
      missing_pubkey: `此版本未內建驗證更新用的公開金鑰，${UPDATES_OFF}`,
      signed_version_not_required: `此版本未要求更新套件的簽章包含版本號碼，無法防止更新被替換為舊版本，${UPDATES_OFF}`,
      downgrades_allowed: `此版本的更新設定允許安裝與目前相同或更舊的版本，無法防止更新被替換為舊版本，${UPDATES_OFF}`,
      unknown_channel: `此版本號碼不屬於任何更新通道，${UPDATES_OFF}`,
      pubkey_mismatch: `驗證更新用的公開金鑰與此版本所屬的通道不符，${UPDATES_OFF}`,
    },
    `此版本的${APP_NAME_ZH_TW}無法自動更新`,
  ),
  update_check_failed: byKind(
    "network",
    unreachable("更新伺服器"),
    withDetail({ status: "number" }, ({ status }) => `更新伺服器傳回了異常的狀態（HTTP ${status}）`, "更新伺服器未傳回可用的更新清單"),
  ),
  update_not_available: "目前沒有可更新或切換的版本，或可用的版本已變更。請重新檢查更新",
  update_download_failed: byKind("network", unreachable("更新伺服器"), "無法從任何來源下載更新"),
  update_signature_invalid: "更新套件未通過驗證，已捨棄",
  update_not_ready: "更新尚未下載完成，或下載的更新套件無法安裝到目前的版本上",
  update_install_failed: "無法啟動更新安裝程式",
  update_busy: "正在下載或安裝更新，請等候完成",
  update_superseded: "此期間已變更更新通道，本次結果已捨棄",
  update_source_stale: withDetail({ seen: "text" }, ({ seen }) => `${SOURCE_BEHIND}：傳回的版本比此電腦先前取得的 ${seen} 舊`, `${SOURCE_BEHIND}：傳回的版本比此電腦先前取得的版本舊`),
  update_data_too_new: withDetail({ version: "text" }, ({ version }) => `${version} 無法讀取此電腦上現有的資料，因此未安裝`, "該版本無法讀取此電腦上現有的資料，因此未安裝"),
  update_below_floor: `${SOURCE_BEHIND}：目標通道上的版本低於此版本允許的最低版本，或比此電腦先前取得的版本舊`,
  update_switch_target_unsupported: withDetail({ version: "text" }, ({ version }) => `無法透過切換通道直接安裝 ${version}`, "無法透過切換通道直接安裝該版本"),

  // ---------------------------------------------------------------- 插件
  plugin_unavailable: "此版本不包含外掛系統",
  plugin_system_disabled: "外掛系統未開啟",
  plugin_runtime_off: "外掛執行階段已從遠端停用",
  plugin_developer_mode_required: "需要先開啟開發人員模式",
  plugin_not_found: withDetail({ id: "text" }, ({ id }) => `外掛 ${id} 尚未安裝`, "此外掛尚未安裝"),
  plugin_disabled: withDetail({ id: "text" }, ({ id }) => `外掛 ${id} 已停用`, "此外掛已停用"),
  plugin_permission_denied: withDetail({ id: "text", permission: "text" }, ({ id, permission }) => `外掛 ${id} 沒有 ${permission} 權限`, "此外掛沒有該權限"),
  plugin_package_invalid: "外掛套件無效",
  plugin_signature_invalid: "外掛或外掛索引的簽章無效",
  plugin_publisher_changed: withDetail({ id: "text" }, ({ id }) => `外掛 ${id} 的發布者金鑰與已安裝的版本不符`, "此外掛的發布者金鑰與已安裝的版本不符"),
  plugin_needs_newer_launcher: `此外掛需要較新版本的${APP_NAME_ZH_TW}`,
  plugin_revoked: withDetail({ id: "text" }, ({ id }) => `外掛 ${id} 已撤回`, "此外掛已撤回"),
  plugin_call_failed: byKind(
    "failure",
    { timeout: "外掛回應逾時", memory: "外掛佔用的記憶體超過上限", exception: "外掛執行時發生錯誤", crashed: "外掛意外終止", cancelled: "外掛呼叫已取消" },
    "外掛呼叫失敗",
  ),
  plugin_invalid_view: withDetail({ id: "text" }, ({ id }) => `外掛 ${id} 提供的介面無效`, "外掛提供的介面無效"),
  plugin_index_unavailable: "外掛索引無法使用",

  // ---------------------------------------------------------------- 账户与登录
  Base: "處理帳號時無法使用檔案或網路元件",
  Http: byKind("network", unreachable("帳號服務"), "對帳號服務的請求失敗"),
  Parse: "無法解析帳號服務的回應",
  Response: "帳號服務傳回了非預期的回應",
  DeviceCodeExpired: "代碼已過期，請重新開始登入",
  AuthorizationDeclined: "本次登入授權已遭拒絕",
  OAuth: withDetail({ error: "text", description: "text" }, ({ error, description }) => `Microsoft 登入失敗：${error} - ${description}`, "Microsoft 登入失敗"),
  XstsBanned: withDetail({ xerr: "number" }, ({ xerr }) => `此 Xbox 帳號已遭停權，無法登入（XErr ${xerr}）`, "此 Xbox 帳號已遭停權，無法登入"),
  XstsNoXboxAccount: withDetail(
    { xerr: "number" },
    ({ xerr }) => `此 Microsoft 帳號尚未建立 Xbox 個人檔案，請先在瀏覽器中登入一次 Xbox（XErr ${xerr}）`,
    "此 Microsoft 帳號尚未建立 Xbox 個人檔案，請先在瀏覽器中登入一次 Xbox",
  ),
  XstsRegionUnavailable: withDetail({ xerr: "number" }, ({ xerr }) => `此帳號所在的國家或地區不支援 Xbox Live（XErr ${xerr}）`, "此帳號所在的國家或地區不支援 Xbox Live"),
  XstsAdultVerificationRequired: withDetail({ xerr: "number" }, ({ xerr }) => `此帳號需要完成成人身分驗證後才能使用（XErr ${xerr}）`, "此帳號需要完成成人身分驗證後才能使用"),
  XstsChildAccount: withDetail(
    { xerr: "number" },
    ({ xerr }) => `此帳號是未成年帳號，請家庭群組召集人先將它加入家庭群組（XErr ${xerr}）`,
    "此帳號是未成年帳號，請家庭群組召集人先將它加入家庭群組",
  ),
  XstsUnknown: withDetail({ xerr: "number" }, ({ xerr }) => `Xbox 授權失敗，無法辨識的錯誤碼 XErr ${xerr}`, "Xbox 授權失敗，無法辨識錯誤碼"),
  MinecraftProfileNotFound: "此帳號未擁有 Minecraft，或尚未建立遊戲個人檔案",
  ReloginRequired: "登入已失效，請重新登入",
  ServiceUnavailable: withDetail({ status: "number" }, ({ status }) => `登入服務暫時無法使用（HTTP ${status}）`, "登入服務暫時無法使用"),
  AppNotApproved: APP_NOT_APPROVED,
  MsaClientIdMissing: CLIENT_ID_MISSING,
  InvalidUsername: "無法使用此離線使用者名稱。長度須為 1 到 16 個字元，且不能包含雙引號",
  Yggdrasil: withDetail({ error_message: "text" }, ({ error_message }) => `驗證伺服器拒絕了請求：${error_message}`, "驗證伺服器拒絕了請求"),
  AccountNotFound: withDetail({ uuid: "text" }, ({ uuid }) => `帳號 ${uuid} 不存在`, "此帳號不存在"),
  CredentialSerialize: "無法產生要儲存的登入憑證",
  CredentialDeserialize: "無法讀取登入憑證，憑證檔案可能已損毀",
  Dpapi: "Windows 無法加密或解密登入憑證（DPAPI）",
  YggdrasilNoProfile: "此帳號尚無遊戲角色，請先在驗證伺服器的網站上建立角色",
  NotYggdrasilServer: withDetail({ url: "text" }, ({ url }) => `${url} 不是外置登入的驗證伺服器`, "此位址不是外置登入的驗證伺服器"),
  OfflineStoreSerialize: "無法產生要儲存的離線帳號資料",
  OfflineStoreDeserialize: withDetail({ path: "text" }, ({ path }) => `無法解析離線帳號檔案 ${path}，檔案可能已損毀`, "無法解析離線帳號檔案，檔案可能已損毀"),
  RateLimited: withDetail({ retry_after: "number" }, ({ retry_after }) => `請求過於頻繁，伺服器暫時拒絕。請在 ${retry_after} 秒後重試`, "請求過於頻繁，伺服器暫時拒絕，請稍後重試"),
  TextureRejected: withDetail({ status: "number", error_message: "text" }, ({ status, error_message }) => `皮膚服務拒絕了本次更換（HTTP ${status}）：${error_message}`, "皮膚服務拒絕了本次更換"),
  TextureUploadNotAllowed: byKind(
    "texture",
    { skin: `驗證伺服器不允許從${APP_NAME_ZH_TW}上傳皮膚`, cape: `驗證伺服器不允許從${APP_NAME_ZH_TW}上傳披風` },
    `驗證伺服器不允許從${APP_NAME_ZH_TW}上傳皮膚或披風`,
  ),
} satisfies Readonly<Record<keyof typeof en.BACKEND_ERROR_TEXT, ErrorText>>;

export const unrecognizedError = ((code) => `發生錯誤（${code}）`) satisfies typeof en.unrecognizedError;

export const FILE_FAILURE_TEXT = {
  notFound: "檔案已不存在",
  denied: "沒有存取檔案的權限",
  inUse: "檔案正由其他程式使用",
  diskFull: "磁碟空間不足",
  other: "無法讀取或變更檔案",
} satisfies Readonly<Record<keyof typeof en.FILE_FAILURE_TEXT, string>>;

export const LAUNCH_CAUSE_TEXT = {
  client_jar_missing: "缺少用戶端 jar，且沒有提供下載網址",
  request: ({ url }) => `對 ${url} 的請求失敗`,
  status: ({ url, status }) => `伺服器對 ${url} 傳回 HTTP ${status}`,
  incomplete: ({ url, expected, actual }) => `${url} 未下載完整（應為 ${expected} 位元組，實際收到 ${actual} 位元組）`,
  size_mismatch: ({ url, expected, actual }) => `${url} 的檔案大小不符（應為 ${expected} 位元組，實際為 ${actual} 位元組）`,
  checksum: ({ algorithm, expected, actual }) => `檔案未通過 ${algorithm} 驗證（應為 ${expected}，實際為 ${actual}）`,
  io: ({ path }) => `無法讀寫 ${path}`,
  archive: ({ path }) => `無法讀取壓縮檔 ${path}`,
  unsafe_path: ({ path }) => `路徑 ${path} 位於遊戲目錄之外，已拒絕寫入`,
  java_list: ({ major }) => `無法取得 Java ${major} 的檔案清單`,
  java_unusable: ({ major }) => `剛下載的 Java ${major} 無法執行`,
  authlib_info: ({ url }) => `無法解析 ${url} 提供的 authlib-injector 組建資訊`,
  authlib_checksum: "下載的 authlib-injector 未通過總和檢查碼驗證",
  spawn: ({ program, error }) => `無法啟動 ${program}：${error}`,
  other: "原因請見完整記錄檔",
} satisfies LaunchCauseText;
