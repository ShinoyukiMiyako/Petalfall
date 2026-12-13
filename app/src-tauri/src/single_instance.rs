//! 一个数据目录只跑一个启动器：再次启动时把已有窗口叫到前台，新进程随后退出；已有的那个正在退出时，
//! 等它退出后接手。
//!
//! 实例锁、任务队列、游戏会话都只在进程内互斥，两个进程共用一份数据时谁也看不见谁：同一个实例能同时装两遍、
//! 启动两遍，`config.json` 按谁后写为准。所以按数据目录占位，而不是按应用标识：两份便携版的数据互不相干，
//! 可以各开各的。
//!
//! 占位与唤醒是同一个具名事件：由系统保证只有一个进程创建成功，进程退出（包括崩溃）后系统回收，
//! 下一次启动不会被残留挡住。后来者对它 `SetEvent`，先来者的监听线程醒来把窗口叫到前台。事件自动复位，
//! 先来者还没开始监听时的那次唤醒留到开始监听时生效。
//!
//! 叫到了前台，先来者再置另一个具名事件应答，后来者看到才退出。先来者正在退出时（窗口已关，退出收尾还要
//! 落几秒盘）叫不到窗口，也就不应答；后来者等它退出、占位被系统回收后自己接手，不然双击之后什么都打不开。
//! 先来者退出之前不接手：两个进程不能同时写一份数据。
//!
//! 应答事件手动复位，置上之后所有在等的后来者都看得到：连点几下时唤醒会合并成一次，应答也只有一次。
//! 后来者唤醒之前先把它清掉，免得把上一回的应答当成这一回的。除了先来者叫到窗口，还有两种情况会置上它：
//! 等着的后来者里有一个接手了，其余的由它的窗口兑现，不该在它关掉之后再各开一个；先来者退出时要拉起安装程序，
//! 安装完由安装程序重新打开落樱，等着的后来者抢先接手的话，安装程序替换文件时它就挡在那里。
//!
//! 拉起安装程序这一种是放行，另置一个放行事件，后来者不清它：放行之后、先来者退出之前才到的后来者照常清应答
//! 的话，先前在等的后来者读不到放行，它自己也等不到应答，先来者一退出就有人接手开窗口。放行事件只由新占到
//! 占位的进程清掉，那时上一代的先来者已经不在了。
//!
//! 事件带不了内容。后来者有启动请求要交（快捷方式带来的参数，见 [`crate::external_launch`]）时先写成文件再唤醒：
//! 先来者叫到了窗口，应答之前去读；叫不到时不读，留给接手的那个进程。

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use petalfall_base::brand::APP_NAME_EN;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE,
    WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForSingleObject, INFINITE,
};
use windows_core::{HSTRING, PCWSTR};

/// 先来者既不应答也不退出时，后来者最多等这么久。要盖住先来者的整个退出收尾（各段时限之和，见
/// `the_takeover_wait_covers_the_exit_path`），等不到多半是它卡住了。
pub const TAKEOVER_WAIT: Duration = Duration::from_secs(18);

/// 后来者每隔这么久看一次应答、试一次占位。先来者退出后最多晚这么久接手。
const POLL: Duration = Duration::from_millis(100);

/// 这次启动在数据目录上的结果。
pub enum Claim {
    /// 这个数据目录上只有这一个启动器。
    First(Instance),
    /// 已有启动器在跑，它已经把窗口叫到前台（或交给了安装程序、另一个后来者），这个进程该退出了。
    Forwarded,
    /// 已有启动器占着，可在 [`TAKEOVER_WAIT`] 之内既没应答也没退出：卡住了，或是不会应答的旧版本（它照样
    /// 叫了窗口）。这个进程也退出，不和它同时用一份数据。
    Unanswered,
}

/// 关掉时释放的事件句柄。
struct Event(HANDLE);

// SAFETY: 事件句柄是进程级的内核对象句柄，不绑定创建它的线程，多个线程同时置位、等待都由系统同步。
unsafe impl Send for Event {}
// SAFETY: 同上
unsafe impl Sync for Event {}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: 句柄由 CreateEventW 创建、只在这里关闭一次
        if let Err(err) = unsafe { CloseHandle(self.0) } {
            tracing::warn!(error = %err, "关闭单实例事件句柄失败");
        }
    }
}

