//! 实例列表、状态与侧栏固定。

use super::*;

/// 实例里探测到的加载器。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LoaderDto {
    /// fabric / quilt / forge / neoforge / optifine / liteloader。
    pub kind: &'static str,
    pub version: Option<String>,
}

/// 未完成标记里记下的安装内容。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstallSpecDto {
    pub mc_version: String,
    pub loader: Option<String>,
    pub loader_version: Option<String>,
    /// 一起安装的 OptiFine 版本号（如 `HD_U_I6`），没装时为 null；补全照标记重装时界面拿它写任务详情。
    pub optifine: Option<String>,
}

/// 安装内容转给前端的形状；`use_template` 只在后端重装时用，不给前端。
pub(crate) fn install_spec_dto(spec: &InstallSpec) -> InstallSpecDto {
    InstallSpecDto {
        mc_version: spec.mc_version.clone(),
        loader: spec.loader.clone(),
        loader_version: spec.loader_version.clone(),
        optifine: spec.optifine.clone(),
    }
}

/// 版本 JSON 为什么用不了：种类加参数，句子由界面按语言写。`message` 是后端的中文原文，`cause` 是其中不含中文的
/// 那一层（解析器或系统给的原因），中文以外的语言拿它拼句子。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BrokenReasonDto {
    /// 目录里没有与实例同名的版本 JSON。
    MissingJson,
    /// 不是合法的 UTF-8 或 JSON。
    Parse { message: String, cause: String },
    /// 读盘出错。
    Unreadable {
        message: String,
        path: String,
        cause: String,
    },
}

impl From<&BrokenReason> for BrokenReasonDto {
    fn from(reason: &BrokenReason) -> Self {
        match reason {
            BrokenReason::MissingJson => Self::MissingJson,
            BrokenReason::Parse { message, cause } => Self::Parse {
                message: message.clone(),
                cause: cause.clone(),
            },
            BrokenReason::Unreadable(fault) => Self::Unreadable {
                message: fault.message.clone(),
                path: fault.path.display().to_string(),
                cause: fault.cause.clone(),
            },
        }
    }
}

/// 补全为什么修不好一个 broken 实例。界面按种类分支，句子由它与 `broken_reason` 拼出；对它发起补全时报的
/// `detail.reason` 带着同一个判定（[`RepairRefusalDto::Unrepairable`]）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UnrepairableDto {
    /// 版本 JSON 读盘出错，文件可能完好：放开占用或修好权限后重新扫描就读得出来；没有未完成标记的就此恢复，带着
    /// install 或 repair 标记的扫完还要再修复一次。
    Unreadable,
    /// 版本 JSON 缺失或损坏，又没有安装记录可照着重装。
    NoRecord {
        /// 把实例改成这个名字就能认出目录里的那份版本 JSON：只在目录里恰有一份名字对不上的版本 JSON、实例又改得成
        /// 那个名字时非空。
        rename_to: Option<String>,
    },
    /// 版本 JSON 缺失或损坏，记着当初安装内容的文件里，加载器又认不出来。
    UnknownLoader {
        /// marker（未完成标记）/ record（安装记录）。
        source: &'static str,
        /// 文件里写的加载器，原样。
        loader: String,
    },
    /// 整合包没有导入完。
    Modpack,
}

impl From<UnrepairableKind> for UnrepairableDto {
    fn from(kind: UnrepairableKind) -> Self {
        match kind {
            UnrepairableKind::Unreadable => Self::Unreadable,
            UnrepairableKind::NoRecord { rename_to } => Self::NoRecord { rename_to },
            UnrepairableKind::UnknownLoader(UnknownLoader { source, loader }) => {
                Self::UnknownLoader {
                    source: match source {
                        SpecSource::Marker => "marker",
                        SpecSource::Record => "record",
                    },
                    loader,
                }
            }
            UnrepairableKind::Modpack => Self::Modpack,
        }
    }
}

