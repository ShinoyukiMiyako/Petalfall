//! 账户：离线账户、微软设备码登录、外置登录、刷新与多账户读写。
//!
//! 账户分两个库：带凭据的（微软/外置）落 DPAPI 加密的 `credentials.bin`，离线账户落明文
//! `offline_accounts.json`（理由见 [`petalfall_auth::offline_store`]）。对外的读取/切换/删除方法跨两库
//! 统一寻址；凭据加密只有 Windows 实现，非 Windows 上凭据库那一半恒为空，登录直接报不支持。
//!
//! 当前账户的仲裁只有一条规则：离线库里存着选中项时它就是全局当前账户。成立的前提是切到、登录到
//! 微软/外置账户时都会清掉离线选中项（[`Petalfall::adopt_as_current`]），两个库的选择因此永远只有一处。
//!
//! 读写库的方法是同步的（文件极小、DPAPI 是同步系统调用），由异步上下文调用时要放进
//! `spawn_blocking`；本模块的异步方法自己这样做。登录、刷新这类要联网的流程先跑完网络、再开库写入：
//! 库实例打开时读入整库、写回时整库覆盖，跨十几分钟的设备码轮询持有它，期间别处的改动就会被盖掉。
//! 所有读写再经进程内一把锁串行，两次读改写不会交错丢更新。同一账户的续期另按账户排队
//! （`refresh_gate`），排在后面的一方以库里刚续出的凭据为准。续期会轮换凭据，跑在独立任务里，
//! 调用方被取消也照样跑完落盘（`renew_detached`）；新凭据一到手就写回，不等后面的步骤。
//!
//! 凭据库读不出来（换了机器或 Windows 用户、文件被改坏）时原文件改名留存、按空库继续，经过供启动提示取用
//! （[`Petalfall::credential_recoveries`]）。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use petalfall_auth::{
    Account, AccountCredentials, AccountManager, AccountStatus, AuthError, DeviceCodeResponse,
    GameProfile, MicrosoftAuth, MicrosoftCredentials, MicrosoftSession, OfflineAccountStore,
    ProfileTextures, SkinRef, UsernameCheck, YggdrasilClient, YggdrasilCredentials,
    offline_account, unix_millis, validate_username,
};

use crate::error::Result;
use crate::event::{CoreEvent, EventSink, emit};
use crate::facade::Petalfall;

mod skin_change;
pub use skin_change::{SkinChange, SkinChangeOutcome};

/// 环境变量名：微软登录 client_id 的来源，构建时内嵌与运行期覆盖用同一个名字。
pub const MSA_CLIENT_ID_ENV: &str = "PETALFALL_MSA_CLIENT_ID";

/// 构建时经 [`MSA_CLIENT_ID_ENV`] 内嵌的微软登录 client_id。
///
/// 公开仓库不放真值：Mojang 的审批绑在 client_id 上，写进源码等于让每个 fork 默认冒用落樱的应用。
/// 发行构建由 CI 注入，fork 与自行构建要用自己注册、自己过审的应用。这个应用要满足两点：
/// 1) Azure「身份验证」里开启「允许公共客户端流」，设备码流才成立；
/// 2) 通过 Mojang 的应用审批，否则 `login_with_xbox` 换 Minecraft 令牌那步返 403（[`AuthError::AppNotApproved`]）。
const EMBEDDED_MSA_CLIENT_ID: Option<&str> = option_env!("PETALFALL_MSA_CLIENT_ID");

// 官方构建（流水线设了 PETALFALL_OFFICIAL_BUILD）必须内嵌 client_id：缺了在编译期就失败，不让发出去的包
// 安静地把微软登录置灰。fork 与本机构建不设这个变量，不受影响。
const _: () = assert!(
    option_env!("PETALFALL_OFFICIAL_BUILD").is_none()
        || matches!(EMBEDDED_MSA_CLIENT_ID, Some(id) if !id.trim_ascii().is_empty()),
    "设了 PETALFALL_OFFICIAL_BUILD 的官方构建必须同时设置 PETALFALL_MSA_CLIENT_ID"
);

/// 离线账户库文件名，与 `config.json` 同挂在数据目录下。
pub const OFFLINE_ACCOUNTS_FILE: &str = "offline_accounts.json";

/// 凭据库文件名（DPAPI 加密），挂在数据目录下。
pub const CREDENTIALS_FILE: &str = "credentials.bin";

/// 读不出来的凭据库改名用的后缀前缀，后面接本地时间 `YYYYMMDD-HHMMSS`；与坏配置文件的留存同一种写法，
/// 用户在数据目录里一眼认得出是同一类现场。
const BROKEN_SUFFIX: &str = ".broken-";

/// 探测外置登录服务器（解析 API 地址 + 取元数据）的总时限。
pub const AUTH_SERVER_TIMEOUT: Duration = Duration::from_secs(10);

/// 角色选择列表里查询单个角色皮肤的时限。
pub const PROFILE_SKIN_TIMEOUT: Duration = Duration::from_millis(5000);

/// 账户库读写的进程内互斥。守护的是「读改写」这一段操作的串行性，本身不保护任何数据，
/// 所以中毒（持锁期间别的线程 panic）不携带任何需要放弃的状态，直接取回锁继续用。
static ACCOUNT_DB_LOCK: Mutex<()> = Mutex::new(());

fn lock_account_db() -> MutexGuard<'static, ()> {
    ACCOUNT_DB_LOCK
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// 续期闸的键：数据目录与账户 uuid。
type GateKey = (PathBuf, String);

/// 每个账户一把续期闸：同一账户的续期（启动前的静默续期、账户页的手动刷新）一个接一个来。
///
/// 外置登录的刷新会让旧令牌当场作废，两次续期同时拿同一个旧令牌去刷，后到的一方必被服务器以
/// 「令牌无效」拒绝，账户就被误判成需要重新登录。排在后面的一方拿到闸后先重读库里的凭据，
/// 别人刚续出的新令牌直接接着用。键带上数据目录：闸管的是同一份凭据库里的同一个账户，另一个目录里
/// uuid 相同的账户令牌各是各的，不该排在一起。表项只增不删：一个进程里出现过的账户屈指可数。
static REFRESH_GATES: LazyLock<Mutex<HashMap<GateKey, Arc<AsyncMutex<()>>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 后台多久查一次当前账户的令牌，见 [`Petalfall::renew_current_ahead`]。
pub const RENEW_AHEAD_CHECK_EVERY: Duration = Duration::from_secs(15 * 60);

/// 当前微软账户的 Minecraft 令牌在这么久之内到期，后台就提前续。
pub const RENEW_AHEAD_WITHIN: Duration = Duration::from_secs(30 * 60);

// 两次检查之间令牌不能过期。某次检查没续，说明令牌在「那一刻 + 提前量」之后才到期；到下一次检查之前点启动，
// 要的只是令牌在「点启动那一刻」之后仍有效，所以提前量大于检查间隔就够。两处判定都扣了同一个安全余量
// （`minecraft_token_valid_at` 的 60 秒），互相抵消，不必再加进来。
const _: () = assert!(
    RENEW_AHEAD_WITHIN.as_secs() > RENEW_AHEAD_CHECK_EVERY.as_secs(),
    "提前续期的提前量必须大于检查间隔，否则两次检查之间令牌会过期"
);

/// 一次后台提前续期的结局，见 [`Petalfall::renew_current_ahead`]。
#[derive(Debug, Clone, PartialEq)]
pub enum AheadOutcome {
    /// 不用续：当前账户不是微软账户、令牌还有余量，或账户已判定要重新登录。
    NotNeeded,
    /// 续好了，带续期后的账户。
    Renewed(Box<Account>),
    /// 网络或登录服务故障，没续成。原错误已记进日志，并留给正排在后面等它的启动沿用。
    Unreachable,
}

/// 启动前验证账户的时间花在哪里，供会话日志区分排队与联网，见 [`Petalfall::ensure_account_fresh_timed`]。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VerifyTiming {
    /// 排在同一账户别的续期后面等了多久（续期闸）。
    pub queued: Duration,
    /// 这一次自己联网（校验或续期）用了多久。没联网时为 `None`：令牌本来有效、排队期间别处已经续好，或沿用了
    /// 前面那次失败。
    pub online: Option<Duration>,
    /// 没再联网，沿用了排在前面的后台提前续期刚因网络或登录服务故障失败的原错误。
    pub reused_failure: bool,
}

/// 退出前等进行中的外置令牌轮换的结局，见 [`RotationGate::stop`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettledRotations {
    /// 没有进行中的轮换。
    Idle,
    /// 都落盘了。
    Finished,
    /// 到时限还有没落盘的，随退出放弃。
    TimedOut,
}

/// 外置令牌轮换的闸：退出前关上，不再开始新的轮换，再等进行中的落盘。放在门面上随快照共享，轮换多半开在
/// 命令的快照上；外壳在常驻门面旁另留一份，退出时不经门面锁就能关（见 [`Petalfall::rotation_gate`]）。
///
/// 外置刷新会让旧令牌当场作废，新令牌没落盘就只能重新登录。微软换发新令牌时不作废旧 refresh token，打断了也
/// 只是下次再续一遍，不归这道闸管，退出也不等它：退出拖得越久，期间再次打开落樱的人就要等得越久。
///
/// 关闸与登记在同一把锁里改：一次轮换要么在关闸前登记、退出等它落盘，要么在关闸后被拒、根本不发刷新请求。
/// 只计数不关闸的话，还在校验令牌的那一程没有计数，退出读到 0 就往下走，随后发出的刷新让旧令牌作废，
/// 新令牌赶不上落盘。
///
/// 关闸按次数记：自更新拉起安装程序之前关一次，没拉起来时 [`RotationGate::resume`] 只撤销自己那一次。
/// 只记关没关的话，正常退出这时已经关上的闸会被它打开，退出还没走完就又能发刷新，新令牌赶不上进程退出。
#[derive(Clone)]
pub struct RotationGate(Arc<tokio::sync::watch::Sender<Rotations>>);

#[derive(Default)]
struct Rotations {
    running: usize,
    /// 还没撤销的关闸次数，大于 0 就是关着。
    stops: usize,
}

impl Default for RotationGate {
    fn default() -> Self {
        Self(Arc::new(
            tokio::sync::watch::channel(Rotations::default()).0,
        ))
    }
}

impl RotationGate {
    /// 登记一次轮换；闸已关就不登记，交回 `None`。
    fn try_begin(&self) -> Option<RotationInFlight> {
        let begun = self.0.send_if_modified(|rotations| {
            if rotations.stops > 0 {
                return false;
            }
            rotations.running += 1;
            true
        });
        begun.then(|| RotationInFlight(self.0.clone()))
    }

    /// 关闸，再等进行中的轮换都落盘，最多等 `deadline`。退出前调：续期跑在独立任务里
    /// （[`Petalfall::renew_detached`]），进程一退，没落盘的新凭据就丢了。关闸之后要刷新的外置令牌原样留着，
    /// 下次再续。
    pub async fn stop(&self, deadline: Duration) -> SettledRotations {
        let mut idle = self.0.subscribe();
        let mut running = 0;
        self.0.send_modify(|rotations| {
            rotations.stops += 1;
            running = rotations.running;
        });
        if running == 0 {
            return SettledRotations::Idle;
        }
        match tokio::time::timeout(deadline, idle.wait_for(|rotations| rotations.running == 0))
            .await
        {
            Ok(waited) => {
                waited.expect("闸的发送端由门面自己拿着，不会先于等待方放下");
                SettledRotations::Finished
            }
            Err(_) => SettledRotations::TimedOut,
        }
    }

    /// 撤销自己先前的一次 [`RotationGate::stop`]：关闸之后没有退成（拉起安装程序失败，进程接着跑）时调。
    /// 每次关闸都撤销了才重新开闸，别处（正常退出）关上的闸仍关着。没有可撤销的关闸是调用方配错了对，直接 panic。
    pub fn resume(&self) {
        let mut unpaired = false;
        self.0
            .send_modify(|rotations| match rotations.stops.checked_sub(1) {
                Some(left) => rotations.stops = left,
                None => unpaired = true,
            });
        assert!(
            !unpaired,
            "重新开闸之前没有关过闸：resume 要与先前的一次 stop 成对"
        );
    }
}

/// 一次进行中的轮换；放下即注销。
struct RotationInFlight(Arc<tokio::sync::watch::Sender<Rotations>>);

impl Drop for RotationInFlight {
    fn drop(&mut self) {
        self.0.send_modify(|rotations| rotations.running -= 1);
    }
}

/// 后台改写账户记录的通知：后台提前续期、启动前的验证与续期、启动时顺带的外置档案同步改写了账户记录之后，发出那个
/// 账户的 uuid。账户页的刷新、登录、切换与删除由界面自己发起，界面做完就重读，不经这里。
///
/// 外壳订阅它转成前端事件，界面据此重读账户、让这个账户的皮肤缓存失效：不然档案后来取到的皮肤、改过的名字只在手动
/// 刷新、重新登录或重启后才换上。放在门面上随快照共享，与 [`RotationGate`] 一样：续期多半跑在命令的快照上。
#[derive(Clone)]
pub(crate) struct AccountChanges(tokio::sync::broadcast::Sender<String>);

/// 通知的积压上限。订阅方逐条转发、几乎不积压，一次启动至多两条；真积压满了，最早的几条被挤掉，订阅方会收到
/// `Lagged` 并记下。
const ACCOUNT_CHANGES_CAPACITY: usize = 32;

impl Default for AccountChanges {
    fn default() -> Self {
        Self(tokio::sync::broadcast::Sender::new(
            ACCOUNT_CHANGES_CAPACITY,
        ))
    }
}

impl AccountChanges {
    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<String> {
        self.0.subscribe()
    }

    fn notify(&self, uuid: &str) {
        // 没有订阅方时发送报错：命令行与测试的门面没人订阅，这时也没有界面要更新。
        if self.0.send(uuid.to_owned()).is_err() {
            tracing::debug!(uuid, "账户记录在后台改写了，没有订阅方");
        }
    }
}

/// 续期的结局里账户记录被改写过没有：续成了（令牌、名字、皮肤、验证时刻），或被判定要重新登录（状态落成失效；
/// 被拒的若是重新登录之前的旧凭据则没有落，多通知一次只是让界面多读一遍）。别的失败没动记录里界面看得见的部分，
/// 顶多先写回了轮换出来的 refresh token。
fn rewrote_record<T>(outcome: &Result<T>) -> bool {
    match outcome {
        Ok(_) => true,
        Err(err) => matches!(
            err,
            crate::error::CoreError::Auth(AuthError::ReloginRequired)
        ),
    }
}

/// 外置档案的后台同步正在跑的账户，键与续期闸相同，见 [`Petalfall::sync_authlib_profile_in_background`]。
///
/// 同一个账户同一时刻只跑一份：连着点几次启动，后面的撞上还没回来的那份就不再发，那份回来时取到的就是此刻的档案。
/// 表里只有键，中毒不携带需要放弃的状态。
static PROFILE_SYNCS: LazyLock<Mutex<HashSet<GateKey>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

/// 一份进行中的后台档案同步；放下即注销。
struct ProfileSyncInFlight(GateKey);

impl ProfileSyncInFlight {
    /// 登记一份同步；这个账户已有一份在跑就不登记，交回 `None`。
    fn try_begin(key: GateKey) -> Option<Self> {
        let mut syncs = PROFILE_SYNCS.lock().unwrap_or_else(PoisonError::into_inner);
        syncs.insert(key.clone()).then(|| Self(key))
    }
}

impl Drop for ProfileSyncInFlight {
    fn drop(&mut self) {
        PROFILE_SYNCS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.0);
    }
}

/// 后台提前续期因网络或登录服务故障失败时留下的原错误，键与续期闸相同。
///
/// 网络卡住时一轮带退避重试的令牌链要跑上一分钟。启动排在这样一次后台续期后面，拿到闸时要是再从头重试一轮，
/// 玩家就要等两分钟，结论多半一样。所以启动拿到闸后取走这里的错误直接报（见
/// [`Petalfall::ensure_account_fresh_timed`]）。只认启动开始排队之后才失败的那一次：更早的失败那时没人在等，
/// 网络这会儿可能已经好了，启动照常自己续。
static AHEAD_FAILURES: LazyLock<Mutex<HashMap<GateKey, ParkedFailure>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

struct ParkedFailure {
    at: Instant,
    error: crate::error::CoreError,
}

/// 原错误只在表里留一份，取走即删；表里只有错误本身，中毒不携带需要放弃的状态。
fn park_ahead_failure(key: GateKey, error: crate::error::CoreError) {
    AHEAD_FAILURES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(
            key,
            ParkedFailure {
                at: Instant::now(),
                error,
            },
        );
}

/// 取走 `asked`（启动开始排队的时刻）之后才留下的失败；更早的一并清掉，不留到下一次。
fn take_ahead_failure(key: &GateKey, asked: Instant) -> Option<crate::error::CoreError> {
    AHEAD_FAILURES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(key)
        .filter(|parked| parked.at >= asked)
        .map(|parked| parked.error)
}

/// 连不上或登录服务故障：短时间内再试一轮多半同样失败，账户本身没问题。
fn unreachable_service(err: &crate::error::CoreError) -> bool {
    matches!(
        err,
        crate::error::CoreError::Auth(
            AuthError::Http { .. } | AuthError::ServiceUnavailable { .. }
        )
    )
}

fn note(timing: &Mutex<VerifyTiming>, update: impl FnOnce(&mut VerifyTiming)) {
    update(&mut timing.lock().unwrap_or_else(PoisonError::into_inner));
}

/// 凭据库读不出来时做的处置：原文件改名留存，按空凭据库继续。供启动提示告诉用户。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialRecovery {
    /// 原文件改名后的路径，内容原样未动：回到原来那台机器、原来那个 Windows 用户下，把它改回
    /// `credentials.bin` 就能找回账户。
    pub preserved: PathBuf,
    /// 读不出来的原因，含原因链。
    pub error: String,
}

/// 本进程里改名留存过的凭据库，按凭据库路径记。哪条命令先碰上坏文件都只处置这一次（改名之后就是
/// 空库），启动提示事后来这里取经过，不必赶在别的命令之前读。
#[cfg(windows)]
static CREDENTIAL_RECOVERIES: LazyLock<Mutex<HashMap<PathBuf, Vec<CredentialRecovery>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 表里只有已经发生过的事实，中毒不携带需要放弃的状态。
#[cfg(windows)]
fn credential_recoveries_at(path: &Path) -> Vec<CredentialRecovery> {
    CREDENTIAL_RECOVERIES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(path)
        .cloned()
        .unwrap_or_default()
}

#[cfg(windows)]
fn record_credential_recovery(path: &Path, recovery: CredentialRecovery) {
    CREDENTIAL_RECOVERIES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(path.to_owned())
        .or_default()
        .push(recovery);
}

/// 把读不出来的凭据库改名到同目录下一个还没被占用的留存名（`credentials.bin.broken-<本地时间>`，
/// 同一秒里重名时追加 `-2`、`-3`），返回新路径。在账户库锁内调用。
///
/// 改名失败照实报错：这时按空库继续的话，下一次登录就会把用户的文件盖掉。
#[cfg(windows)]
fn preserve_unreadable_credentials(path: &Path) -> Result<PathBuf> {
    preserve_unreadable_credentials_at(path, chrono::Local::now())
}

/// 取名用的时刻由调用方给：同一秒里重名这件事，取系统时钟时测不稳。
#[cfg(windows)]
fn preserve_unreadable_credentials_at(
    path: &Path,
    now: chrono::DateTime<chrono::Local>,
) -> Result<PathBuf> {
    use chrono::{Datelike, Timelike};
    let base = format!(
        "{}{BROKEN_SUFFIX}{:04}{:02}{:02}-{:02}{:02}{:02}",
        path.display(),
        now.year(),
        now.month(),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    );
    let io_error = |path: &Path| {
        let path = path.to_owned();
        move |source| petalfall_base::Error::Io { path, source }
    };
    let mut candidate = PathBuf::from(&base);
    let mut attempt = 1u32;
    // Windows 上的 rename 会顶掉已存在的目标，先确认留存名没被占用，不能覆盖上一份留存。
    while candidate.try_exists().map_err(io_error(&candidate))? {
        attempt += 1;
        candidate = PathBuf::from(format!("{base}-{attempt}"));
    }
    std::fs::rename(path, &candidate).map_err(io_error(path))?;
    Ok(candidate)
}

/// 外置登录服务器的探测结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthServerInfo {
    /// 解析出的 API 根地址（以 `/` 结尾），后续登录与刷新都用它。
    pub api_root: String,
    /// 元数据里的服务器名；元数据没写时为 API 根地址的主机名。
    pub server_name: String,
    /// API 根地址的主机名。
    pub host: String,
}

/// 外置登录第一步（账号密码认证）的结果。
pub enum AuthlibLogin {
    /// 已绑定角色并落库，成为当前账户。
    LoggedIn(Account),
    /// 账户下有多个角色且服务器没有替用户选定：等用户选一个后调 [`Petalfall::select_authlib_profile`]。
    SelectProfile(AuthlibPending),
}

/// 外置登录等待选择角色期间保留的会话。含令牌，只存在于后端内存，绝不交给前端。
#[derive(Clone)]
pub struct AuthlibPending {
    pub server: AuthServerInfo,
    pub access_token: String,
    pub client_token: String,
    pub profiles: Vec<GameProfile>,
    /// 这次登录填的账号，选完角色后随凭据落盘。
    pub username: String,
}

impl std::fmt::Debug for AuthlibPending {
    // 手写 Debug：派生出来的会把令牌原样打进日志。
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthlibPending")
            .field("server", &self.server)
            .field("profiles", &self.profiles)
            .finish_non_exhaustive()
    }
}

/// 走完微软设备码登录的网络部分，返回一个尚未落库的账户。
///
/// 流程：请求设备码 -> `on_code` 回调（供 UI 展示 user_code 与验证网址）-> 轮询令牌 -> XBL/XSTS/
/// Minecraft/profile -> 组装账户。落库与「设为当前」由调用方在网络结束后再做。
pub async fn perform_microsoft_login(
    auth: &MicrosoftAuth,
    on_code: impl FnOnce(&DeviceCodeResponse),
) -> Result<Account> {
    let device = auth.begin_device_code().await?;
    on_code(&device);
    let token = auth.poll_device_code(&device).await?;
    let session = auth.complete_login(&token).await?;
    Ok(account_from_session(&session))
}

