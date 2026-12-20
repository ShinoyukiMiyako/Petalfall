// 后端给的原因与发布进度的繁体译表。

import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./backend-reasons.zh-CN";

const because = (cause: string | null) => (cause === null ? "" : `：${cause}`);

export const UNSAFE_PATH_COPY = {
  empty: "路徑是空的",
  absolute: "是絕對路徑",
  backslash: "含有反斜線",
  colon: "含有冒號（磁碟機代號或替代資料流）",
  empty_segment: "含有空的區段",
  dot_segment: "含有 . 或 .. 區段",
  trailing_dot_or_space: "有區段以句點或空格結尾",
  separator: "含有路徑分隔符號",
} satisfies Copy<typeof zh.UNSAFE_PATH_COPY>;

export const JSON_PROBLEM_COPY = {
  value: ({ line, column }) => `第 ${line} 行第 ${column} 欄的值無效`,
  syntax: ({ line, column }) => `JSON 格式無效（第 ${line} 行第 ${column} 欄）`,
} satisfies Copy<typeof zh.JSON_PROBLEM_COPY>;

export const EXPECTED_TYPE_COPY = {
  bool: "布林值",
  number: "數字",
  string: "字串",
  string_or_number: "字串或數字",
  string_array: "字串陣列",
} satisfies Copy<typeof zh.EXPECTED_TYPE_COPY>;

export const IGNORED_REASON_COPY = {
  no_counterpart: `${APP_NAME_ZH_TW}沒有對應的設定項目`,
  enter_manually: "不會自動匯入，可在實例設定中自行填寫",
  max_memory_only: `${APP_NAME_ZH_TW}只設定最大記憶體`,
  maximized_window: `${APP_NAME_ZH_TW}不支援以最大化視窗啟動`,
  custom_running_dir: `${APP_NAME_ZH_TW}不支援自訂執行目錄`,
  invalid_value: "值無效",
  pcl_java_elsewhere: `PCL 將此項目儲存在其他檔案中，${APP_NAME_ZH_TW}無法讀取`,
  hmcl_unknown_value: ({ value }) => `無法辨識 HMCL 中的值 ${value}`,
  hmcl_java_by_version: `HMCL 依版本號碼選擇 Java，${APP_NAME_ZH_TW}沒有對應的設定項目`,
  hmcl_java_path_unsaved: "HMCL 未儲存所選 Java 的路徑",
  zero_memory: "最大記憶體為 0 MB",
  java_not_absolute: ({ path }) => `Java 路徑不是絕對路徑：${path}`,
  java_not_found: ({ path }) => `找不到 ${path}`,
  java_not_in_folder: ({ path }) => `${path} 中找不到 Java`,
  not_java: ({ path }) => `${path} 不是 Java 執行檔`,
  window_out_of_range: ({ width, height }) => `視窗大小 ${width} × ${height} 超出${APP_NAME_ZH_TW}允許的範圍`,
} satisfies Copy<typeof zh.IGNORED_REASON_COPY>;

export const UNSUPPORTED_COMPONENT_COPY = {
  component: ({ name }) => name,
  customized: ({ name }) => `${name} 的自訂修改`,
} satisfies Copy<typeof zh.UNSUPPORTED_COMPONENT_COPY>;