/// 补全或重新安装加载器为什么被拒（instance_failed 的 `detail.reason`）：种类加参数，句子由界面按语言写，中文原文在
/// 错误的 `message` 里。`loader` 都是加载器显示名。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RepairRefusalDto {
    /// 与实例列表的 `unrepairable`、`broken_reason` 同形状，句子也由两者拼出。
    Unrepairable {
        unrepairable: UnrepairableDto,
        /// 判定只看未完成标记、用不上版本 JSON 时为 null。
        broken_reason: Option<BrokenReasonDto>,
    },
    /// 装着外部安装器写进来的加载器，重新安装会把它丢掉。
    ExternalLoader { loader: &'static str },
    /// 一个加载器都没装。
    NoLoader,
    /// 读不出加载器的版本号。
    LoaderVersion { loader: &'static str },
    /// 读不出游戏版本号。
    GameVersion,
}

impl From<&RepairRefusal> for RepairRefusalDto {
    fn from(refusal: &RepairRefusal) -> Self {
        match refusal {
            RepairRefusal::Unrepairable { verdict, broken } => Self::Unrepairable {
                unrepairable: verdict.kind.clone().into(),
                broken_reason: broken.as_ref().map(BrokenReasonDto::from),
            },
            RepairRefusal::Loader(LoaderRefusal::External(kind)) => Self::ExternalLoader {
                loader: kind.as_str(),
            },
            RepairRefusal::Loader(LoaderRefusal::NotInstalled) => Self::NoLoader,
            RepairRefusal::Loader(LoaderRefusal::NoVersion(choice)) => Self::LoaderVersion {
                loader: choice.display_name(),
            },
            RepairRefusal::GameVersion => Self::GameVersion,
        }
    }
}

/// 未完成标记里记下的错误。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MarkerErrorDto {
    pub code: String,
    pub message: String,
    /// 只在 code 为 marker_unreadable 时有：`{ path, cause }`，标记文件与底层给的原因。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

/// 实例的未完成状态。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct IncompleteDto {
    /// install（新建没装完）/ repair（补全没做完）/ modpack（整合包没导入完）/ unknown（标记文件读不出来）。
    pub kind: &'static str,
    /// pending（进行中，或启动器在进行中被关掉）/ failed / cancelled / unknown。
    pub outcome: &'static str,
    /// 开始时刻（Unix 毫秒）。
    pub started_at: Option<u64>,
    pub spec: Option<InstallSpecDto>,
    /// 失败原因；标记读不出来时 code 为 marker_unreadable。
    pub error: Option<MarkerErrorDto>,
}

/// 实例所来自的整合包。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstanceModpackDto {
    /// modrinth / curseforge；从本地文件导入时为 null。
    pub platform: Option<Platform>,
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    /// 整合包自己的名字与版本（实例名可以被改成别的）。
    pub name: String,
    pub version: Option<String>,
}

