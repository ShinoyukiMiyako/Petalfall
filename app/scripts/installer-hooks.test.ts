import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { ADDITIONAL_TERMS_FILE, ASSET_LICENSE_FILE } from "./licenses-file.mjs";

const APP_DIR = join(dirname(fileURLToPath(import.meta.url)), "..");
const REPO_DIR = join(APP_DIR, "..");
const TAURI_DIR = join(APP_DIR, "src-tauri");

const conf: Record<string, any> = JSON.parse(readFileSync(join(TAURI_DIR, "tauri.conf.json"), "utf8"));
// Windows 工作区检出的是 CRLF，下面的整行匹配不该受它影响
const hooks = readFileSync(join(TAURI_DIR, conf.bundle.windows.nsis.installerHooks), "utf8").replaceAll("\r\n", "\n");

function readSource(rel: string): string {
  return readFileSync(join(REPO_DIR, rel), "utf8");
}

// 钩子是 NSIS 脚本，用不了 Rust 常量，只能从源码里取值比对：启动器改了名而钩子没跟上，卸载时就悄悄漏删
function rustConst(rel: string, name: string): string {
  const value = new RegExp(`const ${name}: &str = "([^"]+)";`).exec(readSource(rel))?.[1];
  if (value === undefined) throw new Error(`${rel} 里找不到常量 ${name}`);
  return value;
}

function macroBody(name: string): string {
  const body = new RegExp(`^!macro ${name}\\b.*$([\\s\\S]*?)^!macroend$`, "m").exec(hooks)?.[1];
  if (body === undefined) throw new Error(`钩子里找不到宏 ${name}`);
  return body;
}

function targets(body: string, command: string): string[] {
  const prefix = `${command} "\${ROOT}\\`;
  return body
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line.startsWith(prefix))
    .map((line) => line.slice(prefix.length, -1))
    .sort();
}

function functionBody(name: string): string {
  const body = new RegExp(`^Function ${name}$([\\s\\S]*?)^FunctionEnd$`, "m").exec(hooks)?.[1];
  if (body === undefined) throw new Error(`钩子里找不到函数 ${name}`);
  return body;
}

// 宏里的 !define 要到 !insertmacro 才生效，MUI 生成 .onGUIInit 和编译函数体时都还看不到，所以只认宏外的
function fileDefine(name: string): string {
  const outsideMacros = hooks.replace(/^!macro\b[\s\S]*?^!macroend$/gm, "");
  const value = new RegExp(`^!define ${name} (.+)$`, "m").exec(outsideMacros)?.[1];
  if (value === undefined) throw new Error(`钩子的宏外找不到 !define ${name}`);
  return value.replace(/^"(.*)"$/, "$1");
}

function instructions(body: string): string[] {
  return body
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line !== "" && !line.startsWith(";"));
}

// 压栈的寄存器要按相反顺序弹回，写过的寄存器都得先压栈，不然调用方的值被冲掉
function expectRegistersRestored(code: string[]): void {
  const pushed = code.filter((line) => line.startsWith("Push ")).map((line) => line.slice("Push ".length));
  const popped = code.filter((line) => line.startsWith("Pop ")).map((line) => line.slice("Pop ".length));
  expect(pushed.length).toBeGreaterThan(0);
  expect(popped).toEqual([...pushed].reverse());
  const written = code
    .map((line) => /^(?:StrCpy|ReadRegStr) (\$R?\d)\b/.exec(line))
    .filter((match): match is RegExpExecArray => match !== null)
    .map((match) => match[1]);
  expect(written.length).toBeGreaterThan(0);
  expect(written.filter((register) => !pushed.includes(register))).toEqual([]);
}

// 运行期逻辑整个包在第一层 ${If} 里：嵌套深度第一次回到 0 的就是最后一行
function expectWrappedByFirstIf(code: string[]): void {
  let depth = 0;
  const depths = code.map((line) => {
    if (line.startsWith("${If} ")) depth += 1;
    if (line === "${EndIf}") depth -= 1;
    return depth;
  });
  expect(depths.indexOf(0)).toBe(code.length - 1);
}