/// 打开具名事件，不存在就新建。交回句柄与它是否已经存在。
fn open_event(name: &str, manual_reset: bool) -> windows_core::Result<(Event, bool)> {
    let name = HSTRING::from(name);
    // SAFETY: 只写当前线程的错误码。成功的 CreateEventW 用它区分「新建」与「已存在」，先清掉，免得读到这个线程
    // 上一次调用留下的值：后来者要反复试占位，上一轮正是「已存在」
    unsafe { SetLastError(ERROR_SUCCESS) };
    // SAFETY: name 在调用期间有效；不带安全描述符，由系统给默认的
    let handle = unsafe { CreateEventW(None, manual_reset, false, PCWSTR(name.as_ptr())) }?;
    let event = Event(handle);
    // SAFETY: 读当前线程的错误码，中间没有别的系统调用
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    Ok((event, existed))
}

/// 应答事件与放行事件：置上应答，在等的后来者就都退出；置上放行，之后才到的后来者也不再接手。
#[derive(Clone)]
pub struct Answer {
    answer: Arc<Event>,
    released: Arc<Event>,
}

impl Answer {
    /// 先来者要拉起安装程序、就此退出：让在等的后来者都退出，放行之后、先来者退出之前才到的也一样。应答照样
    /// 置上：不认放行事件的旧版本后来者只看应答。
    pub fn release_waiting(&self) {
        // SAFETY: 句柄由本结构持有，活到最后一个克隆放下
        if let Err(err) = unsafe { SetEvent(self.released.0) } {
            tracing::error!(
                error = %err,
                "置放行事件失败，放行之后才到的后来者可能赶在安装程序之前接手"
            );
        }
        self.acknowledge();
    }

    /// 应答这一回在等的后来者：叫到了窗口，或者接手之后由自己的窗口兑现其余的。
    fn acknowledge(&self) {
        // SAFETY: 同上
        if let Err(err) = unsafe { SetEvent(self.answer.0) } {
            tracing::error!(error = %err, "置应答事件失败，在等的后来者要等到超时才退出");
        }
    }

    /// 最多等 `within`，看应答有没有置上；放行过的也算。
    fn is_set(&self, within: Duration) -> windows_core::Result<bool> {
        if wait_event(&self.released, Duration::ZERO)? {
            return Ok(true);
        }
        wait_event(&self.answer, within)
    }

    fn is_released(&self) -> windows_core::Result<bool> {
        wait_event(&self.released, Duration::ZERO)
    }

    /// 只清应答，不清放行。
    fn clear(&self) -> windows_core::Result<()> {
        // SAFETY: 同上
        unsafe { ResetEvent(self.answer.0) }
    }

    /// 新占到占位时清掉上一代先来者的放行：等它的后来者还没走完时，放行事件跟着它们的句柄还在。
    fn clear_release(&self) -> windows_core::Result<()> {
        // SAFETY: 同上
        unsafe { ResetEvent(self.released.0) }
    }
}

/// 最多等 `within`，看事件有没有置上。
fn wait_event(event: &Event, within: Duration) -> windows_core::Result<bool> {
    // SAFETY: 句柄由调用方持有的 Event 保有，调用期间有效
    match unsafe { WaitForSingleObject(event.0, within.as_millis() as u32) } {
        WAIT_OBJECT_0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(windows_core::Error::from_thread()),
    }
}

/// 占着数据目录的事件与应答后来者的事件。监听线程持有它们活到进程退出。
pub struct Instance {
    claim: Event,
    answer: Answer,
    waited_for_exit: Option<Duration>,
}

impl Instance {
    /// 这次启动时同一数据目录上的上一个启动器正在退出，等它退出用了多久；没等过是 `None`。
    pub fn waited_for_exit(&self) -> Option<Duration> {
        self.waited_for_exit
    }

    /// 应答事件。要拉起安装程序的，在更新插件的退出前钩子里用它先打发走在等的后来者。
    pub fn answer(&self) -> Answer {
        self.answer.clone()
    }

    /// 在独立线程上等后来者，每来一次调用一次 `on_request`；它报告叫到了前台才应答，后来者据此退出。
    pub fn listen(self, on_request: impl Fn() -> bool + Send + 'static) -> std::io::Result<()> {
        std::thread::Builder::new()
            .name("single-instance".to_owned())
            .spawn(move || loop {
                let woken = self.wait();
                if woken != WAIT_OBJECT_0 {
                    tracing::error!(
                        code = woken.0,
                        "等后来者的事件失效，之后再次启动不会把窗口叫到前台"
                    );
                    return;
                }
                if on_request() {
                    self.answer.acknowledge();
                }
            })?;
        Ok(())
    }