/// 列表里的一个实例。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstanceDto {
    pub id: String,
    /// ready：版本 JSON 可用；broken：缺失或损坏，见 broken_reason。只说版本 JSON，安装写到一半时也是 ready：
    /// 判断能不能用要同时看 incomplete 为空。
    pub status: &'static str,
    pub broken_reason: Option<BrokenReasonDto>,
    /// 补全修不好的判定，只有 broken 且补全会被拒绝时非空，修得好的 broken 实例与 ready 实例为 null。版本 JSON
    /// 读不出来时一律非空：未完成标记是 modpack 的是 modpack，其余不论标记是不是 install、有没有安装记录都是
    /// unreadable。补全时再读一次，系统给的原因可能与列表那一次不同，两边只在这一段可能差开。
    pub unrepairable: Option<UnrepairableDto>,
    /// 原版版本号；识别不出或 broken 时为 null。
    pub mc_version: Option<String>,
    pub loaders: Vec<LoaderDto>,
    /// 版本 JSON 的 type（release / snapshot / old_beta / old_alpha）。
    pub release_type: Option<String>,
    pub is_release: bool,
    /// 需要的 Java 主版本；继承链断了或 broken 时为 null。
    pub java_major: Option<u32>,
    /// 支持哪些直达方式；继承链断了或 broken 时为 null。
    pub quick_play: Option<QuickPlaySupportDto>,
    /// 工作目录 mods/ 下的 Mod 文件数；broken、设置或工作目录读不出时为 null。
    pub mod_count: Option<u32>,
    /// 工作目录 saves/ 下的存档数（每个文件夹算一个）；何时为 null 同 mod_count。
    pub world_count: Option<u32>,
    /// 工作目录 resourcepacks/ 下的资源包数（文件夹与 .zip 文件各算一个，与实例内容里的资源包列表一一对应）；
    /// 何时为 null 同 mod_count。
    pub resource_pack_count: Option<u32>,
    /// 隔离的生效值；何时为 null 同 mod_count。
    pub isolated: Option<bool>,
    /// 名字是否落在启动时交给 Java 的路径上。是的话改名、复制不收 Java 读不了的字符，不是的话收，界面给提示。
    pub name_on_java_path: bool,
    pub description: Option<String>,
    pub cover: Option<String>,
    /// 封面方块用的玩家图片在材质协议 `/cover/` 下的取图键；没设、设置读不出或文件不见了为 null。
    pub cover_image: Option<String>,
    /// 封面方块图片的主色调（HSL 色相 0-359）；cover_image 为 null、图片太灰或是没记色调的旧版本导入的为 null，
    /// 此时卡面按 cover 的色调画。
    pub cover_image_hue: Option<u16>,
    /// 卡面背景：follow / art / texture / image；设置读不出时为 follow。
    pub background: CoverBackground,
    /// 卡面背景图片的取图键；何时为 null 同 cover_image。
    pub background_image: Option<String>,
    /// 实例设置里的最大内存 MB；null 为跟随全局（或设置读不出）。
    pub memory_mb: Option<u32>,
    /// 实例设置里的版本隔离（不是生效值，生效值见 isolated）；设置读不出时为 null。
    pub isolation: Option<IsolationOverride>,
    /// 实例设置文件读不出来的原因；此时 description、cover、memory_mb、isolation 为 null。
    pub settings_error: Option<FailureReason>,
    /// 从整合包导入的实例记下的整合包；不是整合包实例或记录读不出时为 null。
    pub modpack: Option<InstanceModpackDto>,
    /// 整合包记录读不出来的原因。
    pub modpack_error: Option<FailureReason>,
    /// 是否订阅了自托管签名整合包（实例 `.petalfall/pack-sync-signed.json` 存在）。
    pub signed_pack: bool,
    /// 最近一次崩溃的 Unix 毫秒；没崩溃过或记录读不出时为 null。
    pub last_crash_at: Option<u64>,
    /// 崩溃记录读不出来的原因。
    pub last_crash_error: Option<FailureReason>,
    pub incomplete: Option<IncompleteDto>,
    /// 实例目录的创建时刻（Unix 毫秒）；文件系统不记录或目录读不出时为 null。
    pub created_at: Option<u64>,
    /// 实例目录或工作目录读不出来的原因；此时 created_at 或 mod_count、world_count、resource_pack_count、
    /// isolated 为 null。
    pub dir_error: Option<FailureReason>,
    /// 实例此刻在做的事；空闲为 null。
    pub activity: Option<InstanceActivity>,
    /// 正以它为基底的实例（有几个时为最早占到的那个）；没有被别的实例当作基底时为 null。
    /// 非空时删除、改名、补全它会报 instance_busy。
    pub used_by: Option<String>,
    /// 继承链上此刻容不下基底占用的基底；非空时补全、重新安装加载器它会报 instance_busy。版本 JSON 用不了
    /// 的实例读不出链，补全也不占基底，为 null。
    pub base_busy: Option<BaseBusyDto>,
    /// 累计游玩分钟（向下取整）；没玩过为 0，游玩记录读不出时为 null。
    pub playtime_min: Option<u64>,
    /// 上次游玩结束的 Unix 毫秒；没玩过或游玩记录读不出时为 null。
    pub last_played_at: Option<u64>,
    /// 游玩记录读不出来的原因。
    pub play_error: Option<FailureReason>,
}