const brandSource = "crates/petalfall-base/src/brand.rs";
const authSource = "crates/petalfall-core/src/auth.rs";
const configSource = "crates/petalfall-core/src/config.rs";
const reattachSource = "crates/petalfall-core/src/reattach.rs";
const pluginPathsSource = "crates/petalfall-plugin/src/paths.rs";
const revocationSource = "crates/petalfall-core/src/revocation.rs";
const pluginRevocationSource = "crates/petalfall-core/src/plugin_revocation.rs";
const publishGrantSource = "crates/petalfall-core/src/pack_signed/publisher_grant.rs";
const stampFile = rustConst("crates/petalfall-release/src/data_format.rs", "STAMP_FILE");

describe("卸载钩子的删除名单", () => {
  const body = macroBody("PETALFALL_DELETE_DATA");

  it("具名文件和启动器写进数据根的文件一一对应", () => {
    const configFile = "config.json";
    expect(readSource("crates/petalfall-core/src/facade.rs")).toContain(`data_dir.join("${configFile}")`);
    const credentials = rustConst(authSource, "CREDENTIALS_FILE");
    const slug = /macro_rules! app_slug[\s\S]*?"([a-z]+)"/.exec(readSource(brandSource))?.[1];
    expect(readSource("crates/petalfall-base/src/fs.rs")).toContain('concat!(".", crate::app_slug!(), "-write-probe")');
    // 接回记录和它读不懂时改名的那一份都直接放在数据根下，不在游戏目录里
    expect(readSource(reattachSource)).toContain("self.data_dir().join(RUNNING_GAME_FILE)");
    expect(readSource(reattachSource)).toContain("self.data_dir().join(BROKEN_RECORD_FILE)");
    expect(targets(body, "Delete")).toEqual(
      [
        configFile,
        `${configFile}${rustConst(configSource, "BROKEN_SUFFIX")}*`,
        credentials,
        `${credentials}${rustConst(authSource, "BROKEN_SUFFIX")}*`,
        rustConst(authSource, "OFFLINE_ACCOUNTS_FILE"),
        rustConst("app/src-tauri/src/tasks.rs", "TASK_JOURNAL_FILE"),
        rustConst("crates/petalfall-core/src/playtime.rs", "PLAYTIME_FILE"),
        rustConst("crates/petalfall-core/src/java.rs", "PROBE_CACHE_FILE"),
        rustConst("app/src-tauri/src/window_state.rs", "WINDOW_STATE_FILE"),
        rustConst(reattachSource, "RUNNING_GAME_FILE"),
        rustConst(reattachSource, "BROKEN_RECORD_FILE"),
        stampFile,
        ".*.tmp",
        `.${slug}-write-probe`,
      ].sort(),
    );
  });

  it("通配的临时文件名覆盖两种原子写的命名", () => {
    expect(readSource("crates/petalfall-base/src/fs.rs")).toContain('".{}.{:016x}.tmp"');
    expect(readSource("crates/petalfall-auth/src/credential.rs")).toContain('".{}.{}.{}.tmp"');
  });

  it("递归删除只落在启动器自有的子目录上", () => {
    const cacheDir = "cache";
    expect(readSource("crates/petalfall-core/src/art/mod.rs")).toContain(`self.data_dir().join("${cacheDir}")`);
    // 移实例的日志目录挂在数据根下；游戏目录里的中间产物另在 .petalfall/moving，不归这里删
    expect(readSource("crates/petalfall-core/src/move_journal.rs")).toContain("data_dir.join(MOVES_DIR)");
    // 多出来的接回记录与旧位置那一份一样挂在数据根下
    expect(readSource(reattachSource)).toContain("self.data_dir().join(RUNNING_GAMES_DIR)");
    expect(readSource(pluginPathsSource)).toContain("data_dir.join(ROOT)");
    // 整合包与插件各有一份吊销列表的读写，缓存放在同一个目录
    expect(readSource(revocationSource)).toContain("self.data_dir().join(REVOCATION_DIR)");
    expect(readSource(pluginRevocationSource)).toContain("self.data_dir().join(REVOCATION_DIR)");
    expect(rustConst(pluginRevocationSource, "REVOCATION_DIR")).toBe(rustConst(revocationSource, "REVOCATION_DIR"));
    // 托管 Java 换新版本时的暂存挂在数据根下，与托管目录并列
    expect(readSource("crates/petalfall-core/src/java.rs")).toContain("self.data_dir().join(RUNTIME_UPDATE_DIR)");
    // 免密发版的授权挂在数据根下，不在卸载时保留的发布私钥目录里
    expect(readSource(publishGrantSource)).toMatch(/data_dir\s*\.join\(PUBLISH_GRANT_DIR\)/);
    expect(targets(body, "RMDir /r")).toEqual(
      [
        rustConst("app/src-tauri/src/logging.rs", "LOGS_DIR"),
        cacheDir,
        rustConst("crates/petalfall-java/src/detect.rs", "MANAGED_RUNTIME_DIR"),
        rustConst("crates/petalfall-core/src/java.rs", "RUNTIME_UPDATE_DIR"),
        rustConst("crates/petalfall-core/src/authlib.rs", "AGENT_DIR"),
        rustConst("crates/petalfall-core/src/template.rs", "TEMPLATES_DIR"),
        rustConst("crates/petalfall-core/src/move_journal.rs", "MOVES_DIR"),
        rustConst(reattachSource, "RUNNING_GAMES_DIR"),
        rustConst(pluginPathsSource, "ROOT"),
        rustConst(revocationSource, "REVOCATION_DIR"),
        rustConst(publishGrantSource, "PUBLISH_GRANT_DIR"),
      ].sort(),
    );
    // 上面只数了带子目录名的写法，这里确认整份脚本没有别的递归删除
    expect(hooks.match(/^\s*RMDir \/r /gm)).toHaveLength(targets(body, "RMDir /r").length);
  });

  it("游戏目录不在任何一条删除里", () => {
    const gameDir = rustConst("crates/petalfall-instance/src/lib.rs", "MINECRAFT_DIR_NAME");
    const code = hooks.split("\n").filter((line) => !line.trim().startsWith(";"));
    expect(code.filter((line) => line.includes(gameDir))).toEqual([]);
  });

  it("服主的发布私钥目录不在任何一条删除里", () => {
    const publisherDir = rustConst("crates/petalfall-core/src/pack_signed/mod.rs", "PUBLISHER_DIR");
    expect(readSource("crates/petalfall-core/src/pack_signed/publisher_store.rs")).toContain(
      "data_dir.join(PUBLISHER_DIR).join(pack_id)",
    );
    const code = hooks.split("\n").filter((line) => !line.trim().startsWith(";"));
    expect(code.filter((line) => line.includes(publisherDir))).toEqual([]);
  });

  it("根目录本身只做非递归删除，放在具名删除之后", () => {
    expect(body.match(/^\s*RMDir "\$\{ROOT\}"$/gm)).toHaveLength(1);
    expect(body.indexOf('RMDir "${ROOT}"')).toBeGreaterThan(body.lastIndexOf("RMDir /r"));
  });

  // 没走完首次向导的根下只有格式记号，只认 config.json 的话记号就删不掉
  it("配置文件和格式记号都没有时什么都不删", () => {
    const lines = body.trim().split("\n").map((line) => line.trim());
    expect(lines.slice(0, 2)).toEqual([
      '${If} ${FileExists} "${ROOT}\\config.json"',
      `\${OrIf} \${FileExists} "\${ROOT}\\${stampFile}"`,
    ]);
    expect(lines.at(-1)).toBe("${EndIf}");
    expect(lines.filter((line) => line.startsWith("${If}"))).toHaveLength(1);
  });

  it("格式记号在判断块里删，且在删根目录之前", () => {
    const lines = body.trim().split("\n").map((line) => line.trim());
    const stamp = lines.indexOf(`Delete "\${ROOT}\\${stampFile}"`);
    expect(stamp).toBeGreaterThan(1);
    expect(stamp).toBeLessThan(lines.indexOf('RMDir "${ROOT}"'));
  });
});