export const FOREIGN_INVALID_COPY = {
  not_utf8: "檔案不是 UTF-8 編碼的文字",
  json: ({ problem }) => problem,
  not_object: "內容不是 JSON 物件",
  out_of_range: ({ key }) => `${key} 的值超出範圍`,
  not_integer: ({ key }) => `${key} 的值不是整數`,
  not_true_false: ({ key }) => `${key} 的值不是 True 或 False`,
  value_not_json: ({ key, error }) => `${key} 不是有效的 JSON：${error}`,
  no_java_path: ({ key }) => `${key} 中沒有 Java 路徑`,
  wrong_type: ({ key, expected }) => `${key} 應為${expected}`,
  pack_format: "只支援格式版本 1",
  no_minecraft: "缺少 Minecraft 元件",
  no_component_version: ({ uid }) => `缺少 ${uid} 的版本號碼`,
  unsafe_component_version: ({ uid, version, problem }) => `${uid} 的版本號碼「${version}」無效：${problem}`,
  unsafe_game_version: ({ version, problem }) => `遊戲版本號碼「${version}」無效：${problem}`,
  no_loader_name: "baseModLoader.name 是空的",
  no_loader_version: ({ loader }) => `載入器 ${loader} 缺少版本號碼`,
  unsafe_loader_version: ({ loader, version, problem }) => `載入器 ${loader} 的版本號碼「${version}」無效：${problem}`,
  db_unopened: ({ error }) => `無法以唯讀方式開啟（${error}）。請關閉 Modrinth App 後重試`,
  db_locked: ({ error }) => `無法讀取實例庫（${error}）。請關閉 Modrinth App 後重試`,
  db_unreadable: ({ error }) => `無法讀取實例庫（${error}）`,
  db_unknown: "無法辨識 Modrinth App 的資料格式",
  unsafe_folder_name: ({ name }) => `實例資料夾名稱無效：${name}`,
  no_instance_game_version: "實例缺少遊戲版本",
  no_instance_loader_version: "實例缺少載入器版本",
  unsafe_instance_loader_version: ({ version, problem }) => `載入器版本號碼「${version}」無效：${problem}`,
  launch_settings: ({ problem }) => `實例的啟動設定無效（${problem}）`,
} satisfies Copy<typeof zh.FOREIGN_INVALID_COPY>;

export const FOREIGN_UNSUPPORTED_COPY = {
  unrecognized: "無法辨識為其他啟動器的實例",
  not_absolute: "路徑不是絕對路徑",
  modrinth_by_folder: "Modrinth App 的實例須依設定目錄與實例資料夾名稱讀取",
  official_by_folder: "Minecraft 啟動器的安裝設定須依設定檔與設定名稱讀取",
  no_game_version: "缺少遊戲版本",
  curseforge_loader: ({ name }) => `不支援載入器 ${name}`,
  modrinth_loader: ({ name }) => `不支援的載入器：${name}`,
  prism_loader: ({ name }) => `不支援載入器 ${name}`,
  instance_type: "不支援此類實例",
  several_loaders: ({ names }) => `實例同時使用了多個載入器：${names.join("、")}`,
  not_in_modrinth: "Modrinth App 中找不到此實例",
  profile_not_found: "Minecraft 啟動器中找不到此安裝設定",
  not_installed: "Modrinth App 中尚未安裝完成",
  no_instance_folder: "實例資料夾不存在",
  version_file_name: ({ name }) => `實例資料夾中的 ${name} 與新實例的版本檔案同名。請使用其他實例名稱`,
  game_directory: "此資料夾是其他啟動器的遊戲目錄。請在「遊戲目錄」中切換至或新增此資料夾，其中的版本將直接作為實例顯示",
  current_game_directory: `此資料夾已是${APP_NAME_ZH_TW}目前的遊戲目錄，其中的版本已顯示在實例庫中`,
  added_game_directory: `此資料夾已是${APP_NAME_ZH_TW}的遊戲目錄。請在「遊戲目錄」中切換至此資料夾，其中的版本將直接作為實例顯示`,
} satisfies Copy<typeof zh.FOREIGN_UNSUPPORTED_COPY>;

export const FOREIGN_ERROR_COPY = {
  invalid: (path, reason) => `無法解析 ${path}：${reason}`,
  unsupported: (dir, reason) => `無法匯入 ${dir}：${reason}`,
} satisfies Copy<typeof zh.FOREIGN_ERROR_COPY>;

export const FAILURE_COPY = {
  io: ({ path, error }) => `無法讀寫 ${path}：${error}`,
  json: ({ path, error }) => `無法解析 ${path}：${error}`,
  instance_settings: ({ path, error }) => `無法解析 ${path} 中的版本設定：${error}`,
  play_records: ({ path, error }) => `無法解析 ${path} 中的遊玩記錄：${error}`,
  crash_report: ({ path, error }) => `無法解析 ${path} 中的崩潰報告：${error}`,
  record_format: ({ path, record, found, supported }) =>
    `${path} 中的${record === "play_records" ? "遊玩記錄" : "崩潰報告"}使用格式版本 ${found}，此版本的${APP_NAME_ZH_TW}只支援 ${supported.join(" 與 ")}`,
  foreign_invalid: ({ path, reason }) => `無法解析 ${path}：${reason}`,
  foreign_unsupported: ({ dir, reason }) => `無法匯入 ${dir}：${reason}`,
  other: () => `讀取或處理失敗，詳細原因請見${APP_NAME_ZH_TW}的記錄檔`,
} satisfies Copy<typeof zh.FAILURE_COPY>;