/// 挡着基底占用的基底：哪个版本、在做什么。形状与这时 `instance_busy` 的 detail 相同。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BaseBusyDto {
    pub id: String,
    pub activity: InstanceActivity,
}

/// 实例的版本支持哪些直达方式：进入存档（Quick Play，1.20 起）与加入服务器。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct QuickPlaySupportDto {
    pub singleplayer: bool,
    pub multiplayer: bool,
}

pub(crate) fn loader_kind_key(kind: LoaderKind) -> &'static str {
    match kind {
        LoaderKind::Fabric => "fabric",
        LoaderKind::Quilt => "quilt",
        LoaderKind::Forge => "forge",
        LoaderKind::NeoForge => "neoforge",
        LoaderKind::OptiFine => "optifine",
        LoaderKind::LiteLoader => "liteloader",
    }
}

pub(crate) fn incomplete_dto(marker: &Readable<IncompleteMarker, FileFault>) -> IncompleteDto {
    match marker {
        Readable::Read(marker) => {
            let (kind, spec) = match &marker.kind {
                IncompleteKind::Install { spec } => ("install", Some(install_spec_dto(spec))),
                IncompleteKind::Repair => ("repair", None),
                IncompleteKind::Modpack { .. } => ("modpack", None),
            };
            IncompleteDto {
                kind,
                outcome: match marker.outcome {
                    IncompleteOutcome::Pending => "pending",
                    IncompleteOutcome::Failed => "failed",
                    IncompleteOutcome::Cancelled => "cancelled",
                },
                started_at: Some(marker.started_at),
                spec,
                error: marker.error.as_ref().map(|e| MarkerErrorDto {
                    code: e.code.clone(),
                    message: e.message.clone(),
                    detail: None,
                }),
            }
        }
        Readable::Unreadable(fault) => IncompleteDto {
            kind: "unknown",
            outcome: "unknown",
            started_at: None,
            spec: None,
            error: Some(MarkerErrorDto {
                code: "marker_unreadable".to_owned(),
                message: fault.message.clone(),
                detail: Some(json!({
                    "path": fault.path.display().to_string(),
                    "cause": fault.cause,
                })),
            }),
        },
    }
}