    fn wait(&self) -> WAIT_EVENT {
        // SAFETY: claim 是本结构持有的有效句柄，线程结束前不会关闭
        unsafe { WaitForSingleObject(self.claim.0, INFINITE) }
    }
}

/// 按当前数据目录占位。已有启动器占着时，唤醒它之前先调一次 `before_wake`：要交给它的内容在这里写好，它醒来就读得到。
pub fn claim(before_wake: impl FnOnce()) -> Result<Claim, Box<dyn std::error::Error>> {
    let dir = petalfall_base::fs::data_dir()?;
    Ok(claim_name(&event_name(&dir), TAKEOVER_WAIT, before_wake)?)
}

/// 事件名。名字里不能有反斜杠（它是命名空间分隔符）；Windows 路径不分大小写，同一个目录换种写法也要落到同一个名字上。
/// 用 `Local` 命名空间：别的登录会话是另一个用户，数据目录本来就是他自己的。
fn event_name(data_dir: &Path) -> String {
    let dir = data_dir.to_string_lossy().replace('\\', "/").to_lowercase();
    format!(r"Local\{APP_NAME_EN}-{dir}")
}

/// 应答事件名。`|` 不会出现在路径里，加在后面不会撞上另一个数据目录的占位名。
fn answer_name(claim: &str) -> String {
    format!("{claim}|answer")
}

/// 放行事件名，同应答事件名的规则。
fn released_name(claim: &str) -> String {
    format!("{claim}|released")
}

/// 占位；已被占着就唤醒先来者，等它应答或退出，最多等 `wait`。
fn claim_name(
    name: &str,
    wait: Duration,
    before_wake: impl FnOnce(),
) -> windows_core::Result<Claim> {
    match ask(name, before_wake)? {
        Asked::Free(instance) => Ok(Claim::First(instance)),
        Asked::Taken(waiting) => waiting.wait(wait),
    }
}

enum Asked {
    /// 没人占着，占到了。
    Free(Instance),
    /// 有人占着，已经唤醒了它。
    Taken(Waiting),
}

/// 已经唤醒先来者、等它应答或退出的后来者。
struct Waiting {
    name: String,
    answer: Answer,
    started: Instant,
}

fn ask(name: &str, before_wake: impl FnOnce()) -> windows_core::Result<Asked> {
    // 先于唤醒打开：先来者收到唤醒时，应答要落在后来者也拿着的这个对象上。
    let (answer, _) = open_event(&answer_name(name), true)?;
    let (released, _) = open_event(&released_name(name), true)?;
    let answer = Answer {
        answer: Arc::new(answer),
        released: Arc::new(released),
    };
    let (claim, existed) = open_event(name, false)?;
    if !existed {
        answer.clear_release()?;
        return Ok(Asked::Free(Instance {
            claim,
            answer,
            waited_for_exit: None,
        }));
    }
    // 先来者放行过就不清应答：先前在等的后来者可能还没读到它，不认放行事件的旧版本后来者也只看它。
    if !answer.is_released()? {
        answer.clear()?;
    }
    before_wake();
    // SAFETY: claim 是上面拿到的有效句柄
    unsafe { SetEvent(claim.0) }?;
    // 不拿着占位等（函数返回时 claim 随之关掉）：先来者退出时，只有所有句柄都关了系统才回收这个对象，
    // 后来者才占得到。
    Ok(Asked::Taken(Waiting {
        name: name.to_owned(),
        answer,
        started: Instant::now(),
    }))
}