export const MOVE_FOLLOW_UP_COPY = {
  failed: ({ cause }) => cause,
  source_reused: ({ path }) => `原遊戲目錄中已有同名的新實例（${path}）。無法區分此名稱下的遊玩記錄屬於哪個實例，已保留在原遊戲目錄`,
  backups_not_merged: ({ original, cause }) => `原備份未全部合併到目標，仍保留在 ${original}${because(cause)}`,
  staged_backups_not_merged: ({ staged, original, cause }) => `暫存資料夾中仍有未合併到目標的備份（${staged}），原備份保留在 ${original}${because(cause)}`,
  backups_not_copied: ({ original }) => `原備份未建立副本，保留在 ${original}`,
  backups_missing: ({ target, original }) => `目標中沒有此備份（${target}），原備份保留在 ${original}`,
  backups_unreachable: ({ cause, original }) => `無法存取目標中的備份（${cause}），原備份保留在 ${original}`,
  backups_unflushed: ({ cause }) => `目標中的備份未能寫入磁碟，原備份將保留到下次啟動時刪除：${cause}`,
  instance_unflushed: ({ cause }) => `目標中的實例未能寫入磁碟，原始檔案將保留到下次啟動時刪除：${cause}`,
  instance_missing: "目標中沒有此實例，已保留原始檔案",
  instance_unreachable: ({ cause }) => `無法存取目標中的實例（${cause}），已保留原始檔案`,
  staged_maybe_only: "目標中沒有此實例，暫存資料夾中的副本可能是唯一的一份，未刪除",
  staged_undecided: ({ cause }) => `無法存取目標中的實例（${cause}），未刪除暫存資料夾中的副本`,
  not_from_move: "不是本次移動放入的內容，未刪除",
} satisfies Copy<typeof zh.MOVE_FOLLOW_UP_COPY>;

/** 前面紧接汉字，西文的 null 自带空格。 */
export const JSON_KIND_COPY = {
  null: " null",
  bool: "布林值",
  number: "數字",
  string: "字串",
  array: "陣列",
  object: "物件",
} satisfies Copy<typeof zh.JSON_KIND_COPY>;

export const STAMP_PROBLEM_COPY = {
  read_failed: ({ error }) => `讀取檔案時發生錯誤：${error}`,
  not_json: ({ error }) => `不是 JSON：${error}`,
  not_object: ({ found }) => `不是 JSON 物件，而是${found}`,
  no_number: "缺少 data_format",
  not_integer: ({ found }) => `data_format 是${found}，不是整數`,
  out_of_range: ({ found }) => `data_format 不是 1 到 4294967295 之間的整數：${found}`,
} satisfies Copy<typeof zh.STAMP_PROBLEM_COPY>;

export const ROLLBACK_BLOCK_COPY = {
  reverted: "此更新已回復",
  superseded: ({ file_name }) => `${file_name} 之後又更新過，請先回復之後的那次更新`,
  backup_missing: ({ backup }) => `備份檔案 ${backup} 已不在 mods 資料夾中`,
  install: "安裝無法回復，請直接移除對應的檔案",
  remove: "移除無法回復",
  rollback: "回復操作本身無法再回復",
} satisfies Copy<typeof zh.ROLLBACK_BLOCK_COPY>;

export const MIGRATION_LOOKUP_COPY = {
  truncated: "平台上的版本過多，未能全部讀取",
} satisfies Copy<typeof zh.MIGRATION_LOOKUP_COPY>;

export const PUBLISH_STAGE_COPY = {
  hash: ({ count }) => `讀取並計算 ${count} 個檔案的雜湊值`,
  query_modrinth: ({ count }) => `向 Modrinth 查詢 ${count} 個模組`,
  query_curseforge: ({ count }) => `向 CurseForge 查詢 ${count} 個檔案`,
  write: ({ count }) => `寫入清單與 ${count} 個新增的自行託管檔案`,
  verify: "簽署並驗證清單",
  published: ({ path }) => `已發布到 ${path}`,
} satisfies Copy<typeof zh.PUBLISH_STAGE_COPY>;