describe("卸载钩子的触发条件", () => {
  const body = macroBody("NSIS_HOOK_POSTUNINSTALL");

  it("只在勾了删除数据且不是更新时执行", () => {
    const code = body.split("\n").map((line) => line.trim()).filter((line) => line !== "" && !line.startsWith(";"));
    expect(code.slice(0, 2)).toEqual(["${If} $DeleteAppDataCheckboxState = 1", "${AndIf} $UpdateMode <> 1"]);
    expect(code.at(-1)).toBe("${EndIf}");
  });

  it("安装目录和系统数据目录两个根都处理", () => {
    expect(body).toContain('!insertmacro PETALFALL_DELETE_DATA "$INSTDIR"');
    expect(body).toContain('!insertmacro PETALFALL_DELETE_DATA "$LOCALAPPDATA\\${PRODUCTNAME}"');
    expect(conf.productName).toBe(/macro_rules! app_name_en[\s\S]*?"([^"]+)"/.exec(readSource(brandSource))?.[1]);
  });
});

describe("安装包配置", () => {
  it("静默安装打不开目标文件时失败而不是跳过", () => {
    const outsideMacros = hooks.replace(/^!macro\b[\s\S]*?^!macroend$/gm, "");
    expect(outsideMacros).toMatch(/^AllowSkipFiles off$/m);
  });

  it("缺 WebView2 时向导运行打进包里的引导器，不走模板的下载", () => {
    // 模板默认用 NSISdl 下载引导器，NSISdl 不支持 HTTPS，微软的地址连 http 也跳到 https，沙箱实测必定失败
    expect(conf.bundle.windows.webviewInstallMode).toEqual({ type: "embedBootstrapper" });
  });

  // NSIS 拿系统显示语言来挑：先找完全对上的，再找主语言相同、排在最前的，都没有就用第一个。所以英文放第一，
  // 繁体排在简体前面（zh-HK、zh-MO 落到繁体），挑出来的与引导程序、启动器按系统语言定的一致；只差 zh-SG，它在这里
  // 也落到繁体，Windows 没有这一种显示语言，不必为它另做。
  // 向导只在 displayLanguageSelector 打开时才弹语言框；卸载程序弹不弹看安装后钩子有没有写语言，见下文。
  it("向导与卸载程序带英文、繁体、简体三种语言，向导不弹语言选择框", () => {
    expect(conf.bundle.windows.nsis.languages).toEqual(["English", "TradChinese", "SimpChinese"]);
    expect(conf.bundle.windows.nsis.displayLanguageSelector).toBeUndefined();
  });

  it("协议全文同时进向导和安装目录", () => {
    expect(conf.bundle.resources[conf.bundle.licenseFile]).toBe("LICENSE");
    const license = join(TAURI_DIR, conf.bundle.licenseFile);
    expect(existsSync(license)).toBe(true);
    expect(readFileSync(license, "utf8")).toContain("GNU AFFERO GENERAL PUBLIC LICENSE");
  });

  // 向导的许可页只有一页，放逐字的 AGPL；附加条款与素材许可随安装目录分发，离线也查得到，文件名与仓库根目录一致，条文互相指引才对得上
  it("附加条款与素材许可进安装目录，安装目录里只有这三份许可文件", () => {
    expect(conf.bundle.resources).toEqual({
      "../../LICENSE": "LICENSE",
      [`../../${ADDITIONAL_TERMS_FILE}`]: ADDITIONAL_TERMS_FILE,
      [`../../${ASSET_LICENSE_FILE}`]: ASSET_LICENSE_FILE,
    });
    expect(readFileSync(join(TAURI_DIR, "../..", ADDITIONAL_TERMS_FILE), "utf8")).toMatch(/^# .*附加条款/);
    expect(readFileSync(join(TAURI_DIR, "../..", ASSET_LICENSE_FILE), "utf8")).toMatch(/^# .*素材许可/);
  });
});

describe("发布者改名后的目录键", () => {
  it("新键就是模板按发布者和产品名拼出的 MANUPRODUCTKEY", () => {
    expect(fileDefine("PETALFALL_DIR_KEY")).toBe(`Software\\${conf.bundle.publisher}\\${conf.productName}`);
  });

  it("老键是 dev.10 及更早的包记目录的位置", () => {
    // 那时没设发布者，模板取 identifier 的第二段；这些包已经发出去，这个值不跟着配置变
    expect(fileDefine("PETALFALL_LEGACY_DIR_KEY")).toBe("Software\\petalfall\\Petalfall");
    expect(fileDefine("PETALFALL_LEGACY_DIR_KEY")).not.toBe(fileDefine("PETALFALL_DIR_KEY"));
  });
});

describe("老安装第一次被新包交互或被动安装", () => {
  const name = fileDefine("MUI_CUSTOMFUNCTION_GUIINIT");
  const code = instructions(functionBody(name));

  it("MUI 生成的 .onGUIInit 调的是本文件里的函数", () => {
    expect(hooks.match(new RegExp(`^Function ${name}$`, "gm"))).toHaveLength(1);
  });

  it("新键空着且老键有值时才把老目录抄进新键", () => {
    expect(code.slice(2, 4)).toEqual([
      'ReadRegStr $0 HKCU "${PETALFALL_DIR_KEY}" ""',
      'ReadRegStr $1 HKCU "${PETALFALL_LEGACY_DIR_KEY}" ""',
    ]);
    const write = code.indexOf('WriteRegStr HKCU "${PETALFALL_DIR_KEY}" "" $1');
    expect(write).toBeGreaterThan(1);
    expect(code.slice(write - 2, write)).toEqual(['${If} $0 == ""', '${AndIf} $1 != ""']);
  });

  it("只替换模板的默认目录，命令行带 /D= 的不动", () => {
    expect(code.filter((line) => line.startsWith("StrCpy $INSTDIR "))).toEqual(["StrCpy $INSTDIR $1"]);
    const replace = code.indexOf("StrCpy $INSTDIR $1");
    expect(code[replace - 1]).toBe(`\${If} $INSTDIR == "$LOCALAPPDATA\\${conf.productName}"`);
    expect(code[replace + 1]).toBe("${EndIf}");
  });

  it("用到的寄存器原样还回去", () => {
    expectRegistersRestored(code);
  });
});

describe("卸载项的目录和新键不一致时以卸载项为准", () => {
  const guiInit = instructions(functionBody(fileDefine("MUI_CUSTOMFUNCTION_GUIINIT")));
  const code = instructions(functionBody("PetalfallPreferInstallLocation"));

  it("抄完老键之后才比对", () => {
    expect(guiInit.at(-1)).toBe("Call PetalfallPreferInstallLocation");
    expect(guiInit.indexOf('WriteRegStr HKCU "${PETALFALL_DIR_KEY}" "" $1')).toBeGreaterThan(0);
    expect(guiInit.filter((line) => line.startsWith("Call "))).toHaveLength(1);
  });

  it("写死的卸载项就是模板按产品名拼的、引导程序读的那个键", () => {
    const setupKey = /const UNINSTALL_KEY: &str = r"([^"]+)";/.exec(
      readSource("app/src-tauri-setup/src/existing.rs"),
    )?.[1];
    expect(fileDefine("PETALFALL_UNINSTALL_KEY")).toBe(
      `Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\${conf.productName}`,
    );
    expect(setupKey).toBe(fileDefine("PETALFALL_UNINSTALL_KEY"));
  });

  it("目录取自卸载项的 InstallLocation，去掉模板加的引号", () => {
    expect(code.slice(2, 7)).toEqual([
      'ReadRegStr $0 HKCU "${PETALFALL_UNINSTALL_KEY}" "InstallLocation"',
      "StrCpy $1 $0 1",
      `\${If} $1 == '"'`,
      "StrCpy $0 $0 -1 1",
      "${EndIf}",
    ]);
  });

  it("两键不同且卸载项有值时把新键改成卸载项的目录", () => {
    const write = code.indexOf('WriteRegStr HKCU "${PETALFALL_DIR_KEY}" "" $0');
    expect(write).toBeGreaterThan(2);
    expect(code.slice(write - 3, write)).toEqual([
      'ReadRegStr $1 HKCU "${PETALFALL_DIR_KEY}" ""',
      '${If} $0 != ""',
      "${AndIf} $0 != $1",
    ]);
    expect(code.filter((line) => line.startsWith("WriteRegStr "))).toHaveLength(1);
  });

  it("只替换模板自己推出来的默认目录或新键里的目录，命令行带 /D= 的不动", () => {
    expect(code.filter((line) => line.startsWith("StrCpy $INSTDIR "))).toEqual(["StrCpy $INSTDIR $0"]);
    const replace = code.indexOf("StrCpy $INSTDIR $0");
    expect(code.slice(replace - 3, replace + 3)).toEqual([
      'WriteRegStr HKCU "${PETALFALL_DIR_KEY}" "" $0',
      `\${If} $INSTDIR == "$LOCALAPPDATA\\${conf.productName}"`,
      "${OrIf} $INSTDIR == $1",
      "StrCpy $INSTDIR $0",
      "${EndIf}",
      "${EndIf}",
    ]);
  });

  it("用到的寄存器原样还回去", () => {
    expectRegistersRestored(code);
  });
});