/// 把一次微软会话摊平成可持久化的账户记录（缓存 Minecraft 令牌与到期时间，供下次免握手启动）。
fn account_from_session(session: &MicrosoftSession) -> Account {
    Account {
        last_verified_at: Some(unix_millis()),
        skin: session.skin.clone(),
        cape: session.cape.clone(),
        xuid: session.xuid.clone(),
        ..Account::new(
            session.profile.id.clone(),
            session.profile.name.clone(),
            AccountCredentials::Microsoft(MicrosoftCredentials {
                refresh_token: session.refresh_token.clone(),
                minecraft_token: Some(session.minecraft_token.clone()),
                minecraft_expires_at: Some(session.minecraft_expires_at),
            }),
        )
    }
}

/// 组装一个刚验证过的外置登录账户。
fn authlib_account(
    server: &AuthServerInfo,
    username: &str,
    access_token: String,
    client_token: String,
    profile: GameProfile,
    skin: Option<SkinRef>,
) -> Account {
    Account {
        last_verified_at: Some(unix_millis()),
        auth_server: Some(server.server_name.clone()),
        skin,
        ..Account::new(
            profile.id,
            profile.name,
            AccountCredentials::AuthlibInjector(YggdrasilCredentials {
                api_root: server.api_root.clone(),
                access_token,
                client_token,
                username: Some(username.to_owned()),
            }),
        )
    }
}

/// 值得提前续期的账户：没被判定要重新登录的微软账户，Minecraft 令牌没有或在 `within` 之内到期。
fn microsoft_expiring_within(account: &Account, within: Duration) -> bool {
    microsoft_expiring_at(account, unix_millis() / 1000, within)
}

/// 同 [`microsoft_expiring_within`]，此刻（Unix 秒）由调用方给，边界才测得准。
fn microsoft_expiring_at(account: &Account, now_secs: u64, within: Duration) -> bool {
    match &account.credentials {
        AccountCredentials::Microsoft(creds) => {
            account.status != AccountStatus::Expired
                && !creds.minecraft_token_valid_at(now_secs.saturating_add(within.as_secs()))
        }
        AccountCredentials::AuthlibInjector(_) | AccountCredentials::Offline => false,
    }
}

/// 外置刷新被服务器以「令牌无效」拒绝，等同于凭据失效。
fn is_rejected_token(err: &AuthError) -> bool {
    matches!(err, AuthError::Yggdrasil { error, .. } if error == petalfall_auth::yggdrasil::FORBIDDEN_OPERATION)
}

/// 按先后取第一个非空白的 client_id，去掉首尾空白。
fn first_client_id<'a>(candidates: impl IntoIterator<Item = Option<&'a str>>) -> Option<String> {
    candidates
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|id| !id.is_empty())
        .map(str::to_owned)
}

/// 配置之外的 client_id：运行期环境变量 [`MSA_CLIENT_ID_ENV`] 优先，其次构建时内嵌的值。门面构造时取一次存下，
/// 测试门面不取，测试结果就不随跑测试的机器设没设这个变量、编译时有没有内嵌而变。
pub(crate) fn fallback_msa_client_id() -> Option<String> {
    let runtime = std::env::var(MSA_CLIENT_ID_ENV).ok();
    first_client_id([runtime.as_deref(), EMBEDDED_MSA_CLIENT_ID])
}

impl Petalfall {
    /// 解析微软登录 client_id：配置优先，其次门面构造时取到的环境变量或内嵌值（[`fallback_msa_client_id`]）。
    /// 都没有时报 [`AuthError::MsaClientIdMissing`]。
    pub(crate) fn msa_client_id(&self) -> Result<String> {
        first_client_id([
            self.config().msa_client_id.as_deref(),
            self.msa_fallback_client_id(),
        ])
        .ok_or_else(|| AuthError::MsaClientIdMissing.into())
    }

    /// 有没有可用的微软登录 client_id。没有时前端把微软登录的入口显示为不可用。
    pub fn microsoft_login_available(&self) -> bool {
        self.msa_client_id().is_ok()
    }

    /// 装配不挂取消令牌的微软客户端。续期用它：令牌链一开跑就要走完，见 [`Petalfall::renew_detached`]。
    fn msa_client(&self) -> Result<MicrosoftAuth> {
        Ok(MicrosoftAuth::new(self.http(), self.msa_client_id()?)
            .with_endpoints(self.msa_endpoints().clone()))
    }

    /// 装配登录用的微软客户端；门面快照挂了取消令牌时客户端也挂上。
    fn microsoft_auth(&self) -> Result<MicrosoftAuth> {
        let auth = self.msa_client()?;
        Ok(match self.cancel_token() {
            Some(token) => auth.with_cancel(token.clone()),
            None => auth,
        })
    }

    fn yggdrasil(&self, api_root: &str) -> YggdrasilClient {
        YggdrasilClient::new(self.http(), api_root)
    }

    /// 排进这个账户的续期闸，见 [`REFRESH_GATES`]。
    async fn refresh_gate(&self, uuid: &str) -> OwnedMutexGuard<()> {
        self.gate_of(uuid).lock_owned().await
    }

    /// 同 [`Petalfall::refresh_gate`]，另交回排了多久：闸空着为零，前面有续期在跑才计时。
    async fn refresh_gate_queued(&self, uuid: &str) -> (OwnedMutexGuard<()>, Duration) {
        let gate = self.gate_of(uuid);
        if let Ok(guard) = gate.clone().try_lock_owned() {
            return (guard, Duration::ZERO);
        }
        let asked = Instant::now();
        let guard = gate.lock_owned().await;
        (guard, asked.elapsed())
    }

    fn gate_of(&self, uuid: &str) -> Arc<AsyncMutex<()>> {
        // 表里只有闸本身，中毒不携带需要放弃的状态。
        let mut gates = REFRESH_GATES.lock().unwrap_or_else(PoisonError::into_inner);
        gates
            .entry(self.gate_key(uuid))
            .or_insert_with(|| Arc::new(AsyncMutex::new(())))
            .clone()
    }