pub(super) fn instance_dto(
    summary: InstanceSummary,
    activity: Option<InstanceActivity>,
    play: Readable<Option<&PlaySummary>>,
) -> InstanceDto {
    let (description, cover, background, memory_mb, isolation, settings_error) =
        match summary.settings {
            Readable::Read(settings) => (
                settings.description,
                settings.cover,
                settings.background,
                settings.memory_mb,
                Some(settings.isolation),
                None,
            ),
            Readable::Unreadable(error) => {
                (None, None, CoverBackground::Follow, None, None, Some(error))
            }
        };
    let (modpack, modpack_error) = match summary.modpack {
        Readable::Read(modpack) => (
            modpack.map(|m| InstanceModpackDto {
                platform: m.platform,
                project_id: m.project_id,
                version_id: m.version_id,
                name: m.name,
                version: m.version,
            }),
            None,
        ),
        Readable::Unreadable(error) => (None, Some(error)),
    };
    let (last_crash_at, last_crash_error) = match summary.last_crash_at {
        Readable::Read(at) => (at, None),
        Readable::Unreadable(error) => (None, Some(error)),
    };
    let (playtime_min, last_played_at, play_error) = match play {
        Readable::Read(play) => (
            Some(play.map_or(0, |p| p.playtime_min)),
            play.map(|p| p.last_played_at),
            None,
        ),
        Readable::Unreadable(error) => (None, None, Some(error)),
    };
    let mut dto = InstanceDto {
        id: summary.id,
        status: "ready",
        broken_reason: None,
        unrepairable: summary
            .unrepairable
            .map(|refused| UnrepairableDto::from(refused.kind)),
        mc_version: None,
        loaders: Vec::new(),
        release_type: None,
        is_release: false,
        java_major: None,
        quick_play: None,
        mod_count: None,
        world_count: None,
        resource_pack_count: None,
        isolated: None,
        name_on_java_path: summary.version.name_is_on_java_path(),
        description,
        cover,
        // 取图键要登记进材质服务，由 list_instances_with 补上；色调跟着取图键走，一起补
        cover_image: None,
        cover_image_hue: None,
        background,
        background_image: None,
        memory_mb,
        isolation,
        settings_error,
        modpack,
        modpack_error,
        signed_pack: summary.signed_pack,
        last_crash_at,
        last_crash_error,
        incomplete: summary.incomplete.as_ref().map(incomplete_dto),
        created_at: summary.created_at,
        dir_error: summary.dir_error,
        activity,
        used_by: None,
        base_busy: None,
        playtime_min,
        last_played_at,
        play_error,
    };
    match summary.version {
        InstanceVersion::Ready(ready) => {
            dto.mc_version = ready.mc_version;
            dto.loaders = ready
                .loaders
                .into_iter()
                .map(|l| LoaderDto {
                    kind: loader_kind_key(l.kind),
                    version: l.version,
                })
                .collect();
            dto.release_type = ready.release_type;
            dto.is_release = ready.is_release;
            dto.java_major = ready.java_major;
            dto.quick_play = ready.quick_play.map(|support| QuickPlaySupportDto {
                singleplayer: support.singleplayer,
                multiplayer: support.multiplayer,
            });
            dto.mod_count = ready.mod_count;
            dto.world_count = ready.world_count;
            dto.resource_pack_count = ready.resource_pack_count;
            dto.isolated = ready.isolated;
        }
        InstanceVersion::Broken(reason) => {
            dto.status = "broken";
            dto.broken_reason = Some(BrokenReasonDto::from(&reason));
        }
    }
    dto
}

/// 实例名里除 ASCII 外 Java 读得了的字符，按码点排，界面在输入时据此提示；什么字符都读得了时为 null。只随系统代码页
/// 变，改系统代码页要重启系统，界面启动时读一次。新建、导入、复制与改名落盘前照同一条规则再查一遍。
#[tauri::command]
pub async fn get_name_charset() -> Result<Option<String>, CommandError> {
    Ok(petalfall_core::command_line_charset())
}

/// 列出全部实例：版本、加载器、设置、未完成标记、Mod 文件数、创建时间与正在做的事一次给齐。
#[tauri::command]
pub async fn list_instances(
    facade: State<'_, Facade>,
    locks: State<'_, InstanceLocks>,
    textures: State<'_, TextureService>,
) -> Result<Vec<InstanceDto>, CommandError> {
    list_instances_with(&facade, &locks, &textures).await
}