describe("更新器静默更新老安装", () => {
  const code = instructions(macroBody("NSIS_HOOK_PREINSTALL"));
  const runtime = code.slice(3);

  it("编译期只认当前用户安装", () => {
    // 钩子直接读写 HKCU，SHCTX 也只在当前用户安装时落在 HKCU
    expect(code.slice(0, 3)).toEqual([
      '!if "${INSTALLMODE}" != "currentUser"',
      expect.stringMatching(/^!error "/),
      "!endif",
    ]);
  });

  it("只在更新模式下动目录，引导器的 /S /D= 不经过这里", () => {
    expect(runtime[0]).toBe("${If} $UpdateMode = 1");
    expectWrappedByFirstIf(runtime);
  });

  it("目录取自卸载项的 InstallLocation，去掉模板加的引号", () => {
    const read = runtime.indexOf('ReadRegStr $0 SHCTX "${UNINSTKEY}" "InstallLocation"');
    expect(read).toBeGreaterThan(0);
    expect(runtime.slice(read + 1, read + 5)).toEqual([
      "StrCpy $1 $0 1",
      `\${If} $1 == '"'`,
      "StrCpy $0 $0 -1 1",
      "${EndIf}",
    ]);
  });

  it("只替换模板自己推出来的默认目录或新键里的目录", () => {
    const replace = runtime.indexOf("StrCpy $INSTDIR $0");
    expect(replace).toBeGreaterThan(5);
    expect(runtime.slice(replace - 6, replace)).toEqual([
      '${If} $INSTDIR == "$LOCALAPPDATA\\${PRODUCTNAME}"',
      "${OrIf} $INSTDIR == $1",
      '${If} $0 != ""',
      "${AndIf} $0 != $INSTDIR",
      '${AndIf} ${FileExists} "$0\\${MAINBINARYNAME}.exe"',
      "StrCpy $1 $INSTDIR",
    ]);
    // 比对时 $1 得是新键里的目录：往前找最近一次写 $1 的指令
    const lastWrite = runtime
      .slice(0, replace - 6)
      .reverse()
      .find((line) => /^(?:StrCpy|ReadRegStr) \$1 /.test(line));
    expect(lastWrite).toBe('ReadRegStr $1 SHCTX "${MANUPRODUCTKEY}" ""');
  });

  it("换目录后重新 SetOutPath，再非递归删掉模板建出的目录", () => {
    // File 往 $OUTDIR 里放；RMDir 删不掉当前目录，必须先切走
    const replace = runtime.indexOf("StrCpy $INSTDIR $0");
    expect(runtime.slice(replace, replace + 3)).toEqual(["StrCpy $INSTDIR $0", "SetOutPath $INSTDIR", 'RMDir "$1"']);
  });

  it("用到的寄存器原样还回去", () => {
    expectRegistersRestored(runtime);
  });
});

describe("安装完成后清掉老键、记下语言", () => {
  const code = instructions(macroBody("NSIS_HOOK_POSTINSTALL"));

  it("编译期核对新键就是模板的 MANUPRODUCTKEY，且和老键不同；写死的卸载项就是模板的 UNINSTKEY", () => {
    expect(code.slice(0, 9)).toEqual([
      '!if "${MANUPRODUCTKEY}" != "${PETALFALL_DIR_KEY}"',
      expect.stringMatching(/^!error "/),
      "!endif",
      '!if "${MANUPRODUCTKEY}" == "${PETALFALL_LEGACY_DIR_KEY}"',
      expect.stringMatching(/^!error "/),
      "!endif",
      '!if "${UNINSTKEY}" != "${PETALFALL_UNINSTALL_KEY}"',
      expect.stringMatching(/^!error "/),
      "!endif",
    ]);
  });

  it("只删老键和空了的老发布者键", () => {
    const legacy = fileDefine("PETALFALL_LEGACY_DIR_KEY");
    expect(code.slice(9, 11)).toEqual([
      'DeleteRegKey HKCU "${PETALFALL_LEGACY_DIR_KEY}"',
      `DeleteRegKey /ifempty HKCU "${legacy.slice(0, legacy.lastIndexOf("\\"))}"`,
    ]);
    // 上面只看了安装后钩子，这里确认整份钩子没有别的删注册表
    expect(hooks.match(/^\s*DeleteReg(?:Key|Value) /gm)).toHaveLength(2);
  });

  // 卸载程序读不到「Installer Language」就弹 LangDLL 的语言框（MUI 的 MUI_UNGETLANGUAGE），模板只在安装进度页结束时写它，
  // 静默安装不经过那一页。键名取 MUI 自己读的那三个常量，两边不会写岔
  it("静默安装也无条件写下卸载程序要读的语言", () => {
    expect(code.slice(11)).toEqual([
      'WriteRegStr "${MUI_LANGDLL_REGISTRY_ROOT}" "${MUI_LANGDLL_REGISTRY_KEY}" "${MUI_LANGDLL_REGISTRY_VALUENAME}" $LANGUAGE',
    ]);
  });
});