    /// 在阻塞线程池上跑一段账户库读写，供异步流程调用。
    async fn blocking<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Petalfall) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let this = self.clone();
        tokio::task::spawn_blocking(move || work(&this)).await?
    }

    /// 就地造一个离线账户（不落库，供「给个名字直接开」的即用即弃场景）。
    ///
    /// 用户名先过硬性校验（空/引号/超长直接报错），软性告警（含非标准字符）经事件通道上抛。
    /// 要让账户在下次打开启动器时还在，用 [`Petalfall::add_offline_account`]。
    pub fn create_offline_account(
        &self,
        name: &str,
        events: Option<&EventSink>,
    ) -> Result<Account> {
        let UsernameCheck { warnings } = validate_username(name)?;
        for warning in warnings {
            emit(events, CoreEvent::warning(warning));
        }
        Ok(offline_account(name)?)
    }

    /// 保存一个离线账户并把它设为当前账户，返回落库后的账户。
    ///
    /// 校验与告警走与 [`Petalfall::create_offline_account`] 同一条路，保证两条入口对用户名的判定一致。
    /// 同名重复保存是幂等的。离线库的选中项在仲裁里优先，所以保存即成为全局当前账户。
    pub fn add_offline_account(&self, name: &str, events: Option<&EventSink>) -> Result<Account> {
        let UsernameCheck { warnings } = validate_username(name)?;
        for warning in warnings {
            emit(events, CoreEvent::warning(warning));
        }
        let _guard = lock_account_db();
        Ok(self.open_offline_accounts()?.add(name)?)
    }

    /// 全部账户：凭据库（微软/外置）在前，离线账户在后。
    pub fn accounts(&self) -> Result<Vec<Account>> {
        let _guard = lock_account_db();
        let mut accounts = self.credential_accounts()?;
        accounts.extend(self.open_offline_accounts()?.accounts());
        Ok(accounts)
    }

    /// 本进程里这个数据目录下凭据库读不出来、被改名留存的经过；没有过为空。
    ///
    /// 先打开一次凭据库：坏文件要是还没被哪条命令碰到，就在这一刻处置。启动提示调用它，不必赶在
    /// 账户列表之前。
    pub async fn credential_recoveries(&self) -> Result<Vec<CredentialRecovery>> {
        self.blocking(|petalfall| {
            let _guard = lock_account_db();
            petalfall.credential_recoveries_unlocked()
        })
        .await
    }

    /// 按 uuid 跨两库查账户（含令牌，供启动路径取用）。
    pub fn find_account(&self, uuid: &str) -> Result<Option<Account>> {
        let _guard = lock_account_db();
        self.find_account_unlocked(uuid)
    }

    /// 当前账户（若有），仲裁规则见模块文档。
    pub fn current_account(&self) -> Result<Option<Account>> {
        let _guard = lock_account_db();
        if let Some(account) = self.open_offline_accounts()?.current() {
            return Ok(Some(account));
        }
        self.credential_current()
    }

    /// 切换当前账户（uuid 属哪个库自动判定）。
    pub fn set_current_account(&self, uuid: &str) -> Result<()> {
        let _guard = lock_account_db();
        self.set_current_unlocked(uuid)
    }

    /// 删除账户（uuid 属哪个库自动判定）。
    ///
    /// 删掉凭据账户后补一次选中权回落：切到凭据账户时离线选中项已被清空，若删掉的又正是最后一个
    /// 凭据账户，两个库就会同时没有选中项——列表里明明还留着离线号，当前账户却是空的。回落到剩余
    /// 离线账户的第一个，与 [`OfflineAccountStore::remove`] 自身的回落语义一致。
    pub fn remove_account(&self, uuid: &str) -> Result<()> {
        let _guard = lock_account_db();
        let mut offline = self.open_offline_accounts()?;
        if offline.find(uuid).is_some() {
            return Ok(offline.remove(uuid)?);
        }
        self.credential_remove(uuid)?;
        if self.credential_current()?.is_none()
            && offline.current().is_none()
            && let Some(first) = offline.accounts().into_iter().next()
        {
            offline.set_current(&first.uuid)?;
        }
        Ok(())
    }

    /// 走微软设备码登录，账户落库并成为当前账户，返回落库后的账户。
    ///
    /// 同一 uuid 已存在时覆盖原记录（重新登录），加入时刻保留。快照挂了取消令牌时，取消在网络阶段
    /// 任一步生效并以 [`AuthError::Cancelled`] 返回，此时库不会被写入。
    pub async fn microsoft_login(
        &self,
        on_code: impl FnOnce(&DeviceCodeResponse),
    ) -> Result<Account> {
        Self::ensure_credential_store()?;
        let account = perform_microsoft_login(&self.microsoft_auth()?, on_code).await?;
        self.blocking(move |petalfall| petalfall.store_login(account))
            .await
    }

    /// 探测外置登录服务器：按 authlib-injector 的 API 地址指示解析出 API 根地址并取元数据，
    /// 总时限 [`AUTH_SERVER_TIMEOUT`]。`server_url` 须已是带协议头的完整地址。
    pub async fn probe_auth_server(&self, server_url: &str) -> Result<AuthServerInfo> {
        let ali = petalfall_auth::yggdrasil::prefetch_metadata(
            &self.http(),
            server_url,
            AUTH_SERVER_TIMEOUT,
        )
        .await?;
        let host = reqwest::Url::parse(&ali.api_root)
            .ok()
            .and_then(|url| url.host_str().map(str::to_owned))
            .ok_or_else(|| AuthError::Response {
                context: "外置登录服务器地址",
                detail: format!("解析出的 API 地址 {} 没有主机名", ali.api_root),
            })?;
        let server_name = ali
            .metadata
            .server_name()
            .map(str::to_owned)
            .unwrap_or_else(|| host.clone());
        Ok(AuthServerInfo {
            api_root: ali.api_root,
            server_name,
            host,
        })
    }

    /// 外置登录第一步：探测服务器、账号密码认证，能确定角色就直接落库并设为当前。
    ///
    /// - 服务器已替这个令牌选定角色：直接用它。
    /// - 没选定、账户下恰好一个角色：用刷新把令牌绑定到这个角色（未绑定的令牌进不了多人服务器）。
    /// - 没选定、多个角色：返回 [`AuthlibLogin::SelectProfile`]，等用户选。
    /// - 一个角色都没有：[`AuthError::YggdrasilNoProfile`]。
    ///
    /// 密码只在这一次请求里用，不落盘。
    pub async fn authlib_login(
        &self,
        server_url: &str,
        username: &str,
        password: &str,
    ) -> Result<AuthlibLogin> {
        Self::ensure_credential_store()?;
        let server = self.probe_auth_server(server_url).await?;
        let client = self.yggdrasil(&server.api_root);
        let resp = client.authenticate(username, password, None).await?;
        if let Some(profile) = resp.selected_profile {
            let account = self
                .finish_authlib(
                    &client,
                    &server,
                    username,
                    resp.access_token,
                    resp.client_token,
                    profile,
                )
                .await?;
            return Ok(AuthlibLogin::LoggedIn(account));
        }
        let pending = AuthlibPending {
            server,
            access_token: resp.access_token,
            client_token: resp.client_token,
            profiles: resp.available_profiles,
            username: username.to_owned(),
        };
        match pending.profiles.as_slice() {
            [] => Err(AuthError::YggdrasilNoProfile.into()),
            [only] => {
                let only = only.clone();
                Ok(AuthlibLogin::LoggedIn(
                    self.select_authlib_profile(&pending, &only).await?,
                ))
            }
            _ => Ok(AuthlibLogin::SelectProfile(pending)),
        }
    }

    /// 外置登录第二步：把等待中的令牌绑定到选中的角色，落库并设为当前账户。
    ///
    /// `profile` 必须取自 `pending.profiles`；服务器绑定后回报的角色与所选不符时报协议错误。
    pub async fn select_authlib_profile(
        &self,
        pending: &AuthlibPending,
        profile: &GameProfile,
    ) -> Result<Account> {
        Self::ensure_credential_store()?;
        let client = self.yggdrasil(&pending.server.api_root);
        let resp = client
            .refresh(
                &pending.access_token,
                Some(&pending.client_token),
                Some(profile),
            )
            .await?;
        let bound = resp.selected_profile.ok_or_else(|| AuthError::Response {
            context: "绑定外置登录角色",
            detail: "服务器未返回绑定后的角色".into(),
        })?;
        if bound.id != profile.id {
            return Err(AuthError::Response {
                context: "绑定外置登录角色",
                detail: format!("请求绑定 {}，服务器返回的是 {}", profile.id, bound.id),
            }
            .into());
        }
        self.finish_authlib(
            &client,
            &pending.server,
            &pending.username,
            resp.access_token,
            resp.client_token,
            bound,
        )
        .await
    }

    /// 等待选择的每个角色当前的皮肤，与 `pending.profiles` 一一对应，供角色列表画头像。
    ///
    /// 并发查询，每个角色限时 [`PROFILE_SKIN_TIMEOUT`]；取不到的记 warn 并为 None，界面画按角色 UUID 选的默认皮肤。
    pub async fn authlib_profile_skins(&self, pending: &AuthlibPending) -> Vec<Option<SkinRef>> {
        let mut tasks = tokio::task::JoinSet::new();
        for (index, profile) in pending.profiles.iter().enumerate() {
            let client = self.yggdrasil(&pending.server.api_root);
            let id = profile.id.clone();
            tasks.spawn(async move {
                let skin = match tokio::time::timeout(
                    PROFILE_SKIN_TIMEOUT,
                    profile_skin_or_warn(&client, &id),
                )
                .await
                {
                    Ok(skin) => skin,
                    Err(_) => {
                        tracing::warn!(profile_id = %id, "查询外置角色皮肤超时，界面改画默认皮肤");
                        None
                    }
                };
                (index, skin)
            });
        }
        let mut skins = vec![None; pending.profiles.len()];
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((index, skin)) => skins[index] = skin,
                Err(err) => tracing::warn!(error = %err, "查询外置角色皮肤的后台任务异常结束"),
            }
        }
        skins
    }

    /// 外置登录收尾：取角色的皮肤与披风（取不到只记 warn，不影响登录）、落库、设为当前。
    async fn finish_authlib(
        &self,
        client: &YggdrasilClient,
        server: &AuthServerInfo,
        username: &str,
        access_token: String,
        client_token: String,
        profile: GameProfile,
    ) -> Result<Account> {
        let textures = profile_textures_or_warn(client, &profile.id).await;
        let account = Account {
            cape: textures.cape,
            ..authlib_account(
                server,
                username,
                access_token,
                client_token,
                profile,
                textures.skin,
            )
        };
        self.blocking(move |petalfall| petalfall.store_login(account))
            .await
    }

    /// 刷新账户信息，返回更新后的记录。
    ///
    /// - 微软：重走令牌链，名字、皮肤与披风以这次取到的为准。
    /// - 外置：先校验令牌。仍有效就只从会话服务器更新角色名、皮肤与披风，令牌不动：刷新会让旧令牌当场作废，
    ///   正在运行的游戏手里拿着的就是它，作废了游戏里进多人服务器会被判会话无效。校验判失效才刷新令牌。
    /// - 离线：没有可刷新的凭据，原样返回。
    ///
    /// 服务器判定凭据失效（微软刷新令牌被判需重登、外置令牌被拒）时把账户落成「需要重新登录」并报
    /// [`AuthError::ReloginRequired`]；网络故障原样冒泡、状态不变。
    ///
    /// 刷新跑在独立任务里：调用方被取消时以 [`AuthError::Cancelled`] 返回，刷新照样跑完落盘
    /// （见 [`Petalfall::renew_detached`]）。
    pub async fn refresh_account(&self, uuid: &str) -> Result<Account> {
        let target = uuid.to_owned();
        self.renew_detached(uuid, |petalfall| async move {
            petalfall.refresh_account_now(&target).await
        })
        .await
    }

    async fn refresh_account_now(&self, uuid: &str) -> Result<Account> {
        let _gate = self.refresh_gate(uuid).await;
        let account = self.stored_account(uuid).await?;
        match &account.credentials {
            AccountCredentials::Microsoft(creds) => {
                self.refresh_microsoft(&account, &creds.refresh_token).await
            }
            AccountCredentials::AuthlibInjector(creds) => {
                let client = self.yggdrasil(&creds.api_root);
                if client
                    .validate(&creds.access_token, Some(&creds.client_token))
                    .await?
                {
                    return self.sync_authlib_profile(&client, &account).await;
                }
                self.refresh_authlib(&account, creds).await
            }
            AccountCredentials::Offline => Ok(account),
        }
    }

    /// 启动前确保账户凭据可用，返回可直接注入启动参数的账户。
    ///
    /// - 微软：缓存的 Minecraft 令牌仍有效则原样返回（不联网、不开库），否则用 refresh_token 续期并回写。
    /// - 外置：先向服务器校验令牌，有效则记一次验证时刻；无效则刷新令牌并回写。
    /// - 离线：原样返回。
    ///
    /// 续期被判定为凭据失效时账户落成「需要重新登录」并报 [`AuthError::ReloginRequired`]。联网改写了账户记录后发
    /// 账户变更通知（[`AccountChanges`]）；外置令牌有效时另在后台顺带同步一次角色档案，不等它。
    ///
    /// 要联网时先排进这个账户的续期闸，再以库里此刻的记录为准：排队期间别处可能刚续过，
    /// 传进来的那份凭据已经作废。联网的部分跑在独立任务里：启动被取消时以 [`AuthError::Cancelled`]
    /// 返回，续期照样跑完落盘（见 [`Petalfall::renew_detached`]）。
    pub async fn ensure_account_fresh(&self, account: &Account) -> Result<Account> {
        self.ensure_account_fresh_timed(account).await.0
    }

    /// 同 [`Petalfall::ensure_account_fresh`]，另交回时间花在了哪里（排队还是联网），成功失败都有。
    ///
    /// 排闸时前面是一次后台提前续期、它又在这个启动开始排队之后因网络或登录服务故障失败了，就直接沿用它的
    /// 原错误、不再联网（见 `AHEAD_FAILURES`）：刚跑完一轮带退避重试的令牌链，再从头重试一轮只会让玩家
    /// 多等同样久，结论多半一样。
    pub async fn ensure_account_fresh_timed(
        &self,
        account: &Account,
    ) -> (Result<Account>, VerifyTiming) {
        match &account.credentials {
            AccountCredentials::Microsoft(creds)
                if creds.minecraft_token_valid_at(unix_millis() / 1000) =>
            {
                return (Ok(account.clone()), VerifyTiming::default());
            }
            AccountCredentials::Offline => return (Ok(account.clone()), VerifyTiming::default()),
            AccountCredentials::Microsoft(_) | AccountCredentials::AuthlibInjector(_) => {}
        }
        let timing = Arc::new(Mutex::new(VerifyTiming::default()));
        let record = timing.clone();
        let target = account.uuid.clone();
        // 调用方还在等：这一帧返回（含被取消提前返回）或整个 future 被丢弃时放下，排着队的任务据此知道没人等了。
        let waiting = Arc::new(());
        let still_waiting = Arc::downgrade(&waiting);
        let fresh = self
            .renew_detached(&account.uuid, |petalfall| async move {
                petalfall
                    .ensure_account_fresh_now(&target, &record, &still_waiting)
                    .await
            })
            .await;
        drop(waiting);
        let timing = *timing.lock().unwrap_or_else(PoisonError::into_inner);
        (fresh, timing)
    }

    /// 在独立任务里跑一次续期（排闸、读库、联网、落盘一口气做完），调用方只等它的结果。
    ///
    /// 外置刷新与微软令牌链都会轮换凭据：请求一发出，服务器那边的旧凭据就可能作废，新凭据只在回音里。
    /// 续期要是跑在调用方的 future 里，启动被取消、命令层在宽限期满后丢掉 future 时，回音跟着被丢，
    /// 账户就只能重新登录。所以调用方被取消（快照上的取消令牌触发，或 future 被丢弃）时只是不再等，
    /// 续期照样跑完落盘；续期闸由任务自己持有，排在后面的续期等它落完盘才读库。令牌链因此不挂取消令牌。
    /// 已经取消了才来的续期不开始；启动前的续期在排闸期间调用方走了的，拿到闸也不开始（见
    /// [`Petalfall::ensure_account_fresh_timed`]）。
    async fn renew_detached<F, T>(
        &self,
        uuid: &str,
        renewal: impl FnOnce(Petalfall) -> F,
    ) -> Result<T>
    where
        F: std::future::Future<Output = Result<T>> + Send + 'static,
        T: Send + 'static,
    {
        if self.is_cancelled() {
            return Err(AuthError::Cancelled.into());
        }
        let renewal = renewal(self.clone());
        let target = uuid.to_owned();
        let task = tokio::spawn(async move {
            let outcome = renewal.await;
            // 调用方这时可能已经走了，错误没有别的去处。取消不是续期的结论，不记。
            if let Err(err) = &outcome
                && !err.is_cancelled()
            {
                tracing::warn!(uuid = %target, error = %err, "续期失败");
            }
            outcome
        });
        let joined = match self.cancel_token() {
            Some(token) => match token.run_until_cancelled(task).await {
                Some(joined) => joined,
                None => {
                    tracing::info!(
                        uuid,
                        "续期的调用方已取消：已经发出的续期在后台跑完并落盘，还在排队的拿到闸也不再开始"
                    );
                    return Err(AuthError::Cancelled.into());
                }
            },
            None => task.await,
        };
        joined?
    }

    async fn ensure_account_fresh_now(
        &self,
        uuid: &str,
        timing: &Mutex<VerifyTiming>,
        still_waiting: &std::sync::Weak<()>,
    ) -> Result<Account> {
        let asked = Instant::now();
        let (_gate, queued) = self.refresh_gate_queued(uuid).await;
        note(timing, |timing| timing.queued = queued);
        let account = self.stored_account(uuid).await?;
        // 读完库再看：读库也要等阻塞线程池，调用方可能在这期间走掉。从这里到取走后台的失败结论之间没有 await。
        if still_waiting.strong_count() == 0 {
            // 启动被取消了：还没联网，不开始。后台留下的失败结论也不该被它取走，留给后面还在等的启动。
            return Err(AuthError::Cancelled.into());
        }
        let started = Instant::now();
        let verified = match &account.credentials {
            AccountCredentials::Microsoft(creds) => {
                if creds.minecraft_token_valid_at(unix_millis() / 1000) {
                    return Ok(account.clone());
                }
                if let Some(err) = take_ahead_failure(&self.gate_key(uuid), asked) {
                    note(timing, |timing| timing.reused_failure = true);
                    return Err(err);
                }
                self.refresh_microsoft(&account, &creds.refresh_token).await
            }
            AccountCredentials::AuthlibInjector(creds) => {
                let client = self.yggdrasil(&creds.api_root);
                match client
                    .validate(&creds.access_token, Some(&creds.client_token))
                    .await
                {
                    Ok(true) => {
                        let uuid = account.uuid.clone();
                        let checked = self
                            .blocking(move |petalfall| {
                                petalfall.update_credential_account(&uuid, |stored| {
                                    stored.last_verified_at = Some(unix_millis());
                                    stored.status = AccountStatus::Ok;
                                })
                            })
                            .await;
                        if checked.is_ok() {
                            self.sync_authlib_profile_in_background(&creds.api_root, &account.uuid);
                        }
                        checked
                    }
                    Ok(false) => self.refresh_authlib(&account, creds).await,
                    Err(err) => Err(err.into()),
                }
            }
            AccountCredentials::Offline => return Ok(account.clone()),
        };
        note(timing, |timing| timing.online = Some(started.elapsed()));
        if rewrote_record(&verified) {
            self.account_changes.notify(uuid);
        }
        verified
    }

    /// 当前账户是微软账户、且 Minecraft 令牌在 [`RENEW_AHEAD_WITHIN`] 之内就要到期时，提前续期。
    ///
    /// Minecraft 令牌只有一天的有效期，一天玩一次的人每次点启动都要先等令牌链走完（串行几次 HTTPS
    /// 往返，网络慢时好几秒）。启动器开着时在后台提前续掉，点启动时只剩一次读库。只管微软账户：外置
    /// 令牌有没有失效在本地看不出来，启动时无论如何要向服务器校验一次，提前做省不了时间。已判定要重新
    /// 登录的账户跳过，续了只会再被拒一次。
    ///
    /// 和启动前的续期排同一把闸：点启动时这边正在续，启动那边等它落盘后直接用新令牌；这边因网络或登录服务
    /// 故障失败，结局是 [`AheadOutcome::Unreachable`]，原错误留给那个启动沿用。其余失败照常以 `Err` 返回。
    /// 续成了、或账户被判定要重新登录，都发账户变更通知（[`AccountChanges`]）：名字、皮肤与状态可能都变了。
    pub async fn renew_current_ahead(&self) -> Result<AheadOutcome> {
        let Some(account) = self
            .blocking(|petalfall| petalfall.current_account())
            .await?
        else {
            return Ok(AheadOutcome::NotNeeded);
        };
        if !microsoft_expiring_within(&account, RENEW_AHEAD_WITHIN) {
            return Ok(AheadOutcome::NotNeeded);
        }
        let target = account.uuid.clone();
        self.renew_detached(&account.uuid, |petalfall| async move {
            petalfall.renew_ahead_now(&target).await
        })
        .await
    }

    async fn renew_ahead_now(&self, uuid: &str) -> Result<AheadOutcome> {
        let _gate = self.refresh_gate(uuid).await;
        // 排队期间启动或账户页可能刚续过，以库里此刻的记录为准。
        let account = self.stored_account(uuid).await?;
        let refresh_token = match &account.credentials {
            AccountCredentials::Microsoft(creds)
                if microsoft_expiring_within(&account, RENEW_AHEAD_WITHIN) =>
            {
                creds.refresh_token.clone()
            }
            _ => return Ok(AheadOutcome::NotNeeded),
        };
        let renewed = self.refresh_microsoft(&account, &refresh_token).await;
        if rewrote_record(&renewed) {
            self.account_changes.notify(uuid);
        }
        match renewed {
            Ok(fresh) => Ok(AheadOutcome::Renewed(Box::new(fresh))),
            Err(err) if unreachable_service(&err) => {
                tracing::warn!(
                    uuid,
                    error = %err,
                    causes = %petalfall_base::error_with_causes(&err),
                    "后台提前续期因网络或登录服务故障没续成，下次检查或启动时再续"
                );
                // 还拿着闸时放下：正排在后面的启动一拿到闸就看得到。
                park_ahead_failure(self.gate_key(uuid), err);
                Ok(AheadOutcome::Unreachable)
            }
            Err(err) => Err(err),
        }
    }

    /// 外置令牌轮换的闸，这个门面与它的快照共用一道。外壳在常驻门面旁留一份，退出时不经门面锁就能关。
    pub fn rotation_gate(&self) -> RotationGate {
        self.rotations.clone()
    }

    fn gate_key(&self, uuid: &str) -> GateKey {
        (self.data_dir().to_path_buf(), uuid.to_owned())
    }

    /// 在阻塞线程池上按 uuid 取库里的账户，不存在即报 [`AuthError::AccountNotFound`]。
    async fn stored_account(&self, uuid: &str) -> Result<Account> {
        let lookup = uuid.to_owned();
        self.blocking(move |petalfall| petalfall.find_account(&lookup))
            .await?
            .ok_or_else(|| AuthError::AccountNotFound(uuid.to_owned()).into())
    }

    async fn refresh_microsoft(&self, account: &Account, refresh_token: &str) -> Result<Account> {
        let auth = self.msa_client()?;
        let msa = match auth.refresh(refresh_token).await {
            Ok(msa) => msa,
            Err(AuthError::ReloginRequired) => return self.expire(account).await,
            Err(err) => return Err(err.into()),
        };
        self.keep_rotated_refresh_token(&account.uuid, refresh_token, &msa.refresh_token)
            .await?;
        let session = auth.complete_login(&msa).await?;
        let fresh = account_from_session(&session);
        let uuid = account.uuid.clone();
        self.blocking(move |petalfall| {
            petalfall.update_credential_account(&uuid, |stored| {
                // 整条替换但保留加入时刻；档案 uuid 不会变，名字、皮肤与披风以这次取到的为准。
                let added_at = stored.added_at;
                *stored = Account { added_at, ..fresh };
            })
        })
        .await
    }

    /// 令牌端点换出来的 refresh token 立刻写回，不等令牌链走完：后面几步可能撞上服务故障，那时旧令牌
    /// 可能已经作废，新令牌要是只留在内存里，下一次续期就只能拿作废的去换，账户被判成要重新登录。
    ///
    /// 只在库里还是换出它的那一份时才写：等回音的这段时间里用户可能已经重新登录，库里那份更新。
    async fn keep_rotated_refresh_token(
        &self,
        uuid: &str,
        used: &str,
        rotated: &str,
    ) -> Result<()> {
        let uuid = uuid.to_owned();
        let used = used.to_owned();
        let rotated = rotated.to_owned();
        self.blocking(move |petalfall| {
            petalfall.update_credential_account(&uuid, |stored| {
                if let AccountCredentials::Microsoft(creds) = &mut stored.credentials
                    && creds.refresh_token == used
                {
                    creds.refresh_token = rotated;
                }
            })
        })
        .await?;
        Ok(())
    }

    async fn refresh_authlib(
        &self,
        account: &Account,
        creds: &YggdrasilCredentials,
    ) -> Result<Account> {
        let client = self.yggdrasil(&creds.api_root);
        // 请求一发出旧令牌就可能作废，到新令牌落盘为止，退出都要等它；退出已经开始就不发（见 [`RotationGate`]）。
        let Some(rotating) = self.rotations.try_begin() else {
            tracing::info!(
                uuid = %account.uuid,
                "落樱正在退出，不再刷新外置令牌：旧令牌原样留着，下次再续"
            );
            return Err(AuthError::Cancelled.into());
        };
        let resp = match client
            .refresh(&creds.access_token, Some(&creds.client_token), None)
            .await
        {
            Ok(resp) => resp,
            Err(err) if is_rejected_token(&err) => return self.expire(account).await,
            Err(err) => return Err(err.into()),
        };
        // 旧令牌此刻已经作废，新令牌先落盘再查档案：档案接口慢或连不上时要退避好一阵。
        let name = resp.selected_profile.map(|p| p.name);
        let uuid = account.uuid.clone();
        let api_root = creds.api_root.clone();
        let username = creds.username.clone();
        self.blocking(move |petalfall| {
            petalfall.update_credential_account(&uuid, |stored| {
                stored.credentials = AccountCredentials::AuthlibInjector(YggdrasilCredentials {
                    api_root,
                    access_token: resp.access_token,
                    client_token: resp.client_token,
                    username,
                });
                if let Some(name) = name {
                    stored.name = name;
                }
                stored.status = AccountStatus::Ok;
                stored.last_verified_at = Some(unix_millis());
            })
        })
        .await?;
        // 新令牌已落盘，后面查档案的那一程打断了也不丢账户。
        drop(rotating);
        self.sync_authlib_profile(&client, account).await
    }

    /// 令牌已校验有效或刚刷新过：从会话服务器取角色名、皮肤与披风写回，记一次验证时刻，令牌原样不动。
    ///
    /// 档案取不到（连不上、服务器出错）只记 warn，角色名、皮肤与披风保持原样，不拿空值盖掉；角色在服务器上
    /// 已不存在（204）时没有皮肤与披风可显示，两样都清空、名字留着。
    async fn sync_authlib_profile(
        &self,
        client: &YggdrasilClient,
        account: &Account,
    ) -> Result<Account> {
        let profile = fetch_authlib_profile(client, &account.uuid).await;
        let uuid = account.uuid.clone();
        self.blocking(move |petalfall| {
            petalfall.update_credential_account(&uuid, |stored| {
                if let Some(profile) = profile {
                    apply_session_profile(stored, profile);
                }
                stored.status = AccountStatus::Ok;
                stored.last_verified_at = Some(unix_millis());
            })
        })
        .await
    }

    /// 启动时令牌校验通过：在后台顺带取一次外置角色档案，写回名字、皮肤与披风，不拖慢启动。校验通过时不再刷新
    /// 令牌，不顺带取的话，登录时没取到档案的账户要等令牌失效、手动刷新或重新登录才换上真皮肤，改过的名字也一样。
    ///
    /// 只改名字、皮肤与披风：状态与验证时刻刚由启动那一程写过，这期间别处的刷新要是判了令牌失效，也不能被这里改回
    /// 正常。三样里有一样变了才发账户变更通知（[`AccountChanges`]），验证时刻那一笔启动那一程已经通知过。取不到档案
    /// 只记 warn、原样不动；同一账户已有一份在跑就不再发（见 [`PROFILE_SYNCS`]）。
    fn sync_authlib_profile_in_background(&self, api_root: &str, uuid: &str) {
        let Some(in_flight) = ProfileSyncInFlight::try_begin(self.gate_key(uuid)) else {
            tracing::info!(uuid, "这个外置账户的档案已在后台同步，不再另发一份");
            return;
        };
        let petalfall = self.clone();
        let client = self.yggdrasil(api_root);
        let uuid = uuid.to_owned();
        tokio::spawn(async move {
            let _in_flight = in_flight;
            let Some(profile) = fetch_authlib_profile(&client, &uuid).await else {
                return;
            };
            let target = uuid.clone();
            let written = petalfall
                .blocking(move |petalfall| {
                    let mut changed = false;
                    petalfall.update_credential_account(&target, |stored| {
                        let shown = |stored: &Account| {
                            (
                                stored.name.clone(),
                                stored.skin.clone(),
                                stored.cape.clone(),
                            )
                        };
                        let before = shown(stored);
                        apply_session_profile(stored, profile);
                        changed = before != shown(stored);
                    })?;
                    Ok(changed)
                })
                .await;
            match written {
                Ok(true) => {
                    tracing::info!(uuid, "后台同步的外置角色档案改了名字、皮肤或披风");
                    petalfall.account_changes.notify(&uuid);
                }
                Ok(false) => {}
                Err(err) => tracing::warn!(
                    uuid,
                    error = %err,
                    causes = %petalfall_base::error_with_causes(&err),
                    "后台同步的外置角色档案没能写回，下次启动时再同步"
                ),
            }
        });
    }

    /// 订阅后台改写账户记录的通知（见 [`AccountChanges`]），收到的是改了的账户 uuid。这个门面与它的快照、克隆共用
    /// 一条通道，订阅之前发出的收不到。
    pub fn subscribe_account_changes(&self) -> tokio::sync::broadcast::Receiver<String> {
        self.account_changes.subscribe()
    }

    /// 把账户落成「需要重新登录」，然后报 [`AuthError::ReloginRequired`]。`rejected` 是这次续期
    /// 拿去用、被服务器拒绝的那份记录。
    ///
    /// 只在库里的凭据仍是被拒的那一份时才落：续期在网络上等回音的这段时间里用户可能已经重新登录，
    /// 库里换成了新凭据，被拒的只是旧的那份，新登录的账户不能跟着被标成失效。
    async fn expire(&self, rejected: &Account) -> Result<Account> {
        let target = rejected.uuid.clone();
        let rejected_credentials = rejected.credentials.clone();
        let (stored, expired) = self
            .blocking(move |petalfall| {
                let mut expired = false;
                let stored = petalfall.update_credential_account(&target, |stored| {
                    if stored.credentials == rejected_credentials {
                        stored.status = AccountStatus::Expired;
                        expired = true;
                    }
                })?;
                Ok((stored, expired))
            })
            .await?;
        if expired {
            tracing::warn!(uuid = %stored.uuid, name = %stored.name, "账户凭据已被服务器判定失效，标记为需要重新登录");
        } else {
            tracing::info!(uuid = %stored.uuid, name = %stored.name, "被拒的是重新登录之前的旧凭据，库里的新凭据不受影响，不标记失效");
        }
        Err(AuthError::ReloginRequired.into())
    }

    // ---- 以下在账户库锁内调用，自身不再加锁 ----

    fn open_offline_accounts(&self) -> Result<OfflineAccountStore> {
        Ok(OfflineAccountStore::load(
            self.data_dir().join(OFFLINE_ACCOUNTS_FILE),
        )?)
    }

    fn find_account_unlocked(&self, uuid: &str) -> Result<Option<Account>> {
        if let Some(account) = self.open_offline_accounts()?.find(uuid) {
            return Ok(Some(account));
        }
        Ok(self
            .credential_accounts()?
            .into_iter()
            .find(|a| a.uuid == uuid))
    }

    fn set_current_unlocked(&self, uuid: &str) -> Result<()> {
        let mut offline = self.open_offline_accounts()?;
        if offline.find(uuid).is_some() {
            return Ok(offline.set_current(uuid)?);
        }
        // 目标是微软/外置账户：先把凭据库那边的选择落定，成功后才清掉离线选中项——
        // 顺序反过来的话，凭据库那步失败就会留下「两个库都没选中」的空当。
        self.credential_set_current(uuid)?;
        Ok(offline.clear_current()?)
    }

    /// 把刚登录成功的账户写进凭据库并落定为当前账户，返回落库后的记录。
    fn store_login(&self, account: Account) -> Result<Account> {
        let _guard = lock_account_db();
        let stored = self.credential_upsert(account)?;
        self.adopt_as_current(&stored)?;
        Ok(stored)
    }

    /// 把账户落定为当前账户。
    ///
    /// 登录本身只往凭据库里 upsert，而当前账户的仲裁是「离线库存着选中项就赢」；不走这一步的话，
    /// 玩家选着某个离线账户时登录微软/外置，登完界面上的当前账户还是那个离线号，进游戏也是离线号。
    fn adopt_as_current(&self, account: &Account) -> Result<()> {
        self.set_current_unlocked(&account.uuid)
    }

    fn update_credential_account(
        &self,
        uuid: &str,
        change: impl FnOnce(&mut Account),
    ) -> Result<Account> {
        let _guard = lock_account_db();
        self.credential_update(uuid, change)
    }
}

#[cfg(all(test, windows))]
impl Petalfall {
    /// 不走登录链，直接把账户写进凭据库并选为当前账户：启动等其它模块的门面级测试据此布置账户现场。
    pub(crate) fn store_account_for_test(&self, account: Account) -> Result<Account> {
        self.store_login(account)
    }
}

/// 从会话服务器取外置角色的档案。取不到（连不上、服务器出错）只记 warn 并为 None，调用方据此让角色名、皮肤与披风
/// 保持原样，不拿空值盖掉；角色在服务器上已不存在（204）时为 `Some(None)`。
async fn fetch_authlib_profile(
    client: &YggdrasilClient,
    uuid: &str,
) -> Option<Option<petalfall_auth::yggdrasil::SessionProfile>> {
    match client.session_profile(uuid).await {
        Ok(profile) => Some(profile),
        Err(err) => {
            tracing::warn!(uuid, error = %err, "取外置角色档案失败，角色名、皮肤与披风保持原样");
            None
        }
    }
}

/// 把取到的档案写进账户：名字（服务器写了才换）、皮肤与披风以它为准；角色已不存在时没有皮肤与披风可显示，
/// 两样都清空、名字留着。
fn apply_session_profile(
    stored: &mut Account,
    profile: Option<petalfall_auth::yggdrasil::SessionProfile>,
) {
    match profile {
        Some(profile) => {
            if let Some(name) = profile.name {
                stored.name = name;
            }
            stored.skin = profile.skin;
            stored.cape = profile.cape;
        }
        None => {
            stored.skin = None;
            stored.cape = None;
        }
    }
}

/// 取外置角色此刻的皮肤与披风，登录收尾用；失败不影响登录，只记 warn，两样都留空让界面回落。角色不存在（204）
/// 时同样都为 None。
async fn profile_textures_or_warn(client: &YggdrasilClient, profile_id: &str) -> ProfileTextures {
    match client.session_profile(profile_id).await {
        Ok(Some(profile)) => ProfileTextures {
            skin: profile.skin,
            cape: profile.cape,
        },
        Ok(None) => ProfileTextures::default(),
        Err(err) => {
            tracing::warn!(profile_id, error = %err, "取外置角色档案失败，界面改画默认皮肤、不画披风");
            ProfileTextures::default()
        }
    }
}

/// 取外置角色的皮肤；失败不影响登录与刷新，只记 warn 让界面回落。
async fn profile_skin_or_warn(client: &YggdrasilClient, profile_id: &str) -> Option<SkinRef> {
    match client.profile_skin(profile_id).await {
        Ok(skin) => skin,
        Err(err) => {
            tracing::warn!(profile_id, error = %err, "取外置角色皮肤失败，界面改画默认皮肤");
            None
        }
    }
}

// ---- 凭据库（微软/外置）一侧的跨平台缝 ----
//
// 凭据加密只有 Windows(DPAPI) 实现。非 Windows 上「读」返回空、「改」报账户不存在——那里确实没有
// 任何凭据账户，这是如实回答而非兜底掩盖；登录则一开始就报不支持，不白跑一趟网络。

#[cfg(windows)]
impl Petalfall {
    fn ensure_credential_store() -> Result<()> {
        Ok(())
    }

    /// 打开凭据库。文件读到了却还原不出来（换了机器或 Windows 用户、文件被改坏）时不报错：原文件改名留存，
    /// 按空库继续，经过记进本进程的留存表。离线账户在另一个库里，不受影响；微软与外置登录账户要重新登录。
    /// 读文件本身失败、改名失败仍然报错。
    fn open_credentials(&self) -> Result<AccountManager<petalfall_auth::DpapiCredentialStore>> {
        let path = self.data_dir().join(CREDENTIALS_FILE);
        let err = match AccountManager::load(petalfall_auth::DpapiCredentialStore::at(&path)) {
            Ok(manager) => return Ok(manager),
            Err(err) if err.is_unreadable_credentials() => err,
            Err(err) => return Err(err.into()),
        };
        let preserved = preserve_unreadable_credentials(&path)?;
        let error = petalfall_base::error_with_causes(&err);
        tracing::error!(
            path = %path.display(),
            preserved = %preserved.display(),
            error = %error,
            "凭据库读不出来，已改名留存，按空凭据库继续；微软与外置登录账户需要重新登录"
        );
        record_credential_recovery(&path, CredentialRecovery { preserved, error });
        Ok(AccountManager::load(
            petalfall_auth::DpapiCredentialStore::at(&path),
        )?)
    }