pub(crate) async fn list_instances_with(
    facade: &Facade,
    locks: &InstanceLocks,
    textures: &TextureService,
) -> Result<Vec<InstanceDto>, CommandError> {
    let petalfall = facade.snapshot().await;
    let list = petalfall.list_instances().await.map_err(instance_error)?;
    // 游玩记录只是实例的附属信息：读不懂时每个实例带上原因，列表照常给出，界面写「读不到」而不是 0。
    let plays = match petalfall.play_summaries().await {
        Ok(plays) => Readable::Read(plays),
        Err(err) => {
            let reason = FailureReason::from(&err);
            tracing::warn!(error = %reason, "游玩记录读不出来");
            Readable::Unreadable(reason)
        }
    };
    // 列的是快照这个游戏目录里的实例：别的目录里同名实例的占用不算它的。
    let locks = locks.in_dir(petalfall.game_dir());
    Ok(list
        .into_iter()
        .map(|summary| {
            let (activity, used_by) = locks.occupancy(&summary.id);
            let base_busy = match &summary.version {
                InstanceVersion::Ready(ready) => locks.blocking_base(&ready.bases),
                InstanceVersion::Broken(_) => None,
            };
            let play = match &plays {
                Readable::Read(plays) => Readable::Read(plays.get(&summary.id)),
                Readable::Unreadable(reason) => Readable::Unreadable(reason.clone()),
            };
            let (cover_image, cover_image_hue, background_image) = match &summary.settings {
                Readable::Read(settings) => {
                    let cover_image =
                        cover_image_key(textures, &summary, settings.cover_image.as_deref());
                    // 图片文件不见了时卡面画回 cover，色调也回到 cover 的
                    let hue = cover_image.as_ref().and(settings.cover_image_hue);
                    (
                        cover_image,
                        hue,
                        cover_image_key(textures, &summary, settings.background_image.as_deref()),
                    )
                }
                Readable::Unreadable(_) => (None, None, None),
            };
            InstanceDto {
                used_by,
                base_busy,
                cover_image,
                cover_image_hue,
                background_image,
                ..instance_dto(summary, activity, play)
            }
        })
        .collect())
}

/// 测试里列实例用的材质服务：列实例只往里登记路径、不写缓存目录，给一个不存在的目录即可。
#[cfg(test)]
pub(crate) fn test_textures() -> TextureService {
    TextureService::new(
        PathBuf::from("unused-cache"),
        petalfall_base::http::build_client().expect("测试用 HTTP 客户端构建失败"),
    )
}

/// 设置里引用的卡面图片：文件在就登记给材质协议、返回取图键；不在时记 warn 并给 null，卡面回落。
pub(super) fn cover_image_key(
    textures: &TextureService,
    summary: &InstanceSummary,
    file: Option<&str>,
) -> Option<String> {
    let path = petalfall_core::cover_image_dir(&summary.dir).join(file?);
    if path.is_file() {
        Some(textures.register_cover(&path))
    } else {
        tracing::warn!(id = %summary.id, path = %path.display(), "设置里引用的卡面图片不见了，卡面回落");
        None
    }
}

// ---------------------------------------------------------------- 侧栏固定

/// 侧栏固定的实例（按顺序），已不存在或不在实例库里的不返回。确认已不在游戏目录里的固定项顺带从配置里去掉并落盘，
/// 否则之后新建或导入的同名实例一出现就是固定的；游戏目录这一刻读不到时照常报错，配置不动（规则见
/// `Petalfall::read_sidebar_pins`）。
#[tauri::command]
pub async fn get_sidebar_pins(facade: State<'_, Facade>) -> Result<Vec<String>, CommandError> {
    get_sidebar_pins_with(&facade).await
}

pub(crate) async fn get_sidebar_pins_with(facade: &Facade) -> Result<Vec<String>, CommandError> {
    let pins = facade
        .snapshot()
        .await
        .read_sidebar_pins()
        .await
        .map_err(instance_error)?;
    if !pins.gone.is_empty() {
        let pruned = facade
            .update_if_changed(|petalfall| petalfall.prune_sidebar_pins(&pins))
            .await?;
        if pruned {
            tracing::info!(gone = ?pins.gone, "侧栏固定里已不在游戏目录里的实例从配置里去掉了");
        } else {
            tracing::debug!(gone = ?pins.gone, "读完之后固定列表或游戏目录变了，这次不去掉");
        }
    }
    Ok(pins.shown)
}

