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
mod tests;