    fn credential_recoveries_unlocked(&self) -> Result<Vec<CredentialRecovery>> {
        self.open_credentials()?;
        Ok(credential_recoveries_at(
            &self.data_dir().join(CREDENTIALS_FILE),
        ))
    }

    fn credential_accounts(&self) -> Result<Vec<Account>> {
        Ok(self.open_credentials()?.accounts().to_vec())
    }

    fn credential_current(&self) -> Result<Option<Account>> {
        Ok(self.open_credentials()?.current().cloned())
    }

    fn credential_set_current(&self, uuid: &str) -> Result<()> {
        Ok(self.open_credentials()?.set_current(uuid)?)
    }

    fn credential_remove(&self, uuid: &str) -> Result<()> {
        Ok(self.open_credentials()?.remove(uuid)?)
    }

    fn credential_upsert(&self, account: Account) -> Result<Account> {
        Ok(self.open_credentials()?.upsert(account)?)
    }

    fn credential_update(&self, uuid: &str, change: impl FnOnce(&mut Account)) -> Result<Account> {
        Ok(self.open_credentials()?.update(uuid, change)?)
    }
}

#[cfg(not(windows))]
impl Petalfall {
    fn ensure_credential_store() -> Result<()> {
        Err(crate::error::CoreError::PlatformUnsupported)
    }

    fn credential_recoveries_unlocked(&self) -> Result<Vec<CredentialRecovery>> {
        Ok(Vec::new())
    }

    fn credential_accounts(&self) -> Result<Vec<Account>> {
        Ok(Vec::new())
    }

    fn credential_current(&self) -> Result<Option<Account>> {
        Ok(None)
    }

    fn credential_set_current(&self, uuid: &str) -> Result<()> {
        Err(AuthError::AccountNotFound(uuid.to_owned()).into())
    }

    fn credential_remove(&self, uuid: &str) -> Result<()> {
        Err(AuthError::AccountNotFound(uuid.to_owned()).into())
    }

    fn credential_upsert(&self, _account: Account) -> Result<Account> {
        Err(crate::error::CoreError::PlatformUnsupported)
    }