/// 整份设置侧栏固定列表并落盘，返回写下的列表。超过 5 个、重复或含不存在的实例报 `invalid_argument`，
/// detail.reason 为 too_many / duplicate / not_found，detail.id 为出问题的实例。校验完、写入前切换了游戏目录报
/// `game_dir_changed`，什么都不写。
#[tauri::command]
pub async fn set_sidebar_pins(
    pins: Vec<String>,
    facade: State<'_, Facade>,
) -> Result<Vec<String>, CommandError> {
    set_sidebar_pins_with(&facade, pins).await
}

pub(crate) async fn set_sidebar_pins_with(
    facade: &Facade,
    pins: Vec<String>,
) -> Result<Vec<String>, CommandError> {
    let snapshot = facade.snapshot().await;
    write_sidebar_pins(facade, &snapshot, pins).await
}

/// 在快照 `snapshot` 上校验 `pins`，再写进门面。校验扫的是快照那一刻的游戏目录，这期间切换了目录的话，这份列表说的是
/// 原目录里的实例，照样写进来就成了新目录的固定，新目录原来的固定被冲掉，所以写入时核对（[`ensure_checked_game_dir`]）。
pub(super) async fn write_sidebar_pins(
    facade: &Facade,
    snapshot: &Petalfall,
    pins: Vec<String>,
) -> Result<Vec<String>, CommandError> {
    snapshot
        .validate_sidebar_pins(&pins)
        .await
        .map_err(instance_error)?;
    let checked_in = snapshot.game_dir();
    facade
        .update(|petalfall| {
            ensure_checked_game_dir(petalfall, checked_in)?;
            petalfall.set_sidebar_pins(pins.clone());
            Ok::<_, CommandError>(())
        })
        .await?;
    Ok(pins)
}

/// 在快照上校验过的配置写入，换进门面之前的核对：校验时的游戏目录 `checked_in` 此刻已不是当前目录就报
/// `game_dir_changed`（detail 同任务命令的核对），什么都不写。切换目录之后前端会重读，照当前目录再操作一次就能成。
pub(super) fn ensure_checked_game_dir(
    petalfall: &Petalfall,
    checked_in: &Path,
) -> Result<(), CommandError> {
    let current = petalfall.game_dir();
    if same_path(checked_in, current) {
        return Ok(());
    }
    Err(CommandError::new(
        code::GAME_DIR_CHANGED,
        format!(
            "游戏目录已切换（原为 {}，当前为 {}）。本次更改未保存，请在当前目录中重新操作",
            checked_in.display(),
            current.display()
        ),
    )
    .with_detail(json!({
        "expected": checked_in.display().to_string(),
        "current": current.display().to_string(),
    })))
}

/// 新建或导入把实例 `name` 建在了游戏目录 `game_dir` 里：去掉配置在那个目录名下与它同名的旧固定（见
/// `Petalfall::forget_namesake_pins`），否则在落樱之外删掉的同名旧实例的固定落到新实例上，它一出现就是固定的。
///
/// 只在实例目录确实由这次建出来之后调用：建目录成功说明游戏目录读得到、名字下原本什么都没有。游戏目录这一刻读不到时建目录
/// 先失败，固定不动。在任务结束时清而不是一建好就清：安装途中前端可能把手里还留着的那一项随整组固定写回来。
///
/// 落盘失败只记日志：实例本身已经建好，返回给前端的是新建或导入本身的结局，固定没去掉的后果只是新实例显示为已固定。
pub(crate) async fn drop_namesake_pins(
    facade: &Facade,
    game_dir: &Path,
    name: &str,
    task_id: &str,
) {
    match facade
        .update_if_changed(|petalfall| petalfall.forget_namesake_pins(name, game_dir))
        .await
    {
        Ok(true) => tracing::info!(task_id, name, "配置里与新实例同名的旧固定去掉了"),
        Ok(false) => {}
        Err(err) => tracing::error!(
            task_id,
            name,
            error = %petalfall_base::error_with_causes(&err),
            "新实例已建好，配置里与它同名的旧固定没能去掉"
        ),
    }
}