impl Waiting {
    /// 只唤醒过那一次：不会应答的旧版本每收到一次唤醒都会把窗口抢到前台，反复唤醒就是一直抢焦点。
    fn wait(self, wait: Duration) -> windows_core::Result<Claim> {
        loop {
            let (claim, existed) = open_event(&self.name, false)?;
            if !existed {
                // 先来者退出之前放过了行（要拉起安装程序），或者另一个后来者接手后又退出了：都不再开窗口，
                // 刚占到的占位随返回放掉。
                if self.answer.is_set(Duration::ZERO)? {
                    return Ok(Claim::Forwarded);
                }
                // 其余还在等的后来者由这个进程的窗口兑现。
                self.answer.acknowledge();
                return Ok(Claim::First(Instance {
                    claim,
                    answer: self.answer,
                    waited_for_exit: Some(self.started.elapsed()),
                }));
            }
            drop(claim);
            if self.answer.is_set(POLL)? {
                return Ok(Claim::Forwarded);
            }
            if self.started.elapsed() >= wait {
                return Ok(Claim::Unanswered);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc;

    use super::*;

    /// 进程内的用例共用一个内核命名空间，名字带上进程号与用例名，并行跑、重复跑都不串。
    fn unique(test: &str) -> String {
        format!(r"Local\petalfall-test-{}-{test}", std::process::id())
    }

    /// 等得到应答的用例给足时限；等不到的用例只等这么久。
    const ENOUGH: Duration = Duration::from_secs(10);
    const BRIEF: Duration = Duration::from_millis(300);

    fn first(name: &str) -> Instance {
        match ask(name, || {}).unwrap() {
            Asked::Free(instance) => instance,
            Asked::Taken(_) => panic!("{name} 上不该已有启动器"),
        }
    }

    fn waiting(name: &str) -> Waiting {
        match ask(name, || {}).unwrap() {
            Asked::Taken(waiting) => waiting,
            Asked::Free(_) => panic!("{name} 上应已有启动器"),
        }
    }

    fn outcome(claim: Claim) -> &'static str {
        match claim {
            Claim::First(_) => "first",
            Claim::Forwarded => "forwarded",
            Claim::Unanswered => "unanswered",
        }
    }

    /// 起监听，每次唤醒报一次；`fronted` 是叫窗口的结果（窗口已关时为假）。
    fn listening(instance: Instance, fronted: bool) -> mpsc::Receiver<()> {
        let (tx, rx) = mpsc::channel();
        instance
            .listen(move || {
                tx.send(()).unwrap();
                fronted
            })
            .expect("起监听线程");
        rx
    }

    #[test]
    fn each_later_start_wakes_the_owner_once_and_leaves_on_its_answer() {
        let name = unique("wake");
        let woken = listening(first(&name), true);
        for _ in 0..3 {
            assert_eq!(
                outcome(claim_name(&name, ENOUGH, || {}).unwrap()),
                "forwarded"
            );
            woken
                .recv_timeout(Duration::from_secs(5))
                .expect("后来者要唤醒先来者");
        }
        assert!(
            woken.recv_timeout(Duration::from_millis(200)).is_err(),
            "事件自动复位，三次启动只醒三次"
        );
    }

    /// 后来者要交的内容在唤醒之前写好：先来者醒来就去读，晚一步它什么都读不到。没人占着时不必交。
    #[test]
    fn the_hand_over_is_written_before_the_owner_wakes_and_only_when_there_is_one() {
        let name = unique("content");
        let written = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let Claim::First(owner) = claim_name(&name, BRIEF, || panic!("没人占着时不该交")).unwrap()
        else {
            panic!("{name} 上不该已有启动器");
        };
        let (tx, seen) = mpsc::channel();
        let read = written.clone();
        owner
            .listen(move || {
                tx.send(read.load(std::sync::atomic::Ordering::SeqCst))
                    .unwrap();
                true
            })
            .expect("起监听线程");
        let claimed = claim_name(&name, ENOUGH, || {
            written.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        assert_eq!(outcome(claimed.unwrap()), "forwarded");
        assert!(seen.recv_timeout(Duration::from_secs(5)).unwrap());
    }

    /// 窗口还没建好时就有人双击第二下：唤醒留在事件上，开始监听时才生效，不能丢；后来者等到那时的应答再走。
    #[test]
    fn a_start_before_listening_is_answered_once_listening_begins() {
        let name = unique("early");
        let owner = first(&name);
        let later = waiting(&name);
        listening(owner, true)
            .recv_timeout(Duration::from_secs(5))
            .expect("开始监听时要收到之前的那次唤醒");
        assert_eq!(outcome(later.wait(ENOUGH).unwrap()), "forwarded");
    }

    /// 先来者正在退出、叫不到窗口：不应答，后来者等它退出（这里用 drop 代替）后自己占位，记下等了多久。
    /// 新占的事件是干净的，不带着先前那次唤醒。
    #[test]
    fn a_start_while_the_owner_exits_takes_over_once_it_is_gone() {
        let name = unique("exiting");
        let owner = first(&name);
        let later = waiting(&name);
        drop(owner);
        let Claim::First(successor) = later.wait(ENOUGH).unwrap() else {
            panic!("先来者退出后，后来者应接手");
        };
        assert!(successor.waited_for_exit().is_some(), "等过先来者退出");
        assert!(
            listening(successor, true)
                .recv_timeout(Duration::from_millis(200))
                .is_err(),
            "接手后不该带着给先来者的那次唤醒"
        );
    }

    /// 先来者退出时连点了两下：一个后来者接手，另一个由它的窗口兑现。接手的那个很快又被关掉，另一个也不该
    /// 再开一个窗口。删掉接手时的应答，第二个会在第一个退出后再接手一次。
    #[test]
    fn only_one_waiting_start_takes_over() {
        let name = unique("twice");
        let owner = first(&name);
        let one = waiting(&name);
        let other = waiting(&name);
        drop(owner);
        let Claim::First(successor) = one.wait(ENOUGH).unwrap() else {
            panic!("先来者退出后，先等的后来者应接手");
        };
        drop(successor);
        assert_eq!(outcome(other.wait(BRIEF).unwrap()), "forwarded");
    }

    /// 先来者退出时要拉起安装程序：先放走在等的后来者，再退出。后来者不能赶在安装程序之前占位。删掉占到之后
    /// 对应答的复查，这里后来者会接手。
    #[test]
    fn waiting_starts_leave_when_the_owner_hands_over_to_the_installer() {
        let name = unique("installer");
        let owner = first(&name);
        let later = waiting(&name);
        owner.answer().release_waiting();
        drop(owner);
        assert_eq!(outcome(later.wait(ENOUGH).unwrap()), "forwarded");
    }

    /// 先来者叫不到窗口、又一直不退出：后来者到时限就走，不和它同时用一份数据。等的这段时间只唤醒一次：
    /// 不会应答的旧版本每收到一次唤醒都会抢一次焦点。
    #[test]
    fn an_owner_that_neither_answers_nor_exits_is_woken_once_and_left_alone() {
        let name = unique("silent");
        let woken = listening(first(&name), false);
        assert_eq!(
            outcome(claim_name(&name, BRIEF, || {}).unwrap()),
            "unanswered"
        );
        woken
            .recv_timeout(Duration::from_secs(5))
            .expect("后来者要唤醒先来者");
        assert!(
            woken.recv_timeout(Duration::from_millis(200)).is_err(),
            "等应答期间不该反复唤醒"
        );
    }

    /// 上一个后来者收到后留着的应答不算数：先来者这回叫不到窗口，新来的后来者不能被旧应答打发走。
    #[test]
    fn a_stale_answer_does_not_send_a_later_start_away() {
        let name = unique("stale");
        let owner = first(&name);
        owner.answer().acknowledge();
        let _woken = listening(owner, false);
        assert_eq!(
            outcome(claim_name(&name, BRIEF, || {}).unwrap()),
            "unanswered"
        );
    }

    /// 先来者放行之后、退出之前又来了一个后来者：它不能清掉放行，先前在等的那个与它自己都要走，谁也不赶在安装
    /// 程序之前接手。清应答之前不看放行的话，先等的那个占到占位后读不到应答，就接手了。
    #[test]
    fn a_start_after_the_hand_over_does_not_undo_it_for_one_already_waiting() {
        let name = unique("handover-late");
        let owner = first(&name);
        let early = waiting(&name);
        owner.answer().release_waiting();
        let late = waiting(&name);
        assert!(
            wait_event(&early.answer.answer, Duration::ZERO).unwrap(),
            "后到的不清应答：不认放行事件的旧版本后来者只看它"
        );
        drop(owner);
        assert_eq!(outcome(early.wait(ENOUGH).unwrap()), "forwarded");
        assert_eq!(outcome(late.wait(ENOUGH).unwrap()), "forwarded");
    }

    /// 放行之后才到的后来者，先来者已叫不到窗口、也还没退出：它照样靠放行走，不等到时限。只看应答的话，它刚把
    /// 应答清掉，等不到就落成没人应答。
    #[test]
    fn a_start_after_the_hand_over_leaves_on_it_while_the_owner_is_still_exiting() {
        let name = unique("handover-exiting");
        let owner = first(&name);
        let answer = owner.answer();
        let _woken = listening(owner, false);
        answer.release_waiting();
        assert_eq!(
            outcome(claim_name(&name, BRIEF, || {}).unwrap()),
            "forwarded"
        );
    }

    /// 上一代先来者放行退出后，放行事件跟着还没走的后来者的句柄还在；新占到占位的进程清掉它，自己的后来者不被
    /// 上一代的放行打发走。
    #[test]
    fn a_new_owner_is_not_bound_by_the_previous_owners_hand_over() {
        let name = unique("handover-next");
        let owner = first(&name);
        let lingering = waiting(&name);
        owner.answer().release_waiting();
        drop(owner);
        let successor = first(&name);
        let _woken = listening(successor, false);
        assert_eq!(
            outcome(claim_name(&name, BRIEF, || {}).unwrap()),
            "unanswered"
        );
        drop(lingering);
    }

    #[test]
    fn other_data_dirs_are_left_alone() {
        let a = unique("dir-a");
        let b = unique("dir-b");
        let _first = first(&a);
        assert_eq!(
            outcome(claim_name(&b, BRIEF, || {}).unwrap()),
            "first",
            "别的数据目录不受影响"
        );
    }

    /// 进程退出（包括崩溃）时系统关掉句柄，这里用 drop 代替：占位跟着进程走，不留残留挡住下次启动。
    #[test]
    fn the_claim_ends_with_the_owner() {
        let name = unique("exit");
        drop(first(&name));
        let again = first(&name);
        assert_eq!(again.waited_for_exit(), None);
    }

    /// 后来者等先来者退出的时限要盖住退出收尾的各段时限之和，余下的留给 Tauri 自己的收尾与拉起安装程序。
    #[test]
    fn the_takeover_wait_covers_the_exit_path() {
        let exit_path = crate::commands::launch::EXIT_MARK_DEADLINE
            + crate::commands::crash_bisect::EXIT_STOP_DEADLINE
            + crate::commands::accounts::ROTATIONS_EXIT_DEADLINE
            + crate::exit::PLAY_RECORDS_DEADLINE
            + crate::window_state::EXIT_DEADLINE;
        assert!(
            TAKEOVER_WAIT >= exit_path + Duration::from_secs(5),
            "退出收尾最长 {exit_path:?}，等先来者退出只给 {TAKEOVER_WAIT:?}"
        );
    }

    #[test]
    fn the_name_identifies_the_directory_not_its_spelling() {
        let lower = event_name(&PathBuf::from(r"d:\games\petalfall"));
        let upper = event_name(&PathBuf::from(r"D:\Games\Petalfall"));
        let forward = event_name(&PathBuf::from("D:/Games/Petalfall"));
        assert_eq!(lower, upper);
        assert_eq!(lower, forward);
        assert_ne!(lower, event_name(&PathBuf::from(r"D:\Games\Other")));
        assert_eq!(
            lower.matches('\\').count(),
            1,
            "除了 Local 这个前缀不能再有反斜杠：{lower}"
        );
        assert!(lower.starts_with("Local\\"), "{lower}");
    }

    /// 不同版本靠同一个名字在同一个数据目录上互斥。拼法一变，新旧版本就互不排斥，会同时写同一份数据，
    /// 所以把整串钉成字面量：前缀、分隔符与应答、放行两个后缀都不能动。
    #[test]
    fn the_name_is_spelled_the_way_released_versions_spell_it() {
        let name = event_name(&PathBuf::from(r"D:\Games\Petalfall"));
        assert_eq!(name, r"Local\Petalfall-d:/games/petalfall");
        assert_eq!(
            answer_name(&name),
            r"Local\Petalfall-d:/games/petalfall|answer"
        );
        assert_eq!(
            released_name(&name),
            r"Local\Petalfall-d:/games/petalfall|released"
        );
    }

    /// 真正创建一次，确认这种名字系统收：中文路径与空格都常见，应答名多出的 `|` 也要收。
    #[test]
    fn real_data_dir_names_are_accepted_by_the_system() {
        let dir = format!(r"D:\游戏 目录\{}\Petalfall", std::process::id());
        let name = event_name(&PathBuf::from(dir));
        let _woken = listening(first(&name), true);
        assert_eq!(
            outcome(claim_name(&name, ENOUGH, || {}).unwrap()),
            "forwarded"
        );
    }
}