    fn credential_update(&self, uuid: &str, _change: impl FnOnce(&mut Account)) -> Result<Account> {
        Err(AuthError::AccountNotFound(uuid.to_owned()).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::CoreError;
    use petalfall_auth::{AccountType, SkinModel};
    use serde_json::json;
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// 用同一个数据目录重开一个门面，等价于「关掉启动器再打开」。
    fn petalfall_at(data_dir: &std::path::Path) -> Petalfall {
        Petalfall::for_test(
            crate::config::PetalfallConfig {
                msa_client_id: Some("test-client-id".into()),
                ..crate::config::PetalfallConfig::default()
            },
            data_dir.to_path_buf(),
            data_dir.to_path_buf(),
        )
    }

    fn msa_endpoints(server: &MockServer) -> petalfall_auth::MsaEndpoints {
        petalfall_auth::MsaEndpoints {
            oauth_base: server.uri(),
            xbl_authenticate: format!("{}/xbl", server.uri()),
            xsts_authorize: format!("{}/xsts", server.uri()),
            minecraft_base: server.uri(),
        }
    }

    const MS_UUID: &str = "0123456789abcdef0123456789abcdef";

    /// 挂上设备码、令牌、XBL、XSTS、Minecraft 登录与档案的全链 mock。
    async fn mount_full_login(server: &MockServer, refresh_status: u16) {
        Mock::given(method("POST"))
            .and(path("/devicecode"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "device_code": "DEV", "user_code": "WXYZ-9999",
                "verification_uri": "https://microsoft.com/link",
                "expires_in": 900, "interval": 1, "message": "输入 WXYZ-9999"
            })))
            .mount(server)
            .await;
        let token = if refresh_status == 200 {
            ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT", "refresh_token": "rotated-refresh", "expires_in": 3600
            }))
        } else {
            ResponseTemplate::new(refresh_status).set_body_json(json!({
                "error": "invalid_grant", "error_description": "refresh token 已失效"
            }))
        };
        Mock::given(method("POST"))
            .and(path("/token"))
            .respond_with(token)
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/xbl"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "Token": "xbl", "DisplayClaims": { "xui": [ { "uhs": "theuhs" } ] }
            })))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/xsts"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "Token": "xsts", "DisplayClaims": { "xui": [ { "uhs": "theuhs", "xid": "2535" } ] }
            })))
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/authentication/login_with_xbox"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "MC-TOKEN", "expires_in": 86400
            })))
            .mount(server)
            .await;
        Mock::given(method("GET"))
            .and(path("/minecraft/profile"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "id": MS_UUID, "name": "PetalPlayer",
                "skins": [ { "id": "s", "state": "ACTIVE",
                    "url": "http://textures.minecraft.net/texture/abc", "variant": "SLIM" } ]
            })))
            .mount(server)
            .await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn microsoft_login_network_part_builds_a_verified_account() {
        let server = MockServer::start().await;
        mount_full_login(&server, 200).await;
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));

        let mut shown = None;
        let before = unix_millis();
        let account = perform_microsoft_login(&petalfall.microsoft_auth().unwrap(), |dc| {
            shown = Some(dc.user_code.clone());
        })
        .await
        .unwrap();

        assert_eq!(shown.as_deref(), Some("WXYZ-9999"));
        assert_eq!(account.uuid, MS_UUID);
        assert_eq!(account.name, "PetalPlayer");
        assert_eq!(account.status, AccountStatus::Ok);
        assert!(account.last_verified_at.unwrap() >= before);
        assert_eq!(account.xuid.as_deref(), Some("2535"));
        assert_eq!(account.skin.as_ref().unwrap().model, SkinModel::Slim);
        match &account.credentials {
            AccountCredentials::Microsoft(c) => {
                assert_eq!(c.refresh_token, "rotated-refresh");
                assert_eq!(c.minecraft_token.as_deref(), Some("MC-TOKEN"));
            }
            other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
        }
        // 网络部分不碰账户库。
        assert!(!tmp.path().join(CREDENTIALS_FILE).exists());
    }

    #[test]
    fn offline_account_creation_validates_and_yields_stable_uuid() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());

        // 合法用户名 -> 稳定离线 UUID（与原版一致）。
        let account = petalfall.create_offline_account("Steve", None).unwrap();
        assert_eq!(account.uuid, "5627dd98e6be3c21b8a8e92344183641");
        assert_eq!(account.account_type, AccountType::Offline);
        // 即用即弃：不落库。
        assert!(!tmp.path().join(OFFLINE_ACCOUNTS_FILE).exists());

        // 含非标准字符 -> 通过但发出告警事件。
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let _ = petalfall
            .create_offline_account("玩家一", Some(&tx))
            .unwrap();
        drop(tx);
        let mut warned = false;
        while let Ok(ev) = rx.try_recv() {
            if matches!(ev, CoreEvent::Warning(_)) {
                warned = true;
            }
        }
        assert!(warned, "非标准字符用户名应发出告警事件");

        // 非法用户名（空）冒泡。
        assert!(matches!(
            petalfall.create_offline_account("", None),
            Err(CoreError::Auth(_))
        ));
    }

    #[test]
    fn added_offline_accounts_survive_restart_with_selection() {
        let tmp = tempfile::tempdir().unwrap();
        {
            let petalfall = petalfall_at(tmp.path());
            petalfall.add_offline_account("Steve", None).unwrap();
            petalfall.add_offline_account("Alex", None).unwrap();
        }

        // 换一个门面实例重新读盘：账户与当前选中都必须还在（删掉 add 的落盘此断言即挂）。
        let restarted = petalfall_at(tmp.path());
        let names: Vec<_> = restarted
            .accounts()
            .unwrap()
            .into_iter()
            .map(|a| a.name)
            .collect();
        assert_eq!(names, ["Steve", "Alex"]);
        assert_eq!(restarted.current_account().unwrap().unwrap().name, "Alex");
        assert!(tmp.path().join(OFFLINE_ACCOUNTS_FILE).is_file());
    }

    #[test]
    fn switching_and_removing_offline_accounts_moves_the_selection() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());
        let steve = petalfall.add_offline_account("Steve", None).unwrap();
        let alex = petalfall.add_offline_account("Alex", None).unwrap();

        petalfall.set_current_account(&steve.uuid).unwrap();
        assert_eq!(
            petalfall_at(tmp.path())
                .current_account()
                .unwrap()
                .unwrap()
                .uuid,
            steve.uuid
        );

        // 删掉当前选中项 -> 回落到剩下的第一个，且这一回落也要落盘。
        petalfall.remove_account(&steve.uuid).unwrap();
        let restarted = petalfall_at(tmp.path());
        assert_eq!(
            restarted.current_account().unwrap().unwrap().uuid,
            alex.uuid
        );
        assert!(restarted.find_account(&steve.uuid).unwrap().is_none());

        // 删光之后不再有当前账户。
        restarted.remove_account(&alex.uuid).unwrap();
        assert!(restarted.current_account().unwrap().is_none());
        assert!(restarted.accounts().unwrap().is_empty());
    }

    #[test]
    fn add_offline_account_validates_like_the_ephemeral_path() {
        let tmp = tempfile::tempdir().unwrap();
        let petalfall = petalfall_at(tmp.path());

        // 非法用户名冒泡，且一个字节都不落盘。
        assert!(matches!(
            petalfall.add_offline_account("bad\"name", None),
            Err(CoreError::Auth(AuthError::InvalidUsername(_)))
        ));
        assert!(!tmp.path().join(OFFLINE_ACCOUNTS_FILE).exists());

        // 含非标准字符：保存成功，同时经事件通道发出告警。
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let saved = petalfall.add_offline_account("玩家一", Some(&tx)).unwrap();
        drop(tx);
        assert_eq!(saved.name, "玩家一");
        assert!(matches!(rx.try_recv(), Ok(CoreEvent::Warning(_))));
        let found = petalfall_at(tmp.path())
            .find_account(&saved.uuid)
            .unwrap()
            .expect("已保存的离线账户应能按 uuid 查到");
        assert_eq!(found.added_at, saved.added_at);
    }

    #[test]
    fn client_id_comes_from_config_then_the_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        let unset = crate::config::PetalfallConfig {
            msa_client_id: None,
            ..crate::config::PetalfallConfig::default()
        };
        let bare = Petalfall::for_test(unset, tmp.path().to_path_buf(), tmp.path().to_path_buf());
        assert!(
            matches!(
                bare.msa_client_id(),
                Err(CoreError::Auth(AuthError::MsaClientIdMissing))
            ),
            "配置与兜底都没有时必须报缺失"
        );
        assert!(!bare.microsoft_login_available());

        let fallback_only = bare.with_msa_fallback_client_id("fallback-id");
        assert_eq!(fallback_only.msa_client_id().unwrap(), "fallback-id");
        assert!(fallback_only.microsoft_login_available());

        let both = petalfall_at(tmp.path()).with_msa_fallback_client_id("fallback-id");
        assert_eq!(both.msa_client_id().unwrap(), "test-client-id");

        // 兜底里环境变量排在内嵌值前面；空白的一层视同没给，取到的值去掉首尾空白再用
        assert_eq!(
            first_client_id([Some("runtime-id"), Some("build-id")]).as_deref(),
            Some("runtime-id")
        );
        assert_eq!(
            first_client_id([
                Some("  "),
                Some(""),
                Some(
                    " build-id
"
                )
            ])
            .as_deref(),
            Some("build-id")
        );
        assert_eq!(first_client_id([None, Some(" ")]), None);
    }

    #[test]
    fn pending_selection_debug_output_never_contains_tokens() {
        let pending = AuthlibPending {
            server: AuthServerInfo {
                api_root: "https://ls/api/yggdrasil/".into(),
                server_name: "LittleSkin".into(),
                host: "ls".into(),
            },
            access_token: "SECRET-ACCESS".into(),
            client_token: "SECRET-CLIENT".into(),
            profiles: vec![],
            username: "user@example.com".into(),
        };
        let text = format!("{pending:?}");
        assert!(text.contains("LittleSkin"));
        assert!(!text.contains("SECRET"));
    }

    /// 提前续期的判定：令牌在「此刻 + 提前量 + 60 秒余量」及以前到期才续，正好压线的也续；没有令牌、没有
    /// 到期时刻的同样要续；已判定要重新登录的微软账户、外置与离线账户都不续。
    #[test]
    fn renew_ahead_boundary_is_the_window_plus_the_token_skew() {
        const NOW: u64 = 1_800_000_000;
        let microsoft = |token: Option<&str>, expires_at: Option<u64>| {
            Account::new(
                MS_UUID,
                "Hero",
                AccountCredentials::Microsoft(MicrosoftCredentials {
                    refresh_token: "r".into(),
                    minecraft_token: token.map(Into::into),
                    minecraft_expires_at: expires_at,
                }),
            )
        };
        let edge = NOW + RENEW_AHEAD_WITHIN.as_secs() + 60;
        let expiring = |account: &Account| microsoft_expiring_at(account, NOW, RENEW_AHEAD_WITHIN);
        assert!(expiring(&microsoft(Some("mc"), Some(edge - 1))));
        assert!(expiring(&microsoft(Some("mc"), Some(edge))), "正好压线也续");
        assert!(
            !expiring(&microsoft(Some("mc"), Some(edge + 1))),
            "多一秒就不续"
        );
        assert!(
            expiring(&microsoft(None, Some(edge + 3600))),
            "没有令牌要续"
        );
        assert!(expiring(&microsoft(Some("mc"), None)), "没有到期时刻要续");
        let mut relogin = microsoft(Some("mc"), Some(1));
        relogin.status = AccountStatus::Expired;
        assert!(!expiring(&relogin));
        let authlib = Account::new(
            MS_UUID,
            "Hero",
            AccountCredentials::AuthlibInjector(YggdrasilCredentials {
                api_root: "https://skin.example/api/yggdrasil/".into(),
                access_token: "a".into(),
                client_token: "c".into(),
                username: None,
            }),
        );
        assert!(!expiring(&authlib));
        assert!(!expiring(&offline_account("Steve").unwrap()));
    }

    // ---- 以下涉及凭据库（DPAPI），只在 Windows 上跑 ----

    #[cfg(windows)]
    mod credential {
        use super::*;

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn microsoft_login_without_client_id_fails_before_any_request() {
            let server = MockServer::start().await;
            let tmp = tempfile::tempdir().unwrap();
            let config = crate::config::PetalfallConfig {
                msa_client_id: None,
                ..crate::config::PetalfallConfig::default()
            };
            let petalfall =
                Petalfall::for_test(config, tmp.path().to_path_buf(), tmp.path().to_path_buf())
                    .with_msa_endpoints(msa_endpoints(&server));

            let mut shown = false;
            let err = petalfall
                .microsoft_login(|_| shown = true)
                .await
                .expect_err("没有 client_id 时登录必须失败");

            assert!(
                matches!(err, CoreError::Auth(AuthError::MsaClientIdMissing)),
                "得到 {err:?}"
            );
            assert!(!shown, "不该拿到设备码");
            let requests = server.received_requests().await.unwrap();
            assert!(requests.is_empty(), "不该发出请求：{requests:?}");
            assert!(petalfall.accounts().unwrap().is_empty());
        }

        /// 外置服务器：根地址给元数据，认证与刷新按参数返回。
        async fn mount_yggdrasil(server: &MockServer, authenticate: serde_json::Value) {
            Mock::given(method("GET"))
                .and(path("/"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "meta": { "serverName": "Petal Skin" },
                    "skinDomains": ["127.0.0.1"]
                })))
                .mount(server)
                .await;
            Mock::given(method("POST"))
                .and(path("/authserver/authenticate"))
                .respond_with(ResponseTemplate::new(200).set_body_json(authenticate))
                .mount(server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!(
                    "/sessionserver/session/minecraft/profile/{HERO}"
                )))
                .respond_with(ResponseTemplate::new(204))
                .mount(server)
                .await;
        }

        const HERO: &str = "1111111111111111aaaaaaaaaaaaaaaa";
        const ALT: &str = "2222222222222222bbbbbbbbbbbbbbbb";
        const STILL_VALID: &str = "3333333333333333cccccccccccccccc";
        const PROFILE_DOWN: &str = "4444444444444444dddddddddddddddd";
        const ABANDONED_LAUNCH: &str = "5555555555555555eeeeeeeeeeeeeeee";
        const CANCELLED_REFRESH: &str = "6666666666666666ffffffffffffffff";
        const ROTATED_PROFILE_DOWN: &str = "7777777777777777aaaaaaaaaaaaaaaa";
        const SHARED_UUID: &str = "8888888888888888bbbbbbbbbbbbbbbb";

        fn logged_in(outcome: AuthlibLogin) -> Account {
            match outcome {
                AuthlibLogin::LoggedIn(account) => account,
                AuthlibLogin::SelectProfile(p) => panic!("期望直接登录，得到待选 {p:?}"),
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn microsoft_login_persists_and_takes_over_from_offline_selection() {
            let server = MockServer::start().await;
            mount_full_login(&server, 200).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            let offline = petalfall.add_offline_account("Steve", None).unwrap();

            let account = petalfall.microsoft_login(|_| {}).await.unwrap();
            assert_eq!(account.uuid, MS_UUID);

            // 重开门面读盘：当前账户已换成刚登录的微软账户，离线号还在但不再被选中。
            // 把 store_login 里的 adopt_as_current 删掉，当前账户仍是 Steve，本断言即挂。
            let restarted = petalfall_at(tmp.path());
            let current = restarted.current_account().unwrap().unwrap();
            assert_eq!(current.uuid, MS_UUID);
            assert_eq!(current.account_type, AccountType::Microsoft);
            assert_eq!(current.skin.unwrap().model, SkinModel::Slim);
            let all: Vec<_> = restarted
                .accounts()
                .unwrap()
                .into_iter()
                .map(|a| a.uuid)
                .collect();
            assert_eq!(all, [MS_UUID.to_owned(), offline.uuid.clone()]);

            // 反向再切回离线号仍然成立。
            restarted.set_current_account(&offline.uuid).unwrap();
            assert_eq!(
                petalfall_at(tmp.path())
                    .current_account()
                    .unwrap()
                    .unwrap()
                    .uuid,
                offline.uuid
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn relogin_overwrites_record_but_keeps_added_at_and_clears_expired() {
            let server = MockServer::start().await;
            mount_full_login(&server, 200).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));

            let first = petalfall.microsoft_login(|_| {}).await.unwrap();
            petalfall
                .open_credentials()
                .unwrap()
                .update(MS_UUID, |a| {
                    a.added_at = 1_000;
                    a.status = AccountStatus::Expired;
                })
                .unwrap();

            let again = petalfall.microsoft_login(|_| {}).await.unwrap();
            assert_eq!(again.added_at, 1_000, "重新登录不该刷新加入时刻");
            assert_eq!(again.status, AccountStatus::Ok);
            assert!(again.last_verified_at.unwrap() >= first.last_verified_at.unwrap());
            assert_eq!(
                petalfall.accounts().unwrap().len(),
                1,
                "同 uuid 覆盖而不是新增"
            );
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn cancelled_microsoft_login_writes_nothing() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/devicecode"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "device_code": "DEV", "user_code": "WXYZ-9999",
                    "verification_uri": "https://microsoft.com/link",
                    "expires_in": 900, "interval": 1
                })))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/token"))
                .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                    "error": "authorization_pending", "error_description": "waiting"
                })))
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let token = crate::CancellationToken::new();
            let petalfall = petalfall_at(tmp.path())
                .with_msa_endpoints(msa_endpoints(&server))
                .with_cancel(token.clone());

            let trigger = token.clone();
            let err = petalfall
                .microsoft_login(move |_| trigger.cancel())
                .await
                .unwrap_err();
            assert!(err.is_cancelled(), "得到 {err:?}");
            assert!(!tmp.path().join(CREDENTIALS_FILE).exists());
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn refresh_that_requires_relogin_persists_expired() {
            let server = MockServer::start().await;
            mount_full_login(&server, 400).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            let mut stale = Account::new(
                MS_UUID,
                "PetalPlayer",
                AccountCredentials::Microsoft(MicrosoftCredentials {
                    refresh_token: "dead-refresh".into(),
                    minecraft_token: Some("OLD".into()),
                    minecraft_expires_at: Some(1),
                }),
            );
            stale.last_verified_at = Some(7);
            petalfall.store_login(stale.clone()).unwrap();

            // 启动路径：令牌过期 -> 续期 -> invalid_grant -> 需重登。
            let err = petalfall.ensure_account_fresh(&stale).await.unwrap_err();
            assert!(matches!(err, CoreError::Auth(AuthError::ReloginRequired)));
            // 状态已落盘；删掉 expire 里的写库，本断言即挂。
            let stored = petalfall_at(tmp.path())
                .find_account(MS_UUID)
                .unwrap()
                .unwrap();
            assert_eq!(stored.status, AccountStatus::Expired);
            assert_eq!(stored.last_verified_at, Some(7), "失败的续期不算一次验证");

            // 手动刷新同样落成失效。
            let err = petalfall.refresh_account(MS_UUID).await.unwrap_err();
            assert!(matches!(err, CoreError::Auth(AuthError::ReloginRequired)));
        }

        /// 把响应扣在 mock 里，请求一到先报到，等用例放行才答。
        ///
        /// 用它按事件排先后，不靠响应延迟凑窗口：机器满载时用例走到下一步可能比延迟还久，响应抢先回来，
        /// 要造的局面就没了。扣着的时候这台 mock 的服务线程停在这里，`received_requests` 也拿不到锁，
        /// 所以到没到看 [`ReplyGate::arrived`]。
        struct HeldReply {
            reply: ResponseTemplate,
            arrived: tokio::sync::mpsc::UnboundedSender<()>,
            release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
        }

        impl wiremock::Respond for HeldReply {
            fn respond(&self, _request: &wiremock::Request) -> ResponseTemplate {
                // 两处出错都只说明用例已经失败退出、闸被丢掉了，这时放开服务线程，mock 才收得了尾。
                let _ = self.arrived.send(());
                let _ = self.release.lock().unwrap().recv();
                self.reply.clone()
            }
        }

        /// 用例手里的那一头。声明在 `MockServer` 之后：用例中途失败时它先丢，服务线程先放开。
        struct ReplyGate {
            arrived: tokio::sync::mpsc::UnboundedReceiver<()>,
            release: std::sync::mpsc::Sender<()>,
        }

        impl ReplyGate {
            /// 等到被扣的请求到达，超时即失败。
            async fn arrived(&mut self) {
                tokio::time::timeout(Duration::from_secs(15), self.arrived.recv())
                    .await
                    .expect("15 秒内没等到要扣下的请求")
                    .expect("应答器不会先于用例消失");
            }

            /// 放一个响应回去。
            fn release(&self) {
                self.release.send(()).expect("应答器不会先于用例消失");
            }
        }

        fn hold(reply: ResponseTemplate) -> (HeldReply, ReplyGate) {
            let (arrived_tx, arrived_rx) = tokio::sync::mpsc::unbounded_channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            (
                HeldReply {
                    reply,
                    arrived: arrived_tx,
                    release: std::sync::Mutex::new(release_rx),
                },
                ReplyGate {
                    arrived: arrived_rx,
                    release: release_tx,
                },
            )
        }

        /// 续期在网络上等回音的时候用户重新登录了同一个账户：旧 refresh token 随后被判失效，
        /// 但库里已换成新登录的凭据，新账户不能跟着被标成需要重新登录。
        /// 把 expire 里「凭据仍是被拒的那份」这一判断去掉，本用例即挂。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn rejection_of_old_credentials_does_not_expire_a_fresh_relogin() {
            let server = MockServer::start().await;
            let (reply, mut gate) = hold(ResponseTemplate::new(400).set_body_json(json!({
                "error": "invalid_grant", "error_description": "refresh token 已失效"
            })));
            Mock::given(method("POST"))
                .and(path("/token"))
                .respond_with(reply)
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            let ms_account = |refresh: &str, expires_at: u64| {
                Account::new(
                    MS_UUID,
                    "PetalPlayer",
                    AccountCredentials::Microsoft(MicrosoftCredentials {
                        refresh_token: refresh.into(),
                        minecraft_token: Some("MC".into()),
                        minecraft_expires_at: Some(expires_at),
                    }),
                )
            };
            let stale = petalfall
                .store_login(ms_account("dead-refresh", 1))
                .unwrap();

            // 等续期请求真正到了令牌端点（库里的旧凭据已经读出）才重新登录。按固定时延排先后的话，
            // 机器满载时读库会晚于重新登录，续期直接拿到新凭据、根本不发请求。新登录落盘之后才放令牌端点
            // 回话，拒绝一定落在新凭据之后。
            let relogin = async {
                gate.arrived().await;
                let petalfall = petalfall.clone();
                let fresh = ms_account("new-refresh", u64::MAX);
                let stored = tokio::task::spawn_blocking(move || petalfall.store_login(fresh))
                    .await
                    .unwrap()
                    .unwrap();
                gate.release();
                stored
            };
            let (refreshed, _) = tokio::join!(petalfall.ensure_account_fresh(&stale), relogin);
            let err = refreshed.unwrap_err();
            assert!(matches!(err, CoreError::Auth(AuthError::ReloginRequired)));

            let stored = petalfall_at(tmp.path())
                .find_account(MS_UUID)
                .unwrap()
                .unwrap();
            assert_eq!(stored.status, AccountStatus::Ok, "新登录的账户被标成了失效");
            match &stored.credentials {
                AccountCredentials::Microsoft(c) => assert_eq!(c.refresh_token, "new-refresh"),
                other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn expired_microsoft_token_is_refreshed_and_written_back() {
            let server = MockServer::start().await;
            mount_full_login(&server, 200).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            let stale = Account::new(
                MS_UUID,
                "OldName",
                AccountCredentials::Microsoft(MicrosoftCredentials {
                    refresh_token: "old-refresh".into(),
                    minecraft_token: Some("OLD-MC".into()),
                    minecraft_expires_at: Some(1),
                }),
            );
            let stored = petalfall.store_login(stale.clone()).unwrap();

            let fresh = petalfall.ensure_account_fresh(&stored).await.unwrap();
            assert_eq!(fresh.name, "PetalPlayer");
            assert_eq!(fresh.added_at, stored.added_at);
            match &petalfall_at(tmp.path())
                .find_account(MS_UUID)
                .unwrap()
                .unwrap()
                .credentials
            {
                AccountCredentials::Microsoft(c) => {
                    assert_eq!(c.refresh_token, "rotated-refresh");
                    assert_eq!(c.minecraft_token.as_deref(), Some("MC-TOKEN"));
                }
                other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
            }

            // 令牌仍有效时不联网：把令牌端点改成拒绝也照样原样返回。
            server.reset().await;
            let valid = petalfall.ensure_account_fresh(&fresh).await.unwrap();
            assert_eq!(valid, fresh);
            assert!(server.received_requests().await.unwrap().is_empty());
        }

        fn microsoft_expiring_in(secs: u64) -> Account {
            Account::new(
                MS_UUID,
                "OldName",
                AccountCredentials::Microsoft(MicrosoftCredentials {
                    refresh_token: "old-refresh".into(),
                    minecraft_token: Some("OLD-MC".into()),
                    minecraft_expires_at: Some(unix_millis() / 1000 + secs),
                }),
            )
        }

        /// 判定边界（提前量加 60 秒余量）往里 5 秒：照样提前续，用例跑得再慢也只会更往里。往外的见下一个用例，
        /// 留 5 分钟：存进去到检查之间墙钟走过的时间都在吃这段余量，留少了机器一忙就跨进提前量。
        const JUST_INSIDE: u64 = RENEW_AHEAD_WITHIN.as_secs() + 60 - 5;
        const JUST_OUTSIDE: u64 = RENEW_AHEAD_WITHIN.as_secs() + 60 + 300;

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn current_microsoft_token_about_to_expire_is_renewed_ahead_once() {
            let server = MockServer::start().await;
            mount_full_login(&server, 200).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            // 启动时还能照用，但已在提前量之内。
            let stored = petalfall
                .store_login(microsoft_expiring_in(JUST_INSIDE))
                .unwrap();

            let AheadOutcome::Renewed(renewed) = petalfall.renew_current_ahead().await.unwrap()
            else {
                panic!("提前量之内到期的令牌应提前续期");
            };
            assert_eq!(renewed.name, "PetalPlayer");
            assert_eq!(renewed.added_at, stored.added_at);
            let reopened = petalfall_at(tmp.path())
                .find_account(MS_UUID)
                .unwrap()
                .unwrap();
            match &reopened.credentials {
                AccountCredentials::Microsoft(c) => {
                    assert_eq!(c.refresh_token, "rotated-refresh");
                    assert_eq!(c.minecraft_token.as_deref(), Some("MC-TOKEN"));
                    assert!(c.minecraft_token_valid_at(
                        unix_millis() / 1000 + RENEW_AHEAD_WITHIN.as_secs()
                    ));
                }
                other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
            }

            // 续过之后一天内都不在提前量里：再查一次不联网。
            server.reset().await;
            assert_eq!(
                petalfall.renew_current_ahead().await.unwrap(),
                AheadOutcome::NotNeeded
            );
            assert!(server.received_requests().await.unwrap().is_empty());
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn renew_ahead_skips_tokens_with_time_to_spare_relogin_and_offline_accounts() {
            let server = MockServer::start().await;
            mount_full_login(&server, 200).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));

            // 刚出提前量：不续。
            petalfall
                .store_login(microsoft_expiring_in(JUST_OUTSIDE))
                .unwrap();
            assert_eq!(
                petalfall.renew_current_ahead().await.unwrap(),
                AheadOutcome::NotNeeded
            );

            // 令牌早已过期，但账户已判定要重新登录：续了只会再被拒一次。
            petalfall.store_login(microsoft_expiring_in(0)).unwrap();
            petalfall
                .update_credential_account(MS_UUID, |stored| {
                    stored.status = AccountStatus::Expired;
                })
                .unwrap();
            assert_eq!(
                petalfall.renew_current_ahead().await.unwrap(),
                AheadOutcome::NotNeeded
            );

            // 当前账户是离线账户：没有可续的令牌。
            petalfall.add_offline_account("Steve", None).unwrap();
            assert_eq!(
                petalfall.renew_current_ahead().await.unwrap(),
                AheadOutcome::NotNeeded
            );

            assert!(server.received_requests().await.unwrap().is_empty());
        }

        /// 令牌端点慢一拍地回 `token`，好让别的续期在它拿着闸时排进来。比全链 mock 里的令牌端点优先。
        async fn mount_slow_token(server: &MockServer, token: ResponseTemplate, delay: Duration) {
            Mock::given(method("POST"))
                .and(path("/token"))
                .respond_with(token.set_delay(delay))
                .with_priority(1)
                .mount(server)
                .await;
        }

        fn rotated_token() -> ResponseTemplate {
            ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT", "refresh_token": "rotated-refresh", "expires_in": 3600
            }))
        }

        fn token_outage() -> ResponseTemplate {
            ResponseTemplate::new(503).set_body_string("Service Unavailable")
        }

        /// 后台提前续期在跑，启动排进来：拿到闸后重读库，用后台刚续出的令牌，令牌端点只被打了一次。
        /// 删掉闸或闸内重读，启动会再走一遍令牌链，本用例即挂。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn launch_queued_behind_a_background_renewal_uses_its_token() {
            let server = MockServer::start().await;
            mount_slow_token(&server, rotated_token(), Duration::from_millis(300)).await;
            mount_full_login(&server, 200).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            let stale = petalfall.store_login(microsoft_expiring_in(0)).unwrap();

            let background = petalfall.clone();
            let ahead = tokio::spawn(async move { background.renew_current_ahead().await });
            until_requested(&server, "/token").await;
            let (fresh, timing) = petalfall.ensure_account_fresh_timed(&stale).await;

            let fresh = fresh.unwrap();
            assert!(matches!(
                ahead.await.unwrap().unwrap(),
                AheadOutcome::Renewed(_)
            ));
            assert_eq!(token_requests(&server).await.len(), 1);
            match &fresh.credentials {
                AccountCredentials::Microsoft(c) => {
                    assert_eq!(c.minecraft_token.as_deref(), Some("MC-TOKEN"));
                }
                other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
            }
            assert!(timing.queued > Duration::ZERO, "{timing:?}");
            assert_eq!(timing.online, None, "启动自己没联网：{timing:?}");
            assert!(!timing.reused_failure);
        }

        /// 后台提前续期因服务故障失败时，排在它后面的启动沿用这次失败，不再从头重试一轮。更早留下的失败
        /// 不作数：那时启动还没来，启动照常自己续。删掉沿用，第一段的令牌请求会翻倍；删掉「只认排队之后的
        /// 失败」，第二段的启动会不联网就报错。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn launch_reuses_only_the_background_failure_it_was_queued_behind() {
            let attempts = petalfall_base::retry::RetryPolicy::default().max_attempts as usize;
            let server = MockServer::start().await;
            mount_slow_token(&server, token_outage(), Duration::from_millis(100)).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            let stale = petalfall.store_login(microsoft_expiring_in(0)).unwrap();

            let background = petalfall.clone();
            let ahead = tokio::spawn(async move { background.renew_current_ahead().await });
            until_requested(&server, "/token").await;
            let (verified, timing) = petalfall.ensure_account_fresh_timed(&stale).await;
            assert!(
                matches!(
                    verified,
                    Err(CoreError::Auth(AuthError::ServiceUnavailable {
                        status: 503,
                        ..
                    }))
                ),
                "{verified:?}"
            );
            assert_eq!(ahead.await.unwrap().unwrap(), AheadOutcome::Unreachable);
            assert_eq!(token_requests(&server).await.len(), attempts);
            assert!(timing.reused_failure, "{timing:?}");
            assert_eq!(timing.online, None);
            assert!(timing.queued > Duration::ZERO, "{timing:?}");

            // 后台先失败、启动后来：不沿用，自己重试一轮。
            assert_eq!(
                petalfall.renew_current_ahead().await.unwrap(),
                AheadOutcome::Unreachable
            );
            let (verified, timing) = petalfall.ensure_account_fresh_timed(&stale).await;
            assert!(verified.is_err());
            assert_eq!(token_requests(&server).await.len(), 3 * attempts);
            assert!(!timing.reused_failure, "{timing:?}");
            assert!(timing.online.is_some(), "{timing:?}");
            assert_eq!(timing.queued, Duration::ZERO);
            // 失败不碰账户库：还是原来那份凭据，状态正常。
            assert_eq!(petalfall.find_account(MS_UUID).unwrap(), Some(stale));
        }

        /// 排在后台续期后面的启动被取消了：它留在闸前的那次续期拿到闸也不开始，更不取走后台的失败结论，
        /// 结论留给后面还在等的启动。删掉排队之后「调用方还在不在」的检查，被取消的那次会取走结论，
        /// 后一个启动只能自己再重试一轮，令牌请求翻倍。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn cancelled_launch_leaves_the_background_failure_to_the_next_one() {
            let attempts = petalfall_base::retry::RetryPolicy::default().max_attempts as usize;
            let server = MockServer::start().await;
            mount_slow_token(&server, token_outage(), Duration::from_millis(100)).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            let stale = petalfall.store_login(microsoft_expiring_in(0)).unwrap();

            let background = petalfall.clone();
            let ahead = tokio::spawn(async move { background.renew_current_ahead().await });
            until_requested(&server, "/token").await;
            let token = crate::CancellationToken::new();
            let leaving = {
                let snapshot = petalfall.clone().with_cancel(token.clone());
                let stale = stale.clone();
                tokio::spawn(async move { snapshot.ensure_account_fresh_timed(&stale).await })
            };
            // 让它的续期先排进闸，再取消；后台这一轮带退避要跑好几秒，排完队它还没完。
            tokio::time::sleep(Duration::from_millis(100)).await;
            token.cancel();
            let (left, _) = leaving.await.unwrap();
            assert!(
                left.as_ref().is_err_and(CoreError::is_cancelled),
                "{left:?}"
            );

            let (verified, timing) = petalfall.ensure_account_fresh_timed(&stale).await;
            assert!(
                matches!(
                    verified,
                    Err(CoreError::Auth(AuthError::ServiceUnavailable {
                        status: 503,
                        ..
                    }))
                ),
                "{verified:?}"
            );
            assert!(timing.reused_failure, "{timing:?}");
            assert_eq!(timing.online, None);
            assert_eq!(ahead.await.unwrap().unwrap(), AheadOutcome::Unreachable);
            assert_eq!(token_requests(&server).await.len(), attempts);
        }

        /// 后台续期连不上令牌端点（[`AuthError::Http`]）时，排在后面的启动同样沿用：网络这会儿断着，
        /// 启动再连一轮也是一样。把 Http 从沿用的范围里拿掉，启动会自己再重试一轮，连接数翻倍。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn launch_reuses_a_background_connection_failure() {
            let attempts = petalfall_base::retry::RetryPolicy::default().max_attempts as usize;
            // 收下连接就断开，每次令牌请求都连不上。
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let first = Arc::new(tokio::sync::Notify::new());
            {
                let (accepted, first) = (accepted.clone(), first.clone());
                std::thread::spawn(move || {
                    for stream in listener.incoming() {
                        // 先计数再断开：断开之后客户端立刻报错，计数落在后面的话，最后一次可能还没记上。
                        accepted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        drop(stream.unwrap());
                        first.notify_one();
                    }
                });
            }
            let tmp = tempfile::tempdir().unwrap();
            let petalfall =
                petalfall_at(tmp.path()).with_msa_endpoints(petalfall_auth::MsaEndpoints {
                    oauth_base: base.clone(),
                    xbl_authenticate: format!("{base}/xbl"),
                    xsts_authorize: format!("{base}/xsts"),
                    minecraft_base: base,
                });
            let stale = petalfall.store_login(microsoft_expiring_in(0)).unwrap();

            let background = petalfall.clone();
            let ahead = tokio::spawn(async move { background.renew_current_ahead().await });
            first.notified().await;
            let (verified, timing) = petalfall.ensure_account_fresh_timed(&stale).await;
            assert!(
                matches!(verified, Err(CoreError::Auth(AuthError::Http { .. }))),
                "{verified:?}"
            );
            assert!(timing.reused_failure, "{timing:?}");
            assert_eq!(timing.online, None);
            assert_eq!(ahead.await.unwrap().unwrap(), AheadOutcome::Unreachable);
            assert_eq!(accepted.load(std::sync::atomic::Ordering::SeqCst), attempts);
        }

        /// 外置服务器：校验判失效，刷新给出新令牌（扣 `refresh_delay`），档案接口扣 `profile_delay`。交回以旧令牌
        /// 存进库的账户。
        async fn authlib_needing_refresh(
            server: &MockServer,
            petalfall: &Petalfall,
            refresh_delay: Duration,
            profile_delay: Duration,
        ) -> Account {
            Mock::given(method("GET"))
                .and(path("/"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "meta": { "serverName": "Petal Skin" }, "skinDomains": ["127.0.0.1"]
                })))
                .mount(server)
                .await;
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .respond_with(token_invalid())
                .mount(server)
                .await;
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({
                            "accessToken": "rotated", "clientToken": "cli",
                            "selectedProfile": { "id": HERO, "name": "Hero" }
                        }))
                        .set_delay(refresh_delay),
                )
                .mount(server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!(
                    "/sessionserver/session/minecraft/profile/{HERO}"
                )))
                .respond_with(ResponseTemplate::new(204).set_delay(profile_delay))
                .mount(server)
                .await;
            let info = AuthServerInfo {
                api_root: format!("{}/", server.uri()),
                server_name: "Petal Skin".into(),
                host: "127.0.0.1".into(),
            };
            petalfall
                .store_login(authlib_account(
                    &info,
                    "hero@example.com",
                    "stale".into(),
                    "cli".into(),
                    GameProfile {
                        id: HERO.into(),
                        name: "Hero".into(),
                    },
                    None,
                ))
                .unwrap()
        }

        /// 外置服务器的校验判令牌失效时的回答。
        fn token_invalid() -> ResponseTemplate {
            ResponseTemplate::new(403).set_body_json(json!({
                "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
            }))
        }

        /// 退出前只等外置令牌的轮换：没有在跑的立即返回；外置刷新在跑，时限内没完就放弃，时限够就等到新令牌
        /// 落盘。微软续期不算：中断它不丢账户，退出不该为它多等。删掉轮换登记，第三段会当成没有在跑的；
        /// 把微软续期也算进去，第二段即挂。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn stopping_waits_only_for_authlib_rotations_until_the_deadline() {
            let server = MockServer::start().await;
            mount_slow_token(&server, rotated_token(), Duration::from_millis(400)).await;
            mount_full_login(&server, 200).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            let gate = petalfall.rotation_gate();
            assert_eq!(
                gate.stop(Duration::from_secs(10)).await,
                SettledRotations::Idle
            );
            gate.resume();

            // 微软账户的后台续期在跑：不等。
            petalfall.store_login(microsoft_expiring_in(0)).unwrap();
            let background = petalfall.clone();
            let ahead = tokio::spawn(async move { background.renew_current_ahead().await });
            until_requested(&server, "/token").await;
            assert_eq!(
                gate.stop(Duration::from_secs(10)).await,
                SettledRotations::Idle
            );
            assert!(matches!(
                ahead.await.unwrap().unwrap(),
                AheadOutcome::Renewed(_)
            ));
            gate.resume();

            // 外置刷新在跑：时限不够就放弃，够就等到新令牌落盘。
            let stale = authlib_needing_refresh(
                &server,
                &petalfall,
                Duration::from_secs(1),
                Duration::ZERO,
            )
            .await;
            let refreshing = {
                let petalfall = petalfall.clone();
                tokio::spawn(async move { petalfall.ensure_account_fresh(&stale).await })
            };
            until_requested(&server, "/authserver/refresh").await;
            assert_eq!(
                gate.stop(Duration::from_millis(50)).await,
                SettledRotations::TimedOut
            );
            assert_eq!(
                gate.stop(Duration::from_secs(10)).await,
                SettledRotations::Finished
            );
            // 等到了就是落完盘了：重开门面读得到新令牌。
            let reopened = petalfall_at(tmp.path())
                .find_account(HERO)
                .unwrap()
                .unwrap();
            assert_eq!(stored_authlib_token(&reopened), "rotated");
            refreshing.await.unwrap().unwrap();
            assert_eq!(
                gate.stop(Duration::from_secs(10)).await,
                SettledRotations::Idle
            );
        }

        /// 退出已经开始时外置令牌还在校验：那一程不改凭据、不登记，退出不等它；校验判失效之后也不再发刷新，
        /// 旧令牌原样留着，续期以取消返回。重新开闸后照常刷新。删掉关闸，校验一完刷新照样发出，旧令牌作废，
        /// 退出却早已读到「没有在跑的」走了，新令牌赶不上落盘。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_stopped_gate_refuses_the_refresh_after_a_validation_in_flight() {
            let server = MockServer::start().await;
            // 第一次校验扣在 mock 里，关闸之后才放回去：校验一定落在关闸之后，不靠响应延迟凑窗口。
            // 只扣这一次，重新开闸后的那次校验落到下面挂的普通回答上。
            let (reply, mut validation) = hold(token_invalid());
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .respond_with(reply)
                .up_to_n_times(1)
                .with_priority(1)
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let stale =
                authlib_needing_refresh(&server, &petalfall, Duration::ZERO, Duration::ZERO).await;
            let gate = petalfall.rotation_gate();

            let renewal = {
                let petalfall = petalfall.clone();
                let stale = stale.clone();
                tokio::spawn(async move { petalfall.ensure_account_fresh(&stale).await })
            };
            validation.arrived().await;
            assert_eq!(
                gate.stop(Duration::from_secs(10)).await,
                SettledRotations::Idle
            );
            validation.release();
            let refused = renewal.await.unwrap();
            assert!(
                refused.as_ref().is_err_and(CoreError::is_cancelled),
                "{refused:?}"
            );
            let requests = server.received_requests().await.unwrap();
            assert!(
                !requests
                    .iter()
                    .any(|r| r.url.path() == "/authserver/refresh"),
                "关闸之后不该再发刷新请求"
            );
            let kept = petalfall.find_account(HERO).unwrap().unwrap();
            assert_eq!(stored_authlib_token(&kept), "stale");
            assert_eq!(kept.status, AccountStatus::Ok);

            gate.resume();
            petalfall.ensure_account_fresh(&stale).await.unwrap();
            let rotated = petalfall.find_account(HERO).unwrap().unwrap();
            assert_eq!(stored_authlib_token(&rotated), "rotated");
        }

        /// 新令牌一落盘这次轮换就算完，退出不等其后的档案查询：档案接口慢或连不上时要退避好一阵。把注销挪到
        /// 档案查完之后，这里要等满时限。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_rotation_ends_once_the_new_token_is_stored() {
            let server = MockServer::start().await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let stale = authlib_needing_refresh(
                &server,
                &petalfall,
                Duration::ZERO,
                Duration::from_secs(30),
            )
            .await;
            let renewal = {
                let petalfall = petalfall.clone();
                tokio::spawn(async move { petalfall.ensure_account_fresh(&stale).await })
            };
            until_requested(
                &server,
                &format!("/sessionserver/session/minecraft/profile/{HERO}"),
            )
            .await;
            assert_eq!(
                petalfall.rotation_gate().stop(Duration::from_secs(5)).await,
                SettledRotations::Idle
            );
            renewal.abort();
        }

        /// 正常退出关了闸，自更新也关了一次、没拉起安装程序就撤销自己那一次：闸仍关着，新的轮换照样被拒；
        /// 两次都撤销才重新开闸，之后登记的轮换照常计数。只记关没关的话，第一次撤销就开了闸。
        #[tokio::test]
        async fn a_resume_undoes_only_its_own_stop() {
            let gate = RotationGate::default();
            let exit = gate.clone();
            assert_eq!(exit.stop(Duration::ZERO).await, SettledRotations::Idle);
            assert_eq!(gate.stop(Duration::ZERO).await, SettledRotations::Idle);

            gate.resume();
            assert!(gate.try_begin().is_none(), "正常退出关上的闸被打开了");
            assert!(exit.try_begin().is_none(), "正常退出关上的闸被打开了");

            gate.resume();
            let rotating = gate.try_begin().expect("每次关闸都撤销了，应当重新开闸");
            assert_eq!(
                exit.stop(Duration::from_millis(20)).await,
                SettledRotations::TimedOut
            );
            drop(rotating);
            assert_eq!(exit.stop(Duration::ZERO).await, SettledRotations::Idle);
        }

        #[test]
        #[should_panic(expected = "重新开闸之前没有关过闸")]
        fn a_resume_without_a_stop_is_a_bug() {
            RotationGate::default().resume();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn authlib_login_with_selected_profile_persists_and_records_server_name() {
            let server = MockServer::start().await;
            mount_yggdrasil(
                &server,
                json!({
                    "accessToken": "acc", "clientToken": "cli",
                    "availableProfiles": [ { "id": HERO, "name": "Hero" } ],
                    "selectedProfile": { "id": HERO, "name": "Hero" }
                }),
            )
            .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());

            let account = logged_in(
                petalfall
                    .authlib_login(&server.uri(), "user@example.com", "pw")
                    .await
                    .unwrap(),
            );
            assert_eq!(account.uuid, HERO);
            assert_eq!(account.auth_server.as_deref(), Some("Petal Skin"));
            assert_eq!(account.account_type, AccountType::AuthlibInjector);
            // 会话服务器回 204：没有皮肤，登录照常成功。
            assert_eq!(account.skin, None);
            match &account.credentials {
                AccountCredentials::AuthlibInjector(c) => {
                    assert_eq!(c.api_root, format!("{}/", server.uri()));
                    assert_eq!(c.access_token, "acc");
                    assert_eq!(c.username.as_deref(), Some("user@example.com"));
                }
                other => panic!("期望外置凭据，得到 {other:?}"),
            }
            let current = petalfall_at(tmp.path()).current_account().unwrap().unwrap();
            assert_eq!(current.uuid, HERO);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn authlib_multi_profile_waits_for_choice_then_binds_it() {
            let server = MockServer::start().await;
            mount_yggdrasil(
                &server,
                json!({
                    "accessToken": "acc", "clientToken": "cli",
                    "availableProfiles": [
                        { "id": HERO, "name": "Hero" }, { "id": ALT, "name": "Alt" }
                    ]
                }),
            )
            .await;
            // 绑定请求必须带上所选角色。
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .and(body_partial_json(json!({
                    "accessToken": "acc", "clientToken": "cli",
                    "selectedProfile": { "id": ALT, "name": "Alt" }
                })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "accessToken": "bound-acc", "clientToken": "cli",
                    "selectedProfile": { "id": ALT, "name": "Alt" }
                })))
                .mount(&server)
                .await;
            let alt_textures = base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                json!({ "textures": { "SKIN": {
                    "url": "https://skins.example/alt.png", "metadata": { "model": "slim" }
                } } })
                .to_string(),
            );
            Mock::given(method("GET"))
                .and(path(format!(
                    "/sessionserver/session/minecraft/profile/{ALT}"
                )))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "id": ALT, "name": "Alt",
                    "properties": [ { "name": "textures", "value": alt_textures } ]
                })))
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());

            let pending = match petalfall
                .authlib_login(&server.uri(), "u", "p")
                .await
                .unwrap()
            {
                AuthlibLogin::SelectProfile(pending) => pending,
                AuthlibLogin::LoggedIn(a) => panic!("多角色不该直接登录，却登录了 {}", a.name),
            };
            assert_eq!(pending.profiles.len(), 2);
            assert_eq!(pending.server.server_name, "Petal Skin");
            // 等待选择期间什么都没落库。
            assert!(petalfall.accounts().unwrap().is_empty());

            // 角色列表的皮肤与角色一一对应：Hero 没有（204），Alt 是细臂皮肤。
            let skins = petalfall.authlib_profile_skins(&pending).await;
            assert_eq!(
                skins,
                vec![
                    None,
                    Some(SkinRef {
                        url: "https://skins.example/alt.png".into(),
                        model: SkinModel::Slim,
                    })
                ]
            );

            let alt = pending.profiles[1].clone();
            let account = petalfall
                .select_authlib_profile(&pending, &alt)
                .await
                .unwrap();
            assert_eq!(account.uuid, ALT);
            assert_eq!(
                account.skin.as_ref().unwrap().url,
                "https://skins.example/alt.png"
            );
            match &account.credentials {
                AccountCredentials::AuthlibInjector(c) => {
                    assert_eq!(c.access_token, "bound-acc");
                    assert_eq!(c.username.as_deref(), Some("u"), "选角色后仍记下登录账号");
                }
                other => panic!("期望外置凭据，得到 {other:?}"),
            }
            assert_eq!(petalfall.current_account().unwrap().unwrap().uuid, ALT);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn authlib_single_unbound_profile_is_bound_automatically() {
            let server = MockServer::start().await;
            mount_yggdrasil(
                &server,
                json!({
                    "accessToken": "acc", "clientToken": "cli",
                    "availableProfiles": [ { "id": HERO, "name": "Hero" } ]
                }),
            )
            .await;
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .and(body_partial_json(
                    json!({ "selectedProfile": { "id": HERO } }),
                ))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "accessToken": "bound", "clientToken": "cli",
                    "selectedProfile": { "id": HERO, "name": "Hero" }
                })))
                .expect(1)
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let account = logged_in(
                petalfall_at(tmp.path())
                    .authlib_login(&server.uri(), "u", "p")
                    .await
                    .unwrap(),
            );
            assert_eq!(account.uuid, HERO);
            match &account.credentials {
                AccountCredentials::AuthlibInjector(c) => assert_eq!(c.access_token, "bound"),
                other => panic!("期望外置凭据，得到 {other:?}"),
            }
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn authlib_account_without_profiles_is_a_dedicated_error() {
            let server = MockServer::start().await;
            mount_yggdrasil(
                &server,
                json!({ "accessToken": "acc", "clientToken": "cli", "availableProfiles": [] }),
            )
            .await;
            let tmp = tempfile::tempdir().unwrap();
            let err = petalfall_at(tmp.path())
                .authlib_login(&server.uri(), "u", "p")
                .await
                .err()
                .expect("没有角色必须报错");
            assert!(matches!(
                err,
                CoreError::Auth(AuthError::YggdrasilNoProfile)
            ));
            assert!(!tmp.path().join(CREDENTIALS_FILE).exists());
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn authlib_rejected_token_at_launch_marks_expired() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                    "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
                })))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                    "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
                })))
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let info = AuthServerInfo {
                api_root: format!("{}/", server.uri()),
                server_name: "Petal Skin".into(),
                host: "127.0.0.1".into(),
            };
            let account = petalfall
                .store_login(authlib_account(
                    &info,
                    "hero@example.com",
                    "acc".into(),
                    "cli".into(),
                    GameProfile {
                        id: HERO.into(),
                        name: "Hero".into(),
                    },
                    None,
                ))
                .unwrap();

            let err = petalfall.ensure_account_fresh(&account).await.unwrap_err();
            assert!(matches!(err, CoreError::Auth(AuthError::ReloginRequired)));
            let stored = petalfall_at(tmp.path())
                .find_account(HERO)
                .unwrap()
                .unwrap();
            assert_eq!(stored.status, AccountStatus::Expired);
        }

        /// 启动前的静默续期与账户页的手动刷新同时撞上同一个外置账户。外置刷新会让旧令牌当场作废：
        /// 两边都拿旧令牌去刷时后到的一方必被服务器拒绝，账户被误判成需要重新登录、启动随之失败。
        /// 续期按账户排队、后到的一方先重读库里的凭据之后，两边都成功，旧令牌只被刷一次。
        /// 去掉续期闸，本用例即挂。
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn concurrent_authlib_refreshes_do_not_burn_each_others_token() {
            let server = MockServer::start().await;
            mount_yggdrasil(&server, json!({})).await;
            let forbidden = || {
                ResponseTemplate::new(403).set_body_json(json!({
                    "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
                }))
            };
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .and(body_partial_json(json!({ "accessToken": "stale" })))
                .respond_with(forbidden())
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .and(body_partial_json(json!({ "accessToken": "fresh" })))
                .respond_with(ResponseTemplate::new(204))
                .mount(&server)
                .await;
            // 头一次拿旧令牌刷新成功，但慢一拍，好让另一边在它返回前也发出请求；之后旧令牌作废。
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .and(body_partial_json(json!({ "accessToken": "stale" })))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({
                            "accessToken": "fresh", "clientToken": "cli",
                            "selectedProfile": { "id": HERO, "name": "Hero" }
                        }))
                        .set_delay(Duration::from_millis(300)),
                )
                .up_to_n_times(1)
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .and(body_partial_json(json!({ "accessToken": "stale" })))
                .respond_with(forbidden())
                .mount(&server)
                .await;
            // 手动刷新排在后面时，拿到的是刚续出的新令牌：校验有效，不再轮换。
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .and(body_partial_json(json!({ "accessToken": "fresh" })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "accessToken": "fresher", "clientToken": "cli",
                    "selectedProfile": { "id": HERO, "name": "Hero" }
                })))
                .expect(0)
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let info = AuthServerInfo {
                api_root: format!("{}/", server.uri()),
                server_name: "Petal Skin".into(),
                host: "127.0.0.1".into(),
            };
            let account = petalfall
                .store_login(authlib_account(
                    &info,
                    "hero@example.com",
                    "stale".into(),
                    "cli".into(),
                    GameProfile {
                        id: HERO.into(),
                        name: "Hero".into(),
                    },
                    None,
                ))
                .unwrap();

            let (launch, manual) = tokio::join!(
                petalfall.ensure_account_fresh(&account),
                petalfall.refresh_account(HERO)
            );
            let launch = launch.expect("启动前的续期不该被另一次刷新拖成需重登");
            let manual = manual.expect("手动刷新不该被另一次续期拖成需重登");
            for refreshed in [&launch, &manual] {
                match &refreshed.credentials {
                    AccountCredentials::AuthlibInjector(c) => assert_ne!(c.access_token, "stale"),
                    other => panic!("期望外置凭据，得到 {other:?}"),
                }
            }
            let stored = petalfall_at(tmp.path())
                .find_account(HERO)
                .unwrap()
                .unwrap();
            assert_eq!(stored.status, AccountStatus::Ok);
            let stale_refreshes = server
                .received_requests()
                .await
                .unwrap()
                .into_iter()
                .filter(|r| {
                    r.url.path() == "/authserver/refresh"
                        && serde_json::from_slice::<serde_json::Value>(&r.body).unwrap()
                            ["accessToken"]
                            == "stale"
                })
                .count();
            assert_eq!(stale_refreshes, 1, "旧令牌只该被刷一次");
        }

        /// 刷新换了令牌，登录账号照旧留着：重新登录时还要拿它预填。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn authlib_refresh_keeps_the_login_username() {
            let server = MockServer::start().await;
            mount_yggdrasil(&server, json!({})).await;
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                    "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
                })))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "accessToken": "fresh", "clientToken": "cli",
                    "selectedProfile": { "id": HERO, "name": "Hero" }
                })))
                .expect(1)
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let info = AuthServerInfo {
                api_root: format!("{}/", server.uri()),
                server_name: "Petal Skin".into(),
                host: "127.0.0.1".into(),
            };
            petalfall
                .store_login(authlib_account(
                    &info,
                    "hero@example.com",
                    "stale".into(),
                    "cli".into(),
                    GameProfile {
                        id: HERO.into(),
                        name: "Hero".into(),
                    },
                    None,
                ))
                .unwrap();

            petalfall.refresh_account(HERO).await.unwrap();
            let stored = petalfall_at(tmp.path())
                .find_account(HERO)
                .unwrap()
                .unwrap();
            match &stored.credentials {
                AccountCredentials::AuthlibInjector(c) => {
                    assert_eq!(c.access_token, "fresh");
                    assert_eq!(c.username.as_deref(), Some("hero@example.com"));
                }
                other => panic!("期望外置凭据，得到 {other:?}"),
            }
        }

        /// 手动刷新外置账户，令牌仍有效：只从会话服务器更新角色名与皮肤，令牌原样不动，一个刷新请求都不发。
        /// 刷新会让旧令牌当场作废，正在运行的游戏手里拿着的就是它。把手动刷新改回直接刷新，本用例即挂。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn manual_authlib_refresh_with_valid_token_keeps_the_token() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .and(body_partial_json(
                    json!({ "accessToken": "acc", "clientToken": "cli" }),
                ))
                .respond_with(ResponseTemplate::new(204))
                .expect(1)
                .mount(&server)
                .await;
            let textures = base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                json!({ "textures": { "SKIN": {
                    "url": "https://skins.example/renamed.png", "metadata": { "model": "slim" }
                } } })
                .to_string(),
            );
            Mock::given(method("GET"))
                .and(path(format!(
                    "/sessionserver/session/minecraft/profile/{STILL_VALID}"
                )))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "id": STILL_VALID, "name": "HeroRenamed",
                    "properties": [ { "name": "textures", "value": textures } ]
                })))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "accessToken": "rotated", "clientToken": "cli",
                    "selectedProfile": { "id": STILL_VALID, "name": "HeroRenamed" }
                })))
                .expect(0)
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let info = AuthServerInfo {
                api_root: format!("{}/", server.uri()),
                server_name: "Petal Skin".into(),
                host: "127.0.0.1".into(),
            };
            let mut account = authlib_account(
                &info,
                "hero@example.com",
                "acc".into(),
                "cli".into(),
                GameProfile {
                    id: STILL_VALID.into(),
                    name: "Hero".into(),
                },
                None,
            );
            account.last_verified_at = Some(1);
            let before = petalfall.store_login(account).unwrap();

            let refreshed = petalfall.refresh_account(STILL_VALID).await.unwrap();
            assert_eq!(refreshed.name, "HeroRenamed");
            assert_eq!(
                refreshed.skin,
                Some(SkinRef {
                    url: "https://skins.example/renamed.png".into(),
                    model: SkinModel::Slim,
                })
            );
            assert_eq!(refreshed.credentials, before.credentials, "令牌不该被轮换");
            assert!(refreshed.last_verified_at.unwrap() > 1);
            let stored = petalfall_at(tmp.path())
                .find_account(STILL_VALID)
                .unwrap()
                .unwrap();
            assert_eq!(stored, refreshed);
            let refreshes = server
                .received_requests()
                .await
                .unwrap()
                .into_iter()
                .filter(|r| r.url.path() == "/authserver/refresh")
                .count();
            assert_eq!(refreshes, 0, "令牌有效时不该发刷新请求");
        }

        /// 令牌有效、会话服务器却查不到档案（连不上）：照样算一次验证，角色名、皮肤与披风保持原样，不拿空值盖掉。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn manual_authlib_refresh_keeps_name_and_skin_when_profile_is_unavailable() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .respond_with(ResponseTemplate::new(204))
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!(
                    "/sessionserver/session/minecraft/profile/{PROFILE_DOWN}"
                )))
                .respond_with(ResponseTemplate::new(503))
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let info = AuthServerInfo {
                api_root: format!("{}/", server.uri()),
                server_name: "Petal Skin".into(),
                host: "127.0.0.1".into(),
            };
            let skin = SkinRef {
                url: "https://skins.example/hero.png".into(),
                model: SkinModel::Wide,
            };
            let cape = petalfall_auth::CapeRef {
                url: "https://skins.example/hero-cape.png".into(),
            };
            let before = petalfall
                .store_login(Account {
                    cape: Some(cape.clone()),
                    ..authlib_account(
                        &info,
                        "hero@example.com",
                        "acc".into(),
                        "cli".into(),
                        GameProfile {
                            id: PROFILE_DOWN.into(),
                            name: "Hero".into(),
                        },
                        Some(skin.clone()),
                    )
                })
                .unwrap();

            let refreshed = petalfall.refresh_account(PROFILE_DOWN).await.unwrap();
            assert_eq!(refreshed.name, "Hero");
            assert_eq!(refreshed.skin, Some(skin));
            assert_eq!(refreshed.cape, Some(cape));
            assert_eq!(refreshed.credentials, before.credentials);
            assert!(refreshed.last_verified_at >= before.last_verified_at);
        }

        /// 令牌失效、刷新成功换了新令牌，会话服务器却查不到档案（连不上）：名字取刷新回音里的，皮肤保持原样，
        /// 不因一次连不上就把皮肤清掉。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn rotated_authlib_refresh_keeps_skin_when_profile_is_unavailable() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                    "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
                })))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "accessToken": "rotated", "clientToken": "cli",
                    "selectedProfile": { "id": ROTATED_PROFILE_DOWN, "name": "HeroRenamed" }
                })))
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(method("GET"))
                .and(path(format!(
                    "/sessionserver/session/minecraft/profile/{ROTATED_PROFILE_DOWN}"
                )))
                .respond_with(ResponseTemplate::new(503))
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let info = AuthServerInfo {
                api_root: format!("{}/", server.uri()),
                server_name: "Petal Skin".into(),
                host: "127.0.0.1".into(),
            };
            let skin = SkinRef {
                url: "https://skins.example/hero.png".into(),
                model: SkinModel::Slim,
            };
            petalfall
                .store_login(authlib_account(
                    &info,
                    "hero@example.com",
                    "acc".into(),
                    "cli".into(),
                    GameProfile {
                        id: ROTATED_PROFILE_DOWN.into(),
                        name: "Hero".into(),
                    },
                    Some(skin.clone()),
                ))
                .unwrap();

            let refreshed = petalfall
                .refresh_account(ROTATED_PROFILE_DOWN)
                .await
                .unwrap();
            assert_eq!(refreshed.name, "HeroRenamed");
            assert_eq!(refreshed.skin, Some(skin), "档案取不到时皮肤不该被清掉");
            let AccountCredentials::AuthlibInjector(creds) = &refreshed.credentials else {
                panic!("应仍是外置账户：{:?}", refreshed.credentials);
            };
            assert_eq!(creds.access_token, "rotated");
            let stored = petalfall_at(tmp.path())
                .find_account(ROTATED_PROFILE_DOWN)
                .unwrap()
                .unwrap();
            assert_eq!(stored, refreshed);
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn authlib_valid_token_records_verification_time() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .respond_with(ResponseTemplate::new(204))
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let info = AuthServerInfo {
                api_root: format!("{}/", server.uri()),
                server_name: "Petal Skin".into(),
                host: "127.0.0.1".into(),
            };
            let mut account = authlib_account(
                &info,
                "hero@example.com",
                "acc".into(),
                "cli".into(),
                GameProfile {
                    id: HERO.into(),
                    name: "Hero".into(),
                },
                None,
            );
            account.last_verified_at = Some(1);
            let account = petalfall.store_login(account).unwrap();

            let checked = petalfall.ensure_account_fresh(&account).await.unwrap();
            assert!(checked.last_verified_at.unwrap() > 1);
            assert_eq!(
                petalfall_at(tmp.path())
                    .find_account(HERO)
                    .unwrap()
                    .unwrap()
                    .last_verified_at,
                checked.last_verified_at
            );
        }

        const SYNCED_AT_LAUNCH: &str = "9999999999999999cccccccccccccccc";
        const SYNC_ONCE: &str = "aaaaaaaaaaaaaaaa1111111111111111";

        /// 等下一条账户变更通知，交回 uuid。
        async fn next_change(changes: &mut tokio::sync::broadcast::Receiver<String>) -> String {
            tokio::time::timeout(Duration::from_secs(15), changes.recv())
                .await
                .expect("15 秒内没收到账户变更通知")
                .expect("门面还在，通知通道不会关闭")
        }

        fn no_change(changes: &mut tokio::sync::broadcast::Receiver<String>) {
            assert_eq!(
                changes.try_recv(),
                Err(tokio::sync::broadcast::error::TryRecvError::Empty),
                "不该有账户变更通知"
            );
        }

        /// 会话服务器上 `uuid` 的档案：名字 HeroRenamed，细臂皮肤 [`renamed_skin`]。
        fn renamed_profile(uuid: &str) -> ResponseTemplate {
            let textures = base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                json!({ "textures": { "SKIN": {
                    "url": "https://skins.example/renamed.png", "metadata": { "model": "slim" }
                } } })
                .to_string(),
            );
            ResponseTemplate::new(200).set_body_json(json!({
                "id": uuid, "name": "HeroRenamed",
                "properties": [ { "name": "textures", "value": textures } ]
            }))
        }

        fn renamed_skin() -> SkinRef {
            SkinRef {
                url: "https://skins.example/renamed.png".into(),
                model: SkinModel::Slim,
            }
        }

        /// 存一个外置账户（名字 Hero，登录时没取到皮肤），校验接口一律判令牌有效。
        async fn authlib_still_valid(
            server: &MockServer,
            petalfall: &Petalfall,
            uuid: &str,
        ) -> Account {
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .respond_with(ResponseTemplate::new(204))
                .mount(server)
                .await;
            let info = AuthServerInfo {
                api_root: format!("{}/", server.uri()),
                server_name: "Petal Skin".into(),
                host: "127.0.0.1".into(),
            };
            petalfall
                .store_login(authlib_account(
                    &info,
                    "hero@example.com",
                    "acc".into(),
                    "cli".into(),
                    GameProfile {
                        id: uuid.into(),
                        name: "Hero".into(),
                    },
                    None,
                ))
                .unwrap()
        }

        /// 等这个账户的后台档案同步跑完（登记注销）。
        async fn until_profile_synced(petalfall: &Petalfall, uuid: &str) {
            let key = petalfall.gate_key(uuid);
            tokio::time::timeout(Duration::from_secs(15), async {
                while PROFILE_SYNCS.lock().unwrap().contains(&key) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("15 秒内后台档案同步没有跑完");
        }

        /// 后台提前续期与启动前的续期改写了账户记录就通知；订阅在门面上、续期跑在它的克隆（快照）上也收得到。没联网的
        /// （令牌还有余量）与界面自己发起的手动刷新不通知。删掉 renew_ahead_now 里的通知，第一段即挂；删掉
        /// ensure_account_fresh_now 里的，最后一段即挂。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn background_and_launch_renewals_notify_but_manual_refresh_does_not() {
            let server = MockServer::start().await;
            mount_full_login(&server, 200).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            let mut changes = petalfall.subscribe_account_changes();
            let snapshot = petalfall.clone();
            snapshot
                .store_login(microsoft_expiring_in(JUST_INSIDE))
                .unwrap();

            assert!(matches!(
                snapshot.renew_current_ahead().await.unwrap(),
                AheadOutcome::Renewed(_)
            ));
            assert_eq!(next_change(&mut changes).await, MS_UUID);
            assert_eq!(
                snapshot.renew_current_ahead().await.unwrap(),
                AheadOutcome::NotNeeded
            );
            no_change(&mut changes);

            // 令牌还有效的启动不联网，记录没动。
            let valid = snapshot.find_account(MS_UUID).unwrap().unwrap();
            snapshot.ensure_account_fresh(&valid).await.unwrap();
            no_change(&mut changes);

            // 账户页的手动刷新：界面做完自己重读。
            snapshot.refresh_account(MS_UUID).await.unwrap();
            no_change(&mut changes);

            let expired = snapshot
                .update_credential_account(MS_UUID, |stored| {
                    if let AccountCredentials::Microsoft(creds) = &mut stored.credentials {
                        creds.minecraft_expires_at = Some(1);
                    }
                })
                .unwrap();
            let renewed = snapshot.ensure_account_fresh(&expired).await.unwrap();
            assert_eq!(renewed.name, "PetalPlayer");
            assert_eq!(next_change(&mut changes).await, MS_UUID);
            no_change(&mut changes);
        }

        /// 后台提前续期被判定要重新登录：账户落成失效，界面要跟着显示，同样通知。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn background_renewal_that_expires_the_account_notifies() {
            let server = MockServer::start().await;
            mount_full_login(&server, 400).await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            petalfall
                .store_login(microsoft_expiring_in(JUST_INSIDE))
                .unwrap();
            let mut changes = petalfall.subscribe_account_changes();

            let err = petalfall.renew_current_ahead().await.unwrap_err();
            assert!(
                matches!(err, CoreError::Auth(AuthError::ReloginRequired)),
                "得到 {err:?}"
            );
            assert_eq!(next_change(&mut changes).await, MS_UUID);
            assert_eq!(
                petalfall.find_account(MS_UUID).unwrap().unwrap().status,
                AccountStatus::Expired
            );
        }

        /// 外置令牌在启动时校验有效：启动不等档案，档案在后台取回后写回名字与皮肤并通知。只改名字与皮肤：同步期间
        /// 账户被判了失效，取回档案也不把它改回正常。把后台同步改回在启动路径上等着，启动卡在扣着的档案上，第一段
        /// 即挂；把它整个去掉，等不到档案请求。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn valid_authlib_launch_syncs_the_profile_without_waiting_for_it() {
            let server = MockServer::start().await;
            let (reply, mut gate) = hold(renamed_profile(SYNCED_AT_LAUNCH));
            Mock::given(method("GET"))
                .and(path(format!(
                    "/sessionserver/session/minecraft/profile/{SYNCED_AT_LAUNCH}"
                )))
                .respond_with(reply)
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let account = authlib_still_valid(&server, &petalfall, SYNCED_AT_LAUNCH).await;
            let mut changes = petalfall.subscribe_account_changes();

            let checked = tokio::time::timeout(
                Duration::from_secs(15),
                petalfall.ensure_account_fresh(&account),
            )
            .await
            .expect("启动不该等后台的档案同步")
            .unwrap();
            assert_eq!((checked.name.as_str(), &checked.skin), ("Hero", &None));
            // 启动这一程记下了验证时刻，先通知一次。
            assert_eq!(next_change(&mut changes).await, SYNCED_AT_LAUNCH);

            gate.arrived().await;
            petalfall
                .update_credential_account(SYNCED_AT_LAUNCH, |stored| {
                    stored.status = AccountStatus::Expired;
                })
                .unwrap();
            gate.release();
            assert_eq!(next_change(&mut changes).await, SYNCED_AT_LAUNCH);
            let stored = petalfall_at(tmp.path())
                .find_account(SYNCED_AT_LAUNCH)
                .unwrap()
                .unwrap();
            assert_eq!(stored.name, "HeroRenamed");
            assert_eq!(stored.skin, Some(renamed_skin()));
            assert_eq!(
                stored.status,
                AccountStatus::Expired,
                "后台同步不该把失效改回正常"
            );
            assert_eq!(stored.credentials, account.credentials);
        }

        /// 同一个账户的后台档案同步不叠加：前一份还没回来时再触发，不另发请求；回来之后再触发照常发。取回的档案与库里
        /// 一样（名字与皮肤都没变）时不通知。去掉 PROFILE_SYNCS 的登记，前一份还在路上时会再发一个档案请求，本用例即挂；
        /// 档案没变也通知的话，最后一处即挂。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn background_profile_syncs_do_not_stack_and_unchanged_profiles_stay_quiet() {
            let server = MockServer::start().await;
            let (reply, mut gate) = hold(renamed_profile(SYNC_ONCE));
            let profile_path = format!("/sessionserver/session/minecraft/profile/{SYNC_ONCE}");
            Mock::given(method("GET"))
                .and(path(profile_path.as_str()))
                .respond_with(reply)
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            authlib_still_valid(&server, &petalfall, SYNC_ONCE).await;
            let api_root = format!("{}/", server.uri());
            let mut changes = petalfall.subscribe_account_changes();
            let profile_requests = || async {
                server
                    .received_requests()
                    .await
                    .unwrap()
                    .iter()
                    .filter(|r| r.url.path() == profile_path)
                    .count()
            };

            petalfall.sync_authlib_profile_in_background(&api_root, SYNC_ONCE);
            gate.arrived().await;
            petalfall.sync_authlib_profile_in_background(&api_root, SYNC_ONCE);
            gate.release();
            assert_eq!(next_change(&mut changes).await, SYNC_ONCE);
            until_profile_synced(&petalfall, SYNC_ONCE).await;
            assert_eq!(profile_requests().await, 1);
            assert_eq!(
                petalfall.find_account(SYNC_ONCE).unwrap().unwrap().name,
                "HeroRenamed"
            );
            no_change(&mut changes);

            petalfall.sync_authlib_profile_in_background(&api_root, SYNC_ONCE);
            gate.arrived().await;
            gate.release();
            until_profile_synced(&petalfall, SYNC_ONCE).await;
            assert_eq!(profile_requests().await, 2);
            no_change(&mut changes);
        }

        /// 等到 mock 服务器收到发往 `endpoint` 的请求。
        async fn until_requested(server: &MockServer, endpoint: &str) {
            tokio::time::timeout(Duration::from_secs(15), async {
                while !server
                    .received_requests()
                    .await
                    .unwrap()
                    .iter()
                    .any(|r| r.url.path() == endpoint)
                {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("15 秒内没等到 {endpoint} 的请求"));
        }

        /// 续期闸只管同一份凭据库里的同一个账户：另一个数据目录里 uuid 相同的续期不该排在它后面。
        /// 闸只按 uuid 取的话，这里的第二次续期要等第一次的 30 秒走完。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn renewals_in_different_data_dirs_do_not_queue_behind_each_other() {
            let slow = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/token"))
                .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(30)))
                .mount(&slow)
                .await;
            let quick = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/token"))
                .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                    "error": "invalid_grant", "error_description": "refresh token 已失效"
                })))
                .mount(&quick)
                .await;
            let (slow_dir, quick_dir) =
                (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let held = petalfall_at(slow_dir.path()).with_msa_endpoints(msa_endpoints(&slow));
            let other = petalfall_at(quick_dir.path()).with_msa_endpoints(msa_endpoints(&quick));
            let stale = Account::new(
                SHARED_UUID,
                "PetalPlayer",
                AccountCredentials::Microsoft(MicrosoftCredentials {
                    refresh_token: "old-refresh".into(),
                    minecraft_token: None,
                    minecraft_expires_at: None,
                }),
            );
            held.store_login(stale.clone()).unwrap();
            other.store_login(stale.clone()).unwrap();

            let holder = {
                let stale = stale.clone();
                tokio::spawn(async move { held.ensure_account_fresh(&stale).await })
            };
            until_requested(&slow, "/token").await;
            let err =
                tokio::time::timeout(Duration::from_secs(10), other.ensure_account_fresh(&stale))
                    .await
                    .expect("另一个数据目录的续期被这道闸挡住了")
                    .unwrap_err();
            assert!(matches!(err, CoreError::Auth(AuthError::ReloginRequired)));
            holder.abort();
        }

        /// 外置刷新一成功旧令牌就作废了，新令牌不能等档案查完才落盘：档案接口慢或连不上时要退避好一阵，
        /// 这段时间关掉启动器，新令牌就丢了，账户只能重新登录。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn rotated_authlib_token_is_stored_before_the_profile_lookup() {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                    "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
                })))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "accessToken": "rotated", "clientToken": "cli",
                    "selectedProfile": { "id": HERO, "name": "Hero" }
                })))
                .mount(&server)
                .await;
            let profile = format!("/sessionserver/session/minecraft/profile/{HERO}");
            Mock::given(method("GET"))
                .and(path(profile.as_str()))
                .respond_with(ResponseTemplate::new(204).set_delay(Duration::from_secs(30)))
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let info = AuthServerInfo {
                api_root: format!("{}/", server.uri()),
                server_name: "Petal Skin".into(),
                host: "127.0.0.1".into(),
            };
            let stale = petalfall
                .store_login(authlib_account(
                    &info,
                    "hero@example.com",
                    "stale".into(),
                    "cli".into(),
                    GameProfile {
                        id: HERO.into(),
                        name: "Hero".into(),
                    },
                    None,
                ))
                .unwrap();

            let renewal = {
                let petalfall = petalfall.clone();
                tokio::spawn(async move { petalfall.ensure_account_fresh(&stale).await })
            };
            until_requested(&server, &profile).await;
            let stored = petalfall.find_account(HERO).unwrap().unwrap();
            assert_eq!(stored_authlib_token(&stored), "rotated");
            assert_eq!(stored.status, AccountStatus::Ok);
            renewal.abort();
        }

        /// 微软账户凭据里的 refresh token。
        fn stored_refresh_token(account: &Account) -> &str {
            match &account.credentials {
                AccountCredentials::Microsoft(c) => &c.refresh_token,
                other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
            }
        }

        /// 发往令牌端点的请求体，按到达顺序。
        async fn token_requests(server: &MockServer) -> Vec<String> {
            server
                .received_requests()
                .await
                .unwrap()
                .iter()
                .filter(|r| r.url.path() == "/token")
                .map(|r| String::from_utf8_lossy(&r.body).into_owned())
                .collect()
        }

        /// 令牌端点已经换出新的 refresh token，令牌链后面的步骤才撞上服务故障：新令牌不能跟着丢。
        /// 服务端可能已让旧令牌作废，下一次续期还拿旧的去换，账户就成了要重新登录。
        /// 把这一步的写回删掉，本用例即挂。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn rotated_refresh_token_survives_an_outage_further_down_the_chain() {
            let server = MockServer::start().await;
            let rotated = ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT", "refresh_token": "rotated-refresh", "expires_in": 3600
            }));
            Mock::given(method("POST"))
                .and(path("/token"))
                .respond_with(rotated.clone())
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/xbl"))
                .respond_with(ResponseTemplate::new(503))
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            let mut stale = Account::new(
                MS_UUID,
                "PetalPlayer",
                AccountCredentials::Microsoft(MicrosoftCredentials {
                    refresh_token: "old-refresh".into(),
                    minecraft_token: Some("OLD-MC".into()),
                    minecraft_expires_at: Some(1),
                }),
            );
            stale.last_verified_at = Some(7);
            let stale = petalfall.store_login(stale).unwrap();

            let err = petalfall.ensure_account_fresh(&stale).await.unwrap_err();
            assert!(
                matches!(
                    err,
                    CoreError::Auth(AuthError::ServiceUnavailable {
                        step: "XBL 认证",
                        status: 503
                    })
                ),
                "{err:?}"
            );
            let stored = petalfall_at(tmp.path())
                .find_account(MS_UUID)
                .unwrap()
                .unwrap();
            assert_eq!(stored_refresh_token(&stored), "rotated-refresh");
            // 这次续期没走完，除了换下来的令牌，账户别的都不算数。
            match &stored.credentials {
                AccountCredentials::Microsoft(c) => {
                    assert_eq!(c.minecraft_token.as_deref(), Some("OLD-MC"));
                    assert_eq!(c.minecraft_expires_at, Some(1));
                }
                other => panic!("期望 Microsoft 凭据，得到 {other:?}"),
            }
            assert_eq!(stored.status, AccountStatus::Ok);
            assert_eq!(stored.last_verified_at, Some(7));

            // 服务恢复后的下一次续期拿的是新令牌；响应这次换成不重试的拒绝，用例不必再等一轮退避。
            server.reset().await;
            Mock::given(method("POST"))
                .and(path("/token"))
                .respond_with(rotated)
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/xbl"))
                .respond_with(ResponseTemplate::new(400))
                .mount(&server)
                .await;
            petalfall.ensure_account_fresh(&stale).await.unwrap_err();
            let requests = token_requests(&server).await;
            assert_eq!(requests.len(), 1, "{requests:?}");
            assert!(
                requests[0].contains("refresh_token=rotated-refresh"),
                "{requests:?}"
            );
        }

        /// 等令牌端点回音的时候用户重新登录了同一个账户：库里那份比这次换出来的新，不能被盖回去。
        /// 把写回前「库里还是换出它的那一份」这一判断去掉，本用例即挂。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn rotated_refresh_token_does_not_overwrite_a_fresh_relogin() {
            let server = MockServer::start().await;
            let (reply, mut gate) = hold(ResponseTemplate::new(200).set_body_json(json!({
                "access_token": "AT", "refresh_token": "rotated-refresh",
                "expires_in": 3600
            })));
            Mock::given(method("POST"))
                .and(path("/token"))
                .respond_with(reply)
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .and(path("/xbl"))
                .respond_with(ResponseTemplate::new(400))
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            let ms_account = |refresh: &str| {
                Account::new(
                    MS_UUID,
                    "PetalPlayer",
                    AccountCredentials::Microsoft(MicrosoftCredentials {
                        refresh_token: refresh.into(),
                        minecraft_token: None,
                        minecraft_expires_at: None,
                    }),
                )
            };
            let stale = petalfall.store_login(ms_account("old-refresh")).unwrap();

            // 新登录落盘之后才放令牌端点回话，换出来的令牌一定晚于新凭据。
            let relogin = async {
                gate.arrived().await;
                let petalfall = petalfall.clone();
                let fresh = ms_account("new-refresh");
                let stored = tokio::task::spawn_blocking(move || petalfall.store_login(fresh))
                    .await
                    .unwrap()
                    .unwrap();
                gate.release();
                stored
            };
            let (refreshed, _) = tokio::join!(petalfall.ensure_account_fresh(&stale), relogin);
            refreshed.unwrap_err();

            let stored = petalfall_at(tmp.path())
                .find_account(MS_UUID)
                .unwrap()
                .unwrap();
            assert_eq!(stored_refresh_token(&stored), "new-refresh");
        }

        /// 等到库里的账户满足 `done`，超时即失败。续期在后台跑完落盘，调用方那时早已返回。
        async fn until_stored(
            data_dir: &std::path::Path,
            uuid: &str,
            done: impl Fn(&Account) -> bool,
        ) -> Account {
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            loop {
                let stored = petalfall_at(data_dir).find_account(uuid).unwrap().unwrap();
                if done(&stored) {
                    return stored;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "15 秒内续出的凭据没有写进凭据库：{:?}",
                    stored.credentials
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }

        fn stored_authlib_token(account: &Account) -> &str {
            match &account.credentials {
                AccountCredentials::AuthlibInjector(c) => &c.access_token,
                other => panic!("期望外置凭据，得到 {other:?}"),
            }
        }

        /// 外置令牌的刷新请求已经发出、回音还没到时启动被放弃：命令层在取消宽限期满后直接丢掉启动的
        /// future。服务器这边旧令牌已经作废，新令牌要是跟着被丢掉，账户就只能重新登录。续期放进独立任务
        /// 之后，丢掉的只是等待，新令牌照样写进凭据库。把续期挪回调用方的 future 里，本用例即挂。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn abandoned_launch_still_persists_the_rotated_authlib_token() {
            let server = MockServer::start().await;
            mount_yggdrasil(&server, json!({})).await;
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                    "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
                })))
                .mount(&server)
                .await;
            let (reply, mut gate) = hold(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "rotated", "clientToken": "cli",
                "selectedProfile": { "id": ABANDONED_LAUNCH, "name": "Hero" }
            })));
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .and(body_partial_json(json!({ "accessToken": "stale" })))
                .respond_with(reply)
                .expect(1)
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let info = AuthServerInfo {
                api_root: format!("{}/", server.uri()),
                server_name: "Petal Skin".into(),
                host: "127.0.0.1".into(),
            };
            let account = petalfall
                .store_login(authlib_account(
                    &info,
                    "hero@example.com",
                    "stale".into(),
                    "cli".into(),
                    GameProfile {
                        id: ABANDONED_LAUNCH.into(),
                        name: "Hero".into(),
                    },
                    None,
                ))
                .unwrap();

            let launch = {
                let petalfall = petalfall.clone();
                tokio::spawn(async move { petalfall.ensure_account_fresh(&account).await })
            };
            gate.arrived().await;
            launch.abort();
            assert!(launch.await.unwrap_err().is_cancelled());
            gate.release();

            let stored = until_stored(tmp.path(), ABANDONED_LAUNCH, |a| {
                stored_authlib_token(a) != "stale"
            })
            .await;
            assert_eq!(stored_authlib_token(&stored), "rotated");
            assert_eq!(stored.status, AccountStatus::Ok);
        }

        /// 启动在微软令牌链续期途中被取消（令牌端点已经轮换了 refresh token，XBL 还没回音）：调用方立刻以
        /// 取消返回，续期在后台走完令牌链，轮换后的 refresh token 照样写进凭据库。原先取消令牌一路挂到
        /// 令牌链上，链在半途停下，轮换出的 refresh token 跟着丢了。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn cancelled_launch_still_persists_the_rotated_microsoft_refresh_token() {
            let server = MockServer::start().await;
            mount_full_login(&server, 200).await;
            // 扣住 XBL 的回音：取消落在令牌端点轮换之后、整条链跑完之前。
            let (reply, mut gate) = hold(ResponseTemplate::new(200).set_body_json(json!({
                "Token": "xbl", "DisplayClaims": { "xui": [ { "uhs": "theuhs" } ] }
            })));
            Mock::given(method("POST"))
                .and(path("/xbl"))
                .respond_with(reply)
                .with_priority(1)
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let token = crate::CancellationToken::new();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));
            let stale = petalfall
                .store_login(Account::new(
                    MS_UUID,
                    "PetalPlayer",
                    AccountCredentials::Microsoft(MicrosoftCredentials {
                        refresh_token: "old-refresh".into(),
                        minecraft_token: Some("OLD-MC".into()),
                        minecraft_expires_at: Some(1),
                    }),
                ))
                .unwrap();

            let launch = {
                let snapshot = petalfall.clone().with_cancel(token.clone());
                tokio::spawn(async move { snapshot.ensure_account_fresh(&stale).await })
            };
            gate.arrived().await;
            token.cancel();
            // XBL 的回音还扣着：调用方要是在等续期跑完，这里永远等不到。
            let returned = tokio::time::timeout(Duration::from_secs(15), launch)
                .await
                .expect("取消后调用方应立刻返回，不等续期跑完")
                .unwrap();
            assert!(
                returned.as_ref().is_err_and(CoreError::is_cancelled),
                "{returned:?}"
            );
            gate.release();

            // 新 refresh token 一到手就写回了，这里要等到整条链跑完。
            let stored = until_stored(tmp.path(), MS_UUID, |a| {
                matches!(&a.credentials, AccountCredentials::Microsoft(c) if c.minecraft_token.as_deref() == Some("MC-TOKEN"))
            })
            .await;
            assert_eq!(stored_refresh_token(&stored), "rotated-refresh");
        }

        /// 手动刷新被取消也一样：外置令牌刷新发出后调用方立刻以取消返回，新令牌照样落盘。
        /// 已经取消了才来的续期压根不发请求。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn cancelled_manual_refresh_still_persists_and_precancelled_one_sends_nothing() {
            let server = MockServer::start().await;
            mount_yggdrasil(&server, json!({})).await;
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .respond_with(ResponseTemplate::new(403).set_body_json(json!({
                    "error": "ForbiddenOperationException", "errorMessage": "Invalid token."
                })))
                .mount(&server)
                .await;
            let (reply, mut gate) = hold(ResponseTemplate::new(200).set_body_json(json!({
                "accessToken": "rotated", "clientToken": "cli",
                "selectedProfile": { "id": CANCELLED_REFRESH, "name": "Hero" }
            })));
            Mock::given(method("POST"))
                .and(path("/authserver/refresh"))
                .respond_with(reply)
                .expect(1)
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let info = AuthServerInfo {
                api_root: format!("{}/", server.uri()),
                server_name: "Petal Skin".into(),
                host: "127.0.0.1".into(),
            };
            petalfall
                .store_login(authlib_account(
                    &info,
                    "hero@example.com",
                    "stale".into(),
                    "cli".into(),
                    GameProfile {
                        id: CANCELLED_REFRESH.into(),
                        name: "Hero".into(),
                    },
                    None,
                ))
                .unwrap();

            let precancelled = crate::CancellationToken::new();
            precancelled.cancel();
            let err = petalfall
                .clone()
                .with_cancel(precancelled)
                .refresh_account(CANCELLED_REFRESH)
                .await
                .unwrap_err();
            assert!(err.is_cancelled(), "{err:?}");
            assert!(server.received_requests().await.unwrap().is_empty());

            let token = crate::CancellationToken::new();
            let refresh = {
                let snapshot = petalfall.clone().with_cancel(token.clone());
                tokio::spawn(async move { snapshot.refresh_account(CANCELLED_REFRESH).await })
            };
            gate.arrived().await;
            token.cancel();
            // 刷新的回音还扣着：调用方要是在等它，这里永远等不到。
            let returned = tokio::time::timeout(Duration::from_secs(15), refresh)
                .await
                .expect("取消后调用方应立刻返回")
                .unwrap();
            assert!(
                returned.as_ref().is_err_and(CoreError::is_cancelled),
                "{returned:?}"
            );
            gate.release();
            let stored = until_stored(tmp.path(), CANCELLED_REFRESH, |a| {
                stored_authlib_token(a) != "stale"
            })
            .await;
            assert_eq!(stored_authlib_token(&stored), "rotated");
        }

        /// 删掉最后一个凭据账户后，当前账户必须回落到还留着的离线号；凭据库里还有别的账户时，
        /// 选中权留在凭据库。把 remove_account 里那段回落删掉，本用例即挂。
        #[test]
        fn removing_the_last_credential_account_hands_the_selection_back_to_offline() {
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let offline = petalfall.add_offline_account("Alex", None).unwrap();

            let credential_account = |uuid: &str, name: &str| {
                petalfall
                    .store_login(Account::new(
                        uuid,
                        name,
                        AccountCredentials::Microsoft(MicrosoftCredentials {
                            refresh_token: "r".into(),
                            minecraft_token: Some("MC".into()),
                            minecraft_expires_at: Some(u64::MAX),
                        }),
                    ))
                    .unwrap()
            };
            let first = credential_account(MS_UUID, "PetalPlayer");
            let second = credential_account("fedcba9876543210fedcba9876543210", "PetalBackup");

            petalfall.remove_account(&second.uuid).unwrap();
            let after_first_removal = petalfall.current_account().unwrap().unwrap();
            assert_eq!(after_first_removal.uuid, first.uuid);

            petalfall.remove_account(&first.uuid).unwrap();
            let restarted = petalfall_at(tmp.path());
            let current = restarted
                .current_account()
                .unwrap()
                .expect("删掉最后一个凭据账户后，剩下的离线账户必须接手当前账户");
            assert_eq!(current.uuid, offline.uuid);
            assert_eq!(current.account_type, AccountType::Offline);
        }

        /// 数据目录里留存下来的坏凭据库，按文件名排序。
        fn preserved_credentials(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
            let prefix = format!("{CREDENTIALS_FILE}{BROKEN_SUFFIX}");
            let mut found: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with(&prefix))
                })
                .collect();
            found.sort();
            found
        }

        /// 三种读不出来的凭据库：空文件、随机字节（换了机器或 Windows 用户后的密文在这台机器上就是这样）、
        /// 能解密但解出来不是账户库。
        fn unreadable_credential_files(dir: &std::path::Path) -> Vec<(&'static str, Vec<u8>)> {
            use petalfall_auth::CredentialStore as _;
            let mut noise = vec![0u8; fastrand::usize(1..=512)];
            fastrand::fill(&mut noise);
            let foreign = dir.join("foreign.bin");
            petalfall_auth::DpapiCredentialStore::at(&foreign)
                .save(br#"{"accounts": "not-a-list"}"#)
                .unwrap();
            let not_a_database = std::fs::read(&foreign).unwrap();
            std::fs::remove_file(&foreign).unwrap();
            vec![
                ("空文件", Vec::new()),
                ("随机字节", noise),
                ("不是账户库", not_a_database),
            ]
        }

        /// credentials.bin 解不开或解出来不是账户库时，整个账户系统不能跟着不可用：原文件逐字节原样改名留存，
        /// 按空凭据库继续，离线账户照常列出、仍是当前账户，之后登录照常写进新的凭据库，留存的文件不受影响。
        /// 把 open_credentials 里的留存处置去掉，列账户就报错，本用例即挂。
        #[test]
        fn unreadable_credential_store_is_preserved_and_accounts_keep_working() {
            let scratch = tempfile::tempdir().unwrap();
            for (case, garbage) in unreadable_credential_files(scratch.path()) {
                let tmp = tempfile::tempdir().unwrap();
                let petalfall = petalfall_at(tmp.path());
                let steve = petalfall.add_offline_account("Steve", None).unwrap();
                let credentials = tmp.path().join(CREDENTIALS_FILE);
                std::fs::write(&credentials, &garbage).unwrap();

                let listed: Vec<_> = petalfall
                    .accounts()
                    .unwrap_or_else(|err| panic!("{case}：凭据库读不出来时离线账户也列不出：{err}"))
                    .into_iter()
                    .map(|a| a.uuid)
                    .collect();
                assert_eq!(listed, std::slice::from_ref(&steve.uuid), "{case}");
                assert_eq!(
                    petalfall.current_account().unwrap().unwrap().uuid,
                    steve.uuid,
                    "{case}"
                );
                assert!(!credentials.exists(), "{case}：坏文件应已改名挪开");
                let preserved = preserved_credentials(tmp.path());
                assert_eq!(preserved.len(), 1, "{case}：只留存一份：{preserved:?}");
                assert_eq!(std::fs::read(&preserved[0]).unwrap(), garbage, "{case}");

                petalfall
                    .store_login(Account::new(
                        MS_UUID,
                        "PetalPlayer",
                        AccountCredentials::Microsoft(MicrosoftCredentials {
                            refresh_token: "after-recovery".into(),
                            minecraft_token: None,
                            minecraft_expires_at: None,
                        }),
                    ))
                    .unwrap();
                let restarted = petalfall_at(tmp.path());
                let stored = restarted.find_account(MS_UUID).unwrap().expect(case);
                match &stored.credentials {
                    AccountCredentials::Microsoft(c) => {
                        assert_eq!(c.refresh_token, "after-recovery", "{case}")
                    }
                    other => panic!("{case}：期望 Microsoft 凭据，得到 {other:?}"),
                }
                assert_eq!(restarted.accounts().unwrap().len(), 2, "{case}");
                assert_eq!(preserved_credentials(tmp.path()), preserved, "{case}");
                assert_eq!(std::fs::read(&preserved[0]).unwrap(), garbage, "{case}");
            }
        }

        /// 启动提示要的经过：留存路径与原因。不论是这次查询先碰上坏文件，还是账户列表先碰上，经过都在，
        /// 且只处置一次；之后再查还是同一份。去掉留存表的登记，本用例即挂。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn credential_recoveries_report_the_preserved_file_once() {
            let scratch = tempfile::tempdir().unwrap();
            for (case, garbage) in unreadable_credential_files(scratch.path()) {
                for listed_first in [false, true] {
                    let tmp = tempfile::tempdir().unwrap();
                    let petalfall = petalfall_at(tmp.path());
                    assert!(petalfall.credential_recoveries().await.unwrap().is_empty());
                    std::fs::write(tmp.path().join(CREDENTIALS_FILE), &garbage).unwrap();
                    if listed_first {
                        assert!(petalfall.accounts().unwrap().is_empty(), "{case}");
                    }

                    let recoveries = petalfall.credential_recoveries().await.unwrap();
                    let preserved = preserved_credentials(tmp.path());
                    assert_eq!(preserved.len(), 1, "{case}");
                    assert_eq!(recoveries.len(), 1, "{case}：{recoveries:?}");
                    assert_eq!(recoveries[0].preserved, preserved[0], "{case}");
                    let name = preserved[0].file_name().unwrap().to_str().unwrap();
                    let stamp = name
                        .strip_prefix(&format!("{CREDENTIALS_FILE}{BROKEN_SUFFIX}"))
                        .unwrap();
                    assert!(
                        stamp.len() == 15
                            && stamp.as_bytes()[8] == b'-'
                            && stamp.chars().filter(char::is_ascii_digit).count() == 14,
                        "{case}：留存名应带 YYYYMMDD-HHMMSS 的本地时间：{name}"
                    );
                    let expected_reason = if case == "不是账户库" {
                        "凭据反序列化失败"
                    } else {
                        "Windows DPAPI 解密失败"
                    };
                    assert!(
                        recoveries[0].error.starts_with(expected_reason),
                        "{case}：{}",
                        recoveries[0].error
                    );
                    if case == "不是账户库" {
                        assert!(
                            recoveries[0].error.contains("line 1"),
                            "原因链里应带 JSON 的行列：{}",
                            recoveries[0].error
                        );
                    }

                    assert_eq!(petalfall.credential_recoveries().await.unwrap(), recoveries);
                    assert_eq!(preserved_credentials(tmp.path()), preserved);
                }
            }
        }

        /// 留存名已被占用（同一秒里又坏了一次）：另取 `-2`、`-3`，先前那几份不被顶掉。Windows 上的
        /// rename 会直接覆盖已存在的目标，去掉占用检查本用例即挂。
        #[test]
        fn preserving_never_overwrites_an_earlier_copy() {
            use chrono::TimeZone;
            let tmp = tempfile::tempdir().unwrap();
            let credentials = tmp.path().join(CREDENTIALS_FILE);
            let at = chrono::Local
                .with_ymd_and_hms(2026, 6, 15, 12, 34, 56)
                .unwrap();
            let named = |suffix: &str| {
                tmp.path().join(format!(
                    "{CREDENTIALS_FILE}{BROKEN_SUFFIX}20260615-123456{suffix}"
                ))
            };

            for (attempt, suffix) in ["", "-2", "-3"].into_iter().enumerate() {
                std::fs::write(&credentials, format!("broken {attempt}")).unwrap();
                let preserved = preserve_unreadable_credentials_at(&credentials, at).unwrap();
                assert_eq!(preserved, named(suffix));
                assert!(!credentials.exists(), "凭据库应已挪走");
            }

            for (attempt, suffix) in ["", "-2", "-3"].into_iter().enumerate() {
                assert_eq!(
                    std::fs::read_to_string(named(suffix)).unwrap(),
                    format!("broken {attempt}"),
                    "留存 {suffix:?} 被后来的那份顶掉了"
                );
            }
        }

        /// 读文件本身失败（这里是同名目录占着凭据库的位置）不是坏文件：照实报错，什么都不挪。
        #[test]
        fn credential_store_that_cannot_be_read_is_reported_not_moved() {
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let credentials = tmp.path().join(CREDENTIALS_FILE);
            std::fs::create_dir(&credentials).unwrap();
            let err = petalfall.accounts().unwrap_err();
            assert!(
                matches!(
                    &err,
                    CoreError::Auth(AuthError::Base(petalfall_base::Error::Io { .. }))
                ),
                "{err:?}"
            );
            assert!(credentials.is_dir());
            assert!(preserved_credentials(tmp.path()).is_empty());
        }

        /// 当前账户原是凭据库里的账户：留存后没有当前账户，不擅自换成离线号。换了的话，下次点启动就用离线号
        /// 进了游戏，多人服务器进不去还不知道为什么；没有当前账户时启动会先让用户选。
        #[test]
        fn recovery_does_not_hand_the_selection_to_an_offline_account() {
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            let offline = petalfall.add_offline_account("Alex", None).unwrap();
            petalfall
                .store_login(Account::new(
                    MS_UUID,
                    "PetalPlayer",
                    AccountCredentials::Microsoft(MicrosoftCredentials {
                        refresh_token: "r".into(),
                        minecraft_token: None,
                        minecraft_expires_at: None,
                    }),
                ))
                .unwrap();
            assert_eq!(petalfall.current_account().unwrap().unwrap().uuid, MS_UUID);
            std::fs::write(tmp.path().join(CREDENTIALS_FILE), b"moved from another PC").unwrap();

            assert!(petalfall.current_account().unwrap().is_none());
            let listed: Vec<_> = petalfall
                .accounts()
                .unwrap()
                .into_iter()
                .map(|a| a.uuid)
                .collect();
            assert_eq!(listed, [offline.uuid]);
        }

        /// 并发读改写不丢更新：多个线程同时往库里加不同账户，最后一个都不能少。
        /// 把账户库锁去掉，后写的整库覆盖会吞掉先写的那几条，本用例即挂。
        #[test]
        fn concurrent_logins_do_not_lose_each_other() {
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            std::thread::scope(|scope| {
                for i in 0..8u8 {
                    let petalfall = petalfall.clone();
                    scope.spawn(move || {
                        petalfall
                            .store_login(Account::new(
                                format!("{i:032x}"),
                                format!("P{i}"),
                                AccountCredentials::Microsoft(MicrosoftCredentials {
                                    refresh_token: "r".into(),
                                    minecraft_token: None,
                                    minecraft_expires_at: None,
                                }),
                            ))
                            .unwrap();
                    });
                }
            });
            assert_eq!(petalfall_at(tmp.path()).accounts().unwrap().len(), 8);
        }

        // ---- 披风写回 ----

        const FIRST_CAPE: &str = "https://skins.example/first-cape.png";
        const SECOND_CAPE: &str = "https://skins.example/second-cape.png";
        const CAPE_ONLY: &str = "bbbbbbbbbbbbbbbb2222222222222222";

        fn cape_ref(url: &str) -> Option<petalfall_auth::CapeRef> {
            Some(petalfall_auth::CapeRef { url: url.into() })
        }

        /// 正版档案：启用的披风地址是 `active`（None 为一件都没启用），另有一件拥有但没穿的。
        fn microsoft_profile_with_cape(active: Option<&str>) -> ResponseTemplate {
            let mut capes = vec![json!({
                "id": "spare", "state": "INACTIVE", "url": "https://skins.example/spare-cape.png"
            })];
            if let Some(url) = active {
                capes.push(json!({ "id": "worn", "state": "ACTIVE", "url": url, "alias": "Worn" }));
            }
            ResponseTemplate::new(200).set_body_json(json!({
                "id": MS_UUID, "name": "PetalPlayer",
                "skins": [ { "id": "s", "state": "ACTIVE",
                    "url": "http://textures.minecraft.net/texture/abc", "variant": "SLIM" } ],
                "capes": capes
            }))
        }

        /// 外置会话档案：名字 Hero，皮肤与披风按给的地址，None 为没有。
        fn hero_profile(id: &str, skin: Option<&str>, cape: Option<&str>) -> ResponseTemplate {
            let mut textures = serde_json::Map::new();
            if let Some(url) = skin {
                textures.insert("SKIN".to_owned(), json!({ "url": url }));
            }
            if let Some(url) = cape {
                textures.insert("CAPE".to_owned(), json!({ "url": url }));
            }
            let value = base64::Engine::encode(
                &base64::engine::general_purpose::STANDARD,
                json!({ "textures": textures }).to_string(),
            );
            ResponseTemplate::new(200).set_body_json(json!({
                "id": id, "name": "Hero",
                "properties": [ { "name": "textures", "value": value } ]
            }))
        }

        /// 正版登录写入档案里启用的披风；之后的刷新以每次取到的为准：换了就换，一件都没启用就清空。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn microsoft_login_and_refresh_keep_the_cape_current() {
            let server = MockServer::start().await;
            mount_full_login(&server, 200).await;
            // 登录与两次刷新各读一次档案，依次回这三份：用过的不再匹配，优先级把先后定死。
            for (priority, active) in [(1, Some(FIRST_CAPE)), (2, Some(SECOND_CAPE)), (3, None)] {
                Mock::given(method("GET"))
                    .and(path("/minecraft/profile"))
                    .respond_with(microsoft_profile_with_cape(active))
                    .up_to_n_times(1)
                    .with_priority(priority)
                    .mount(&server)
                    .await;
            }
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path()).with_msa_endpoints(msa_endpoints(&server));

            let account = petalfall.microsoft_login(|_| {}).await.unwrap();
            assert_eq!(account.cape, cape_ref(FIRST_CAPE));
            let stored = petalfall_at(tmp.path()).find_account(MS_UUID).unwrap();
            assert_eq!(stored.unwrap().cape, cape_ref(FIRST_CAPE));

            let refreshed = petalfall.refresh_account(MS_UUID).await.unwrap();
            assert_eq!(refreshed.cape, cape_ref(SECOND_CAPE));
            let refreshed = petalfall.refresh_account(MS_UUID).await.unwrap();
            assert_eq!(refreshed.cape, None);
            let stored = petalfall_at(tmp.path()).find_account(MS_UUID).unwrap();
            assert_eq!(stored.unwrap().cape, None);
        }

        /// 外置登录收尾取会话档案，皮肤与披风一起写入；令牌有效时的刷新同步换上新披风；角色在服务器上已不存在（204）时
        /// 皮肤与披风一起清空、名字留着。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn authlib_login_and_sync_write_the_cape_and_a_gone_role_clears_it() {
            let server = MockServer::start().await;
            mount_yggdrasil(
                &server,
                json!({
                    "accessToken": "acc", "clientToken": "cli",
                    "availableProfiles": [ { "id": HERO, "name": "Hero" } ],
                    "selectedProfile": { "id": HERO, "name": "Hero" }
                }),
            )
            .await;
            Mock::given(method("POST"))
                .and(path("/authserver/validate"))
                .respond_with(ResponseTemplate::new(204))
                .mount(&server)
                .await;
            // 登录收尾与第一次刷新各读一次档案，之后落到 mount_yggdrasil 挂的 204。
            for (priority, cape) in [(1, FIRST_CAPE), (2, SECOND_CAPE)] {
                Mock::given(method("GET"))
                    .and(path(format!(
                        "/sessionserver/session/minecraft/profile/{HERO}"
                    )))
                    .respond_with(hero_profile(
                        HERO,
                        Some("https://skins.example/hero.png"),
                        Some(cape),
                    ))
                    .up_to_n_times(1)
                    .with_priority(priority)
                    .mount(&server)
                    .await;
            }
            let skin = Some(SkinRef {
                url: "https://skins.example/hero.png".into(),
                model: SkinModel::Wide,
            });
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());

            let account = logged_in(
                petalfall
                    .authlib_login(&server.uri(), "user@example.com", "pw")
                    .await
                    .unwrap(),
            );
            assert_eq!(account.skin, skin);
            assert_eq!(account.cape, cape_ref(FIRST_CAPE));

            let synced = petalfall.refresh_account(HERO).await.unwrap();
            assert_eq!(synced.skin, skin);
            assert_eq!(synced.cape, cape_ref(SECOND_CAPE));

            let gone = petalfall.refresh_account(HERO).await.unwrap();
            assert_eq!((gone.skin, gone.cape), (None, None));
            assert_eq!(gone.name, "Hero");
            let stored = petalfall_at(tmp.path())
                .find_account(HERO)
                .unwrap()
                .unwrap();
            assert_eq!(stored.cape, None);
        }

        /// 后台同步取回的档案只有披风变了（名字、皮肤都没变）：照样写回并发账户变更通知，立绘才会换掉披风。变化判定
        /// 漏了披风的话，等不到这条通知。
        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn background_sync_notifies_when_only_the_cape_changed() {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path(format!(
                    "/sessionserver/session/minecraft/profile/{CAPE_ONLY}"
                )))
                .respond_with(hero_profile(CAPE_ONLY, None, Some(SECOND_CAPE)))
                .mount(&server)
                .await;
            let tmp = tempfile::tempdir().unwrap();
            let petalfall = petalfall_at(tmp.path());
            authlib_still_valid(&server, &petalfall, CAPE_ONLY).await;
            petalfall
                .update_credential_account(CAPE_ONLY, |stored| stored.cape = cape_ref(FIRST_CAPE))
                .unwrap();
            let mut changes = petalfall.subscribe_account_changes();

            petalfall.sync_authlib_profile_in_background(&format!("{}/", server.uri()), CAPE_ONLY);
            assert_eq!(next_change(&mut changes).await, CAPE_ONLY);
            let stored = petalfall.find_account(CAPE_ONLY).unwrap().unwrap();
            assert_eq!(stored.name, "Hero");
            assert_eq!(stored.skin, None);
            assert_eq!(stored.cape, cape_ref(SECOND_CAPE));
        }
    }
}
