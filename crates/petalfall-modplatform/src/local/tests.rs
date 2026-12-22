use super::*;
use std::io::Write;

// 大多数用例与实例的加载器无关：以下两个遮住同名的正式函数，按默认的描述文件读。
async fn scan_mods_dir(dir: impl AsRef<Path>) -> Result<Vec<InstalledMod>> {
    scan_mods_dir_cached(dir, None).await
}

async fn scan_mods_dir_cached(
    dir: impl AsRef<Path>,
    cache_path: Option<&Path>,
) -> Result<Vec<InstalledMod>> {
    super::scan_mods_dir_cached(dir, cache_path, ForgeDescriptor::default()).await
}

/// 用给定条目写一个（deflate 压缩的）jar，读时会走真正的解压路径。
fn build_jar(path: &Path, entries: &[(&str, &[u8])]) {
    let file = std::fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

#[tokio::test]
async fn parses_fabric_mod_json() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("sodium.jar");
    // 原始 str + as_bytes：byte-string 字面量不允许非 ASCII，这里描述含中文。
    let descriptor = r#"{
            "schemaVersion": 1,
            "id": "sodium",
            "version": "0.5.3",
            "name": "Sodium",
            "description": "渲染优化",
            "authors": ["jellysquid3", {"name": "IMS"}],
            "depends": {
                "fabricloader": ">=0.14.0",
                "minecraft": "~1.20.1",
                "java": ">=17"
            }
        }"#
    .as_bytes();
    build_jar(&jar, &[("fabric.mod.json", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
    assert_eq!(meta.mod_id, "sodium");
    assert_eq!(meta.name.as_deref(), Some("Sodium"));
    assert_eq!(meta.version.as_deref(), Some("0.5.3"));
    assert_eq!(meta.authors, vec!["jellysquid3", "IMS"]);
    assert_eq!(meta.loader, ModLoader::Fabric);
    assert_eq!(meta.format, MetadataFormat::Fabric);
    // BTreeMap 保证字典序，扫描结果稳定。
    assert_eq!(meta.depends, vec!["fabricloader", "java", "minecraft"]);
    assert_eq!(meta.minecraft_version.as_deref(), Some("~1.20.1"));
}

#[tokio::test]
async fn fabric_minecraft_constraint_array_joins_as_or() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("multi.jar");
    let descriptor = br#"{
            "id": "multi",
            "depends": {"minecraft": ["1.20.1", "1.20.2"]}
        }"#;
    build_jar(&jar, &[("fabric.mod.json", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.minecraft_version.as_deref(), Some("1.20.1 || 1.20.2"));
    assert_eq!(meta.depends, vec!["minecraft"]);
}

#[tokio::test]
async fn fabric_without_depends_yields_empty_declarations() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("bare.jar");
    build_jar(&jar, &[("fabric.mod.json", br#"{"id":"bare"}"#)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert!(meta.depends.is_empty());
    assert_eq!(meta.minecraft_version, None);
}

#[tokio::test]
async fn parses_forge_mods_toml() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("jei.jar");
    let descriptor = r#"modLoader="javafml"
loaderVersion="[47,)"
license="MIT"

[[mods]]
modId="jei"
version="15.2.0.27"
displayName="Just Enough Items"
authors="mezz"
description="物品查看"

[[dependencies.jei]]
modId="forge"
mandatory=true
versionRange="[47,)"
ordering="NONE"
side="BOTH"

[[dependencies.jei]]
modId="minecraft"
mandatory=true
versionRange="[1.20.1,1.20.2)"

[[dependencies.jei]]
modId="patchouli"
mandatory=false
versionRange="[1.4,)"
"#
    .as_bytes();
    build_jar(&jar, &[("META-INF/mods.toml", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
    assert_eq!(meta.mod_id, "jei");
    assert_eq!(meta.name.as_deref(), Some("Just Enough Items"));
    assert_eq!(meta.version.as_deref(), Some("15.2.0.27"));
    assert_eq!(meta.authors, vec!["mezz"]);
    assert_eq!(meta.loader, ModLoader::Forge);
    assert_eq!(meta.format, MetadataFormat::ForgeToml);
    // mandatory=false 的 patchouli 不进依赖列表，声明顺序保持原样。
    assert_eq!(meta.depends, vec!["forge", "minecraft"]);
    assert_eq!(meta.minecraft_version.as_deref(), Some("[1.20.1,1.20.2)"));
}

#[tokio::test]
async fn neoforge_dependency_type_supersedes_mandatory() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("modern.jar");
    let descriptor = br#"modLoader="javafml"
loaderVersion="[1,)"
license="MIT"

[[mods]]
modId="modern"
version="1.0.0"

[[dependencies.modern]]
modId="neoforge"
type="required"
versionRange="[21.1.0,)"

[[dependencies.modern]]
modId="minecraft"
type="required"
versionRange="[1.21.1,1.22)"

[[dependencies.modern]]
modId="jade"
type="optional"

[[dependencies.modern]]
modId="optifine"
type="incompatible"

[[dependencies.modern]]
modId="fallbackdep"
versionRange="[1,)"
"#;
    build_jar(&jar, &[("META-INF/neoforge.mods.toml", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.loader, ModLoader::NeoForge);
    // type=optional / incompatible 都不算必需；两者都没写时按 NeoForge 默认值 required 收下。
    assert_eq!(meta.depends, vec!["neoforge", "minecraft", "fallbackdep"]);
    assert_eq!(meta.minecraft_version.as_deref(), Some("[1.21.1,1.22)"));
}

/// DragonRise: Reforge 的 Forge 版 jar 就是这样：mods.toml 完好，另带一份没展开占位符的 NeoForge 模板。
#[tokio::test]
async fn unexpanded_neoforge_template_falls_back_to_mods_toml() {
    let template = br#"modLoader = "javafml"
loaderVersion = "[4,)"
license = "${mod_license}"

[[mods]]
modId = "${mod_id}"
version = "${mod_version}"

[[dependencies.${mod_id}]]
modId = "neoforge"
mandatory = true
versionRange = "${neo_version_range}"
"#;
    let forge = br#"modLoader = "javafml"
loaderVersion = "[47,)"
license = "MIT"

[[mods]]
modId = "dragonrise_reforge"
version = "1.5.1-20261113"
displayName = "DragonRise:Reforge"

[[dependencies."dragonrise_reforge"]]
modId = "superbwarfare"
mandatory = true
versionRange = "[0.8.9,)"
"#;
    let dir = tempfile::tempdir().unwrap();
    let both = dir.path().join("both.jar");
    build_jar(
        &both,
        &[
            (NEOFORGE_DESCRIPTOR, template as &[u8]),
            (FORGE_DESCRIPTOR, forge),
        ],
    );

    let meta = parse_mod_metadata(&both).await.unwrap().unwrap();
    assert_eq!(meta.mod_id, "dragonrise_reforge");
    assert_eq!(meta.name.as_deref(), Some("DragonRise:Reforge"));
    assert_eq!(meta.version.as_deref(), Some("1.5.1-20261113"));
    assert_eq!(meta.loader, ModLoader::Forge);
    assert_eq!(meta.format, MetadataFormat::ForgeToml);
    assert_eq!(meta.depends, vec!["superbwarfare"]);

    // 没有 mods.toml 可读时仍按描述文件损坏报出来。
    let alone = dir.path().join("alone.jar");
    build_jar(&alone, &[(NEOFORGE_DESCRIPTOR, template as &[u8])]);
    let error = parse_mod_metadata(&alone).await.unwrap_err();
    assert!(matches!(error, Error::Toml { .. }), "{error:?}");
}

/// 两份描述文件都带的 jar 按实例的加载器取，内嵌的也一样；要看的那份是空文件时取另一份。
#[tokio::test]
async fn the_descriptor_of_the_instance_loader_is_preferred() {
    let toml = |id: &str, requires: &str| {
        format!(
            "modLoader=\"javafml\"\nloaderVersion=\"*\"\n[[mods]]\nmodId=\"{id}\"\n[[dependencies.{id}]]\nmodId=\"{requires}\"\n"
        )
    };
    let inner = jar_bytes(&[
        (
            FORGE_DESCRIPTOR,
            toml("inner_forge", "minecraft").as_bytes(),
        ),
        (
            NEOFORGE_DESCRIPTOR,
            toml("inner_neo", "minecraft").as_bytes(),
        ),
    ]);
    let dir = tempfile::tempdir().unwrap();
    build_jar(
        &dir.path().join("both.jar"),
        &[
            (FORGE_DESCRIPTOR, toml("both", "curios").as_bytes()),
            (NEOFORGE_DESCRIPTOR, toml("both", "accessories").as_bytes()),
            (JARJAR_METADATA, br#"{"jars":[{"path":"inner.jar"}]}"#),
            ("inner.jar", &inner),
        ],
    );
    build_jar(
        &dir.path().join("stub.jar"),
        &[
            (FORGE_DESCRIPTOR, b""),
            (NEOFORGE_DESCRIPTOR, toml("stub", "minecraft").as_bytes()),
        ],
    );

    for (descriptor, loader, requires, inner) in [
        (
            ForgeDescriptor::ModsToml,
            ModLoader::Forge,
            "curios",
            "inner_forge",
        ),
        (
            ForgeDescriptor::NeoForgeModsToml,
            ModLoader::NeoForge,
            "accessories",
            "inner_neo",
        ),
    ] {
        let mods = super::scan_mods_dir(dir.path(), descriptor).await.unwrap();
        let both = mods[0].metadata.as_ref().unwrap();
        assert_eq!(both.loader, loader);
        assert_eq!(both.requires, vec![requirement(requires, None)]);
        assert_eq!(both.nested[0].mod_id, inner);
        assert_eq!(mods[1].metadata.as_ref().unwrap().mod_id, "stub");
    }
}

/// 缓存按描述文件区分：两份都带的 jar 换了加载器要重读，只有一份的照常命中。
#[tokio::test]
async fn cache_reparses_only_jars_with_both_descriptors_for_another_loader() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    build_jar(
        &dir.path().join("both.jar"),
        &[
            (FORGE_DESCRIPTOR, b"[[mods]]\nmodId=\"from_forge\"\n"),
            (NEOFORGE_DESCRIPTOR, b"[[mods]]\nmodId=\"from_neoforge\"\n"),
        ],
    );
    build_jar(
        &dir.path().join("single.jar"),
        &[(FORGE_DESCRIPTOR, b"[[mods]]\nmodId=\"single\"\n")],
    );
    let ids = async |descriptor| -> Vec<String> {
        super::scan_mods_dir_cached(dir.path(), Some(&cache), descriptor)
            .await
            .unwrap()
            .into_iter()
            .map(|item| item.metadata.unwrap().mod_id)
            .collect()
    };
    assert_eq!(
        ids(ForgeDescriptor::ModsToml).await,
        ["from_forge", "single"]
    );

    // 在缓存里给 single.jar 改个名：之后读到这个名字，说明它没有重读。
    let text = std::fs::read_to_string(&cache).unwrap();
    std::fs::write(&cache, text.replace("\"single\"", "\"cached\"")).unwrap();
    assert_eq!(
        ids(ForgeDescriptor::NeoForgeModsToml).await,
        ["from_neoforge", "cached"]
    );
}

#[tokio::test]
async fn toml_empty_version_range_is_not_reported_as_constraint() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("anyver.jar");
    let descriptor = br#"modLoader="javafml"
loaderVersion="[1,)"
license="MIT"

[[mods]]
modId="anyver"

[[dependencies.anyver]]
modId="minecraft"
type="required"
versionRange=""
"#;
    build_jar(&jar, &[("META-INF/neoforge.mods.toml", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.depends, vec!["minecraft"]);
    // 空区间等于「任意版本」，不能当成一条真实约束报出去。
    assert_eq!(meta.minecraft_version, None);
}

#[tokio::test]
async fn toml_dependencies_of_other_mods_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("twin.jar");
    // 一个 jar 里两个 mod：只有主 mod（首个 [[mods]]）的依赖组算数。
    // 含中文，用原始 str + as_bytes（byte-string 字面量不允许非 ASCII）。
    let descriptor = r#"modLoader="javafml"
loaderVersion="[1,)"
license="MIT"

[[mods]]
modId="primary"

[[mods]]
modId="secondary"

[[dependencies.primary]]
modId="forge"
mandatory=true
versionRange="[47,)"

[[dependencies.secondary]]
modId="不该被收进来"
mandatory=true
"#
    .as_bytes();
    build_jar(&jar, &[("META-INF/mods.toml", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.mod_id, "primary");
    assert_eq!(meta.depends, vec!["forge"]);
    // 首个之外的 [[mods]] 由同一个 jar 提供。
    assert_eq!(meta.provides, vec!["secondary"]);
}

/// Ars Énergistique 的写法：依赖直接写成 `[[dependencies]]`，不带 Mod id。
#[tokio::test]
async fn toml_dependencies_without_an_owner_belong_to_the_main_mod() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("arseng.jar");
    build_jar(
            &jar,
            &[(
                NEOFORGE_DESCRIPTOR,
                b"modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\n[[mods]]\nmodId=\"arseng\"\nversion=\"2.1.1-beta\"\n[[dependencies]]\nmodId=\"ae2\"\nversionRange=\"[19,)\"\n[[dependencies]]\nmodId=\"ars_nouveau\"\nversionRange=\"[5.2,)\"\n",
            )],
        );

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.mod_id, "arseng");
    assert_eq!(meta.version.as_deref(), Some("2.1.1-beta"));
    assert_eq!(
        meta.requires,
        vec![
            requirement("ae2", Some("[19,)")),
            requirement("ars_nouveau", Some("[5.2,)")),
        ]
    );
}

#[tokio::test]
async fn toml_mod_loader_is_kept_unless_the_loader_ships_it() {
    let dir = tempfile::tempdir().unwrap();
    // Inventory Profiles Next 的写法：只在文件头写语言加载器，依赖表里没有 kotlinforforge。
    let kotlin = dir.path().join("inventoryprofilesnext.jar");
    build_jar(
            &kotlin,
            &[(
                "META-INF/mods.toml",
                b"modLoader=\"kotlinforforge\"\nloaderVersion=\"[4,)\"\n[[mods]]\nmodId=\"inventoryprofilesnext\"\n",
            )],
        );
    let java = dir.path().join("plain.jar");
    build_jar(
        &java,
        &[(
            "META-INF/neoforge.mods.toml",
            b"modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\n[[mods]]\nmodId=\"plain\"\n",
        )],
    );

    let meta = parse_mod_metadata(&kotlin).await.unwrap().unwrap();
    assert_eq!(meta.language_loader.as_deref(), Some("kotlinforforge"));
    assert!(meta.requires.is_empty());
    let meta = parse_mod_metadata(&java).await.unwrap().unwrap();
    assert_eq!(meta.language_loader, None);
}

/// authors 写成 TOML 数组的 Forge 模组（architectury 打包出来的都是这样，
/// 整合包里的 DistantHorizons 就是真实样本）。
///
/// 断言刻意不止看 authors：这个字段类型对不上时 serde 会让整份文件反序列化失败，
/// 于是 modId / 版本 / 描述 / 依赖全部一起丢，模组在列表里只剩一个裸文件名。
/// 把整份元数据都钉住，才是这条回归真正要守的东西。
#[tokio::test]
async fn parses_forge_mods_toml_with_array_authors() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("distanthorizons.jar");
    let descriptor = r#"modLoader = "javafml"
loaderVersion = "*"
license = "LGPL"

[[mods]]
    modId = "distanthorizons"
    version = "2.4.5-b"
    displayName = "Distant Horizons"
    authors = ["James Seibel", " Leonardo Amato ", "", "coolGi"]
    description = "远景渲染"

[[dependencies.distanthorizons]]
    modId = "forge"
    mandatory = true
    versionRange = "[0,)"

[[dependencies.distanthorizons]]
    modId = "minecraft"
    mandatory = true
    versionRange = "[1.20, 1.20.1,)"

[[dependencies.distanthorizons]]
    modId = "oculus"
    mandatory = false
    versionRange = "[1.8.0,)"
"#
    .as_bytes();
    build_jar(&jar, &[("META-INF/mods.toml", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
    assert_eq!(meta.mod_id, "distanthorizons");
    assert_eq!(meta.name.as_deref(), Some("Distant Horizons"));
    assert_eq!(meta.version.as_deref(), Some("2.4.5-b"));
    assert_eq!(meta.description.as_deref(), Some("远景渲染"));
    // 首尾空白剪掉、空串丢掉；已经分好的条目不再按逗号二次切分。
    assert_eq!(
        meta.authors,
        vec!["James Seibel", "Leonardo Amato", "coolGi"]
    );
    assert_eq!(meta.minecraft_version.as_deref(), Some("[1.20, 1.20.1,)"));
    // oculus 是 mandatory=false，不该进必需依赖。
    assert_eq!(meta.depends, vec!["forge", "minecraft"]);
    assert_eq!(meta.loader, ModLoader::Forge);
    assert_eq!(meta.format, MetadataFormat::ForgeToml);
}

/// 数组元素自带逗号时按一个人算，不再切开——与字符串形态的逗号语义刻意不同。
#[tokio::test]
async fn array_authors_keep_commas_inside_one_entry() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("comma.jar");
    let descriptor = br#"modLoader="javafml"
loaderVersion="*"

[[mods]]
modId="comma"
authors=["Doe, John", "Ada"]
"#;
    build_jar(&jar, &[("META-INF/mods.toml", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
    assert_eq!(meta.authors, vec!["Doe, John", "Ada"]);
}

#[tokio::test]
async fn parses_neoforge_mods_toml_with_multiple_authors() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("jade.jar");
    let descriptor = br#"modLoader="javafml"
loaderVersion="[1,)"
license="MIT"

[[mods]]
modId="jade"
version="11.6.0"
displayName="Jade"
authors="Snownee, TrainGuys"
"#;
    build_jar(&jar, &[("META-INF/neoforge.mods.toml", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
    assert_eq!(meta.mod_id, "jade");
    assert_eq!(meta.name.as_deref(), Some("Jade"));
    assert_eq!(meta.version.as_deref(), Some("11.6.0"));
    assert_eq!(meta.authors, vec!["Snownee", "TrainGuys"]);
    assert_eq!(meta.loader, ModLoader::NeoForge);
    assert_eq!(meta.format, MetadataFormat::NeoForgeToml);
}

#[tokio::test]
async fn parses_quilt_mod_json() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("quiltmod.jar");
    let descriptor = r#"{
            "schema_version": 1,
            "quilt_loader": {
                "group": "com.example",
                "id": "example_mod",
                "version": "1.2.3",
                "metadata": {
                    "name": "Example Mod",
                    "description": "示例模组",
                    "contributors": {"Alice": "Owner", "Bob": ["Author"]}
                },
                "depends": [
                    "quilt_base",
                    {"id": "quilt_loader", "versions": ">=0.17.0"},
                    {"id": "minecraft", "versions": ">=1.20.1"},
                    {"id": "jade", "versions": "*", "optional": true}
                ]
            }
        }"#
    .as_bytes();
    build_jar(&jar, &[("quilt.mod.json", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
    assert_eq!(meta.mod_id, "example_mod");
    assert_eq!(meta.name.as_deref(), Some("Example Mod"));
    assert_eq!(meta.version.as_deref(), Some("1.2.3"));
    assert_eq!(meta.description.as_deref(), Some("示例模组"));
    assert_eq!(meta.authors, vec!["Alice", "Bob"]);
    assert_eq!(meta.loader, ModLoader::Quilt);
    assert_eq!(meta.format, MetadataFormat::QuiltModJson);
    // optional 的 jade 被跳过，裸串与详细对象都收下。
    assert_eq!(
        meta.depends,
        vec!["quilt_base", "quilt_loader", "minecraft"]
    );
    assert_eq!(meta.minecraft_version.as_deref(), Some(">=1.20.1"));
}

#[tokio::test]
async fn quilt_handles_group_prefixed_ids_and_nested_alternatives() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("nested.jar");
    let descriptor = br#"{
            "quilt_loader": {
                "group": "com.example",
                "id": "nested",
                "version": "0.1.0",
                "depends": [
                    [{"id": "org.quiltmc:quilt_base"}, "fabric"],
                    {"id": "com.mojang:minecraft", "versions": {"any": [">=1.20", "<1.21"]}}
                ]
            }
        }"#;
    build_jar(&jar, &[("quilt.mod.json", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    // 嵌套「任选其一」组被拉平，id 原样保留（含 maven group 前缀）。
    assert_eq!(
        meta.depends,
        vec!["org.quiltmc:quilt_base", "fabric", "com.mojang:minecraft"]
    );
    // 带 group 前缀也能认出是 minecraft，但 {any:[...]} 对象压不成一句话，不编。
    assert_eq!(meta.minecraft_version, None);
    assert_eq!(meta.name, None);
    assert!(meta.authors.is_empty());
    // 必需依赖去掉 group 前缀；「任选其一」的组装了哪个都行，不逐个当成必需。
    assert_eq!(
        meta.requires,
        vec![ModRequirement {
            id: "minecraft".to_owned(),
            version: None,
        }]
    );
}

#[tokio::test]
async fn quilt_descriptor_wins_over_fabric_compat_shim() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("dual.jar");
    build_jar(
        &jar,
        &[
            (
                "fabric.mod.json",
                br#"{"id":"dual_fabric","name":"Dual"}"# as &[u8],
            ),
            (
                "quilt.mod.json",
                br#"{"quilt_loader":{"group":"com.example","id":"dual","version":"1.0.0"}}"#,
            ),
        ],
    );

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.mod_id, "dual");
    assert_eq!(meta.loader, ModLoader::Quilt);
    assert_eq!(meta.format, MetadataFormat::QuiltModJson);
}

#[test]
fn old_metadata_json_without_new_fields_still_loads() {
    // 卷宗/缓存里可能躺着新增字段之前写下的数据，serde default 必须兜住。
    let legacy = serde_json::json!({
        "mod_id": "sodium",
        "name": "Sodium",
        "version": "0.5.3",
        "description": null,
        "authors": ["jellysquid3"],
        "loader": "fabric",
        "format": "fabric"
    });
    let meta: ModMetadata = serde_json::from_value(legacy).unwrap();
    assert_eq!(meta.mod_id, "sodium");
    assert!(meta.depends.is_empty());
    assert_eq!(meta.minecraft_version, None);
    assert_eq!(meta.icon, None);
    assert_eq!(meta.format, MetadataFormat::Fabric);
}

#[tokio::test]
async fn fabric_icon_path_and_sized_map_are_both_read() {
    let dir = tempfile::tempdir().unwrap();
    let single = dir.path().join("single.jar");
    build_jar(
        &single,
        &[(
            "fabric.mod.json",
            br#"{"id":"single","icon":"assets/single/icon.png"}"#,
        )],
    );
    let meta = parse_mod_metadata(&single).await.unwrap().unwrap();
    assert_eq!(meta.icon.as_deref(), Some("assets/single/icon.png"));

    // 映射形态取数字尺寸最大的那张；数字比较而不是字典序（"128" 在字典序里小于 "64"）。
    let sized = dir.path().join("sized.jar");
    build_jar(
        &sized,
        &[(
            "fabric.mod.json",
            br#"{"id":"sized","icon":{"64":"a/64.png","128":"/a/128.png","16":"a/16.png"}}"#,
        )],
    );
    let meta = parse_mod_metadata(&sized).await.unwrap().unwrap();
    assert_eq!(meta.icon.as_deref(), Some("a/128.png"));

    let blank = dir.path().join("blank.jar");
    build_jar(
        &blank,
        &[("fabric.mod.json", br#"{"id":"blank","icon":"  "}"#)],
    );
    assert_eq!(
        parse_mod_metadata(&blank).await.unwrap().unwrap().icon,
        None
    );
}

#[tokio::test]
async fn quilt_and_toml_icons_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let quilt = dir.path().join("q.jar");
    build_jar(
        &quilt,
        &[(
            "quilt.mod.json",
            br#"{"quilt_loader":{"id":"q","metadata":{"icon":"./assets/q/icon.png"}}}"#,
        )],
    );
    assert_eq!(
        parse_mod_metadata(&quilt)
            .await
            .unwrap()
            .unwrap()
            .icon
            .as_deref(),
        Some("assets/q/icon.png")
    );

    let forge = dir.path().join("f.jar");
    build_jar(
            &forge,
            &[(
                "META-INF/mods.toml",
                b"modLoader=\"javafml\"\nloaderVersion=\"*\"\n[[mods]]\nmodId=\"f\"\nlogoFile=\"f_logo.png\"\n",
            )],
        );
    assert_eq!(
        parse_mod_metadata(&forge)
            .await
            .unwrap()
            .unwrap()
            .icon
            .as_deref(),
        Some("f_logo.png")
    );
}

#[tokio::test]
async fn read_jar_entry_returns_bytes_none_for_missing_and_non_zip() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("icon.jar");
    build_jar(&jar, &[("assets/x/icon.png", b"\x89PNGfake")]);
    assert_eq!(
        read_jar_entry(&jar, "assets/x/icon.png").await.unwrap(),
        Some(b"\x89PNGfake".to_vec())
    );
    assert_eq!(
        read_jar_entry(&jar, "assets/x/none.png").await.unwrap(),
        None
    );

    let not_zip = dir.path().join("plain.jar");
    std::fs::write(&not_zip, b"plain").unwrap();
    assert_eq!(read_jar_entry(&not_zip, "a.png").await.unwrap(), None);

    // jar 本身不存在是真实 IO 故障，不能伪装成「没有图标」。
    let missing = dir.path().join("ghost.jar");
    assert!(matches!(
        read_jar_entry(&missing, "a.png").await.unwrap_err(),
        Error::Base(petalfall_base::Error::Io { .. })
    ));
}

#[test]
fn unix_millis_keeps_sign_for_times_before_epoch() {
    let epoch = std::time::UNIX_EPOCH;
    assert_eq!(unix_millis(epoch), 0);
    assert_eq!(
        unix_millis(epoch + std::time::Duration::from_millis(1_500)),
        1_500
    );
    assert_eq!(
        unix_millis(epoch - std::time::Duration::from_millis(1_500)),
        -1_500
    );
}

#[tokio::test]
async fn jar_without_descriptor_yields_none() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("nolib.jar");
    build_jar(&jar, &[("com/example/Lib.class", b"not-metadata")]);
    assert!(parse_mod_metadata(&jar).await.unwrap().is_none());
}

#[tokio::test]
async fn non_zip_file_yields_none() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("garbage.jar");
    tokio::fs::write(&jar, b"this is not a zip").await.unwrap();
    assert!(parse_mod_metadata(&jar).await.unwrap().is_none());
}

#[tokio::test]
async fn malformed_fabric_descriptor_errors() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("broken.jar");
    build_jar(&jar, &[("fabric.mod.json", b"{ this is not json ")]);
    let err = parse_mod_metadata(&jar).await.unwrap_err();
    assert!(matches!(err, Error::Json { .. }));
}

/// 三段 description 取自真实 Mod：源码或 gradle.properties 里写的是合法的 `\n`，构建时展开成了
/// 真换行，jar 里的 fabric.mod.json 因此带裸换行，Fabric Loader 照常加载。
#[tokio::test]
async fn scan_reads_real_descriptors_with_raw_newlines() {
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        (
            "BetterGrassify.jar",
            "bettergrass",
            "Gamers can finally touch grass!?\nOptiFine's Fancy and Fast better grass for \
                 Fabric!",
        ),
        (
            "entity_model_features.jar",
            "entity_model_features",
            "This is an expansion of the ETF mod, it adds support for OptiFine format Custom \
                 Entity Model (CEM) resource packs.\nWhile still allowing you to disable this to \
                 use a different model mod :)",
        ),
        (
            "entity_texture_features.jar",
            "entity_texture_features",
            "Adds support for resource-pack driven features for entity textures including \
                 some OptiFine features\nSupports OptiFine:\n - Random & Custom textures\n - \
                 Emissive textures\nWith more features such as:\n - Blinking textures\n - Player \
                 Skin support",
        ),
    ];
    for (file_name, id, description) in cases {
        // description 不做 JSON 转义：字符串里的换行写进文件就是裸字节，与 jar 里的形态一致。
        let descriptor = format!(
            r#"{{
  "schemaVersion": 1,
  "id": "{id}",
  "version": "1.0.0",
  "description": "{description}",
  "authors": [{{"name": "Traben", "contact": {{"homepage": "https://example.invalid"}}}}],
  "depends": {{"minecraft": ">=1.21"}}
}}"#
        );
        build_jar(
            &dir.path().join(file_name),
            &[("fabric.mod.json", descriptor.as_bytes())],
        );
    }

    let mods = scan_mods_dir(dir.path()).await.unwrap();

    assert_eq!(mods.len(), cases.len());
    for ((file_name, id, description), listed) in cases.iter().zip(&mods) {
        assert_eq!(listed.file_name, *file_name);
        let meta = listed
            .metadata
            .as_ref()
            .expect("Loader 能加载就不该无元数据");
        assert_eq!(meta.mod_id, *id);
        assert_eq!(meta.description.as_deref(), Some(*description));
        // description 之后的字段也读到了，说明裸换行没有打乱后面的解析。
        assert_eq!(meta.authors, vec!["Traben"]);
        assert_eq!(meta.minecraft_version.as_deref(), Some(">=1.21"));
    }
}

#[tokio::test]
async fn quilt_description_with_raw_newline_parses() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("multiline.jar");
    let descriptor = r#"{
            "quilt_loader": {
                "id": "multiline",
                "version": "1.0.0",
                "metadata": {
                    "name": "Multiline",
                    "description": "第一行
第二行"
                },
                "depends": [{"id": "minecraft", "versions": ">=1.21"}]
            }
        }"#
    .as_bytes();
    build_jar(&jar, &[("quilt.mod.json", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().expect("应有元数据");
    assert_eq!(meta.mod_id, "multiline");
    assert_eq!(meta.description.as_deref(), Some("第一行\n第二行"));
    assert_eq!(meta.minecraft_version.as_deref(), Some(">=1.21"));
}

/// 解析一份描述文件，`literal` 是 description 两个引号之间的原始内容，返回解析出的值。
fn description_of_literal(literal: &str) -> Option<String> {
    let descriptor = format!(r#"{{"id":"probe","description":"{literal}","name":"after"}}"#);
    let meta = parse_fabric_metadata(descriptor.as_bytes(), Path::new("probe.jar"))
        .unwrap_or_else(|error| panic!("{literal:?} 应当能解析: {error}"))
        .expect("应有元数据")
        .metadata;
    // 字符串之后的字段还读得到，才说明字符串的边界没有判错。
    assert_eq!(meta.name.as_deref(), Some("after"));
    meta.description
}

#[test]
fn string_lexing_matches_loader_tolerance() {
    let cases = [
        ("回车换行", "a\r\nb", "a\r\nb"),
        ("制表符", "a\tb", "a\tb"),
        ("多字节字符紧贴裸换行", "落樱\n花瓣", "落樱\n花瓣"),
        ("单引号转义", r"It\'s", "It's"),
        ("反斜杠接换行", "a\\\nb", "a\nb"),
        ("转义的反斜杠后是裸换行", "a\\\\\nb", "a\\\nb"),
        (
            "转义的引号后是裸换行",
            "say \\\"hi\\\"\ndone",
            "say \"hi\"\ndone",
        ),
        ("合法转义原样解读", "a\\nb\\tc\\u00e9\\/", "a\nb\tcé/"),
    ];
    for (label, literal, expected) in cases {
        assert_eq!(
            description_of_literal(literal).as_deref(),
            Some(expected),
            "{label}"
        );
    }
}

#[test]
fn every_control_character_survives_as_its_own_value() {
    for code in 0x00..=0x1F_u8 {
        let control = char::from(code);
        let expected = format!("a{control}b");
        assert_eq!(
            description_of_literal(&expected).as_deref(),
            Some(expected.as_str()),
            "控制字符 U+{code:04X}"
        );
    }
}

/// 随机拼出带各种裸字节与转义的字符串，解析结果必须逐字等于拼接时记下的值。种子固定，失败可复现。
#[test]
fn randomized_string_literals_round_trip() {
    let fragments = [
        ("\n", "\n"),
        ("\r\n", "\r\n"),
        ("\t", "\t"),
        ("\u{1}", "\u{1}"),
        ("\\\\", "\\"),
        ("\\\"", "\""),
        ("\\'", "'"),
        ("\\\n", "\n"),
        ("\\n", "\n"),
        ("\\u0041", "A"),
        ("落", "落"),
        ("a", "a"),
        ("{", "{"),
        ("//", "//"),
    ];
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move |bound: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % u64::try_from(bound).unwrap()).unwrap()
    };
    for _ in 0..500 {
        let mut literal = String::new();
        let mut expected = String::new();
        for _ in 0..next(40) {
            let (raw, value) = fragments[next(fragments.len())];
            literal.push_str(raw);
            expected.push_str(value);
        }
        assert_eq!(
            description_of_literal(&literal).as_deref(),
            Some(expected.as_str()),
            "{literal:?}"
        );
    }
}

#[test]
fn leading_bom_is_skipped_once_like_the_loader() {
    let meta = parse_fabric_metadata(b"\xEF\xBB\xBF{\"id\":\"bom\"}", Path::new("bom.jar"))
        .unwrap()
        .expect("应有元数据")
        .metadata;
    assert_eq!(meta.mod_id, "bom");
}

/// 容忍只放到 Loader 也放行的那几处：这些写法 Loader 同样拒绝，字段也照旧严格，一律是 JSON 错误。
#[test]
fn everything_else_stays_strict() {
    let cases: [(&str, &[u8]); 16] = [
        ("尾逗号", br#"{"id":"x",}"#),
        ("块注释", b"{\"id\":\"x\" /* c */}"),
        ("行注释", b"{\"id\":\"x\" // c\n}"),
        ("单引号串", br"{'id':'x'}"),
        ("无引号键", br#"{id:"x"}"#),
        ("字符串外的控制字符", b"{\"id\":\"x\"\x01}"),
        ("未闭合的字符串", b"{\"id\":\"x"),
        ("反斜杠收尾", b"{\"id\":\"x\\"),
        ("未知转义", br#"{"id":"\q"}"#),
        ("反斜杠接制表符", b"{\"id\":\"a\\\tb\"}"),
        ("反斜杠接回车", b"{\"id\":\"a\\\rb\"}"),
        ("残缺的 unicode 转义", br#"{"id":"\u12"}"#),
        ("两个 BOM", b"\xEF\xBB\xBF\xEF\xBB\xBF{\"id\":\"x\"}"),
        ("缺 id", b"{\"description\":\"a\nb\"}"),
        ("id 类型不对", br#"{"id":1}"#),
        (
            "description 类型不对",
            b"{\"id\":\"x\",\"description\":[\"a\nb\"]}",
        ),
    ];
    for (label, descriptor) in cases {
        let outcome = parse_fabric_metadata(descriptor, Path::new("strict.jar"));
        assert!(
            matches!(outcome, Err(Error::Json { .. })),
            "{label}: {outcome:?}"
        );
    }
}

#[tokio::test]
async fn scan_detects_enabled_and_disabled_and_skips_non_jar() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path();
    build_jar(
        &mods.join("sodium.jar"),
        &[("fabric.mod.json", br#"{"id":"sodium","name":"Sodium"}"#)],
    );
    build_jar(
        &mods.join("lithium.jar.disabled"),
        &[("fabric.mod.json", br#"{"id":"lithium","name":"Lithium"}"#)],
    );
    tokio::fs::write(mods.join("readme.txt"), b"hi")
        .await
        .unwrap();

    let scanned = scan_mods_dir(mods).await.unwrap();
    assert_eq!(scanned.len(), 2);
    // 大小随目录枚举一并带出，与磁盘上的真实字节数一致。
    assert_eq!(
        scanned[1].size,
        std::fs::metadata(mods.join("sodium.jar")).unwrap().len()
    );
    assert!(scanned[1].size > 0);
    // 按文件名排序：lithium.jar.disabled 在 sodium.jar 前。
    assert_eq!(scanned[0].file_name, "lithium.jar.disabled");
    assert!(!scanned[0].enabled);
    assert_eq!(scanned[0].metadata.as_ref().unwrap().mod_id, "lithium");
    assert_eq!(scanned[1].file_name, "sodium.jar");
    assert!(scanned[1].enabled);
}

#[tokio::test]
async fn disable_then_enable_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("sodium.jar");
    build_jar(&jar, &[("fabric.mod.json", br#"{"id":"sodium"}"#)]);

    let disabled = disable_mod(&jar).await.unwrap();
    assert_eq!(disabled.file_name().unwrap(), "sodium.jar.disabled");
    assert!(!tokio::fs::try_exists(&jar).await.unwrap());
    assert!(tokio::fs::try_exists(&disabled).await.unwrap());

    let enabled = enable_mod(&disabled).await.unwrap();
    assert_eq!(enabled, jar);
    assert!(tokio::fs::try_exists(&jar).await.unwrap());
}

#[tokio::test]
async fn enabling_already_enabled_is_noop() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("sodium.jar");
    build_jar(&jar, &[("fabric.mod.json", br#"{"id":"sodium"}"#)]);
    let same = enable_mod(&jar).await.unwrap();
    assert_eq!(same, jar);
}

#[tokio::test]
async fn disable_conflict_when_target_exists() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("sodium.jar");
    let disabled = dir.path().join("sodium.jar.disabled");
    build_jar(&jar, &[("fabric.mod.json", br#"{"id":"sodium"}"#)]);
    build_jar(&disabled, &[("fabric.mod.json", br#"{"id":"sodium"}"#)]);

    let err = disable_mod(&jar).await.unwrap_err();
    match err {
        Error::ModStateConflict { path } => {
            assert_eq!(path.file_name().unwrap(), "sodium.jar.disabled")
        }
        other => panic!("期望 ModStateConflict，得到 {other:?}"),
    }
    // 原文件仍在（未被覆盖）。
    assert!(tokio::fs::try_exists(&jar).await.unwrap());
}

// ===== 元数据缓存 =====

/// 把 jar 的内容换成另一个 mod id，并强制改掉修改时间，模拟「玩家换了个版本」。
///
/// 直接写 mtime 而不是 sleep：判据是毫秒级的，靠等待既慢又会在快盘上偶发同毫秒。
fn rewrite_jar_with_mtime(path: &Path, mod_id: &str, mtime: std::time::SystemTime) {
    build_jar(
        path,
        &[(
            "fabric.mod.json",
            format!(r#"{{"id":"{mod_id}"}}"#).as_bytes(),
        )],
    );
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(mtime).unwrap();
}

fn epoch_plus(secs: u64) -> std::time::SystemTime {
    std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)
}

#[tokio::test]
async fn cache_file_is_written_and_reused_without_reopening_jars() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    let jar = dir.path().join("sodium.jar");
    rewrite_jar_with_mtime(&jar, "sodium", epoch_plus(1_000));

    let first = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].metadata.as_ref().unwrap().mod_id, "sodium");
    assert!(cache.exists(), "首轮扫描必须落下缓存文件");

    // 把 jar 替换成一个根本打不开的空文件，但保持大小与 mtime 不变——判据没变就该吃缓存。
    // 若缓存失效，这里只会得到 metadata: None，断言立刻挂掉。
    let stamp = std::fs::metadata(&jar).unwrap();
    let (size, mtime) = (stamp.len(), stamp.modified().unwrap());
    std::fs::write(&jar, vec![0_u8; size as usize]).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&jar)
        .unwrap()
        .set_modified(mtime)
        .unwrap();

    let second = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();
    assert_eq!(
        second[0].metadata.as_ref().unwrap().mod_id,
        "sodium",
        "判据未变时必须复用缓存，而不是重开 zip"
    );
}

#[tokio::test]
async fn cache_misses_when_mtime_changes() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    let jar = dir.path().join("mod.jar");

    rewrite_jar_with_mtime(&jar, "before", epoch_plus(1_000));
    let first = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();
    assert_eq!(first[0].metadata.as_ref().unwrap().mod_id, "before");

    // 同一个文件名，换内容也换修改时间：必须重新解析，读出新的 mod id。
    rewrite_jar_with_mtime(&jar, "after", epoch_plus(2_000));
    let second = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();
    assert_eq!(
        second[0].metadata.as_ref().unwrap().mod_id,
        "after",
        "修改时间变了就必须重新解析，不能吃旧缓存"
    );
}

#[tokio::test]
async fn cache_drops_entries_for_deleted_jars() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    let keep = dir.path().join("keep.jar");
    let gone = dir.path().join("gone.jar");
    rewrite_jar_with_mtime(&keep, "keep", epoch_plus(1_000));
    rewrite_jar_with_mtime(&gone, "gone", epoch_plus(1_000));

    scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();
    std::fs::remove_file(&gone).unwrap();
    let after = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();
    assert_eq!(after.len(), 1);

    let persisted: ModMetadataCache =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert!(
        persisted.entries.contains_key("keep.jar"),
        "还在的 jar 必须留在缓存里"
    );
    assert!(
        !persisted.entries.contains_key("gone.jar"),
        "已删除的 jar 不该继续占着缓存"
    );
}

#[tokio::test]
async fn corrupt_cache_falls_back_to_full_parse() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    std::fs::write(&cache, b"{ this is not json").unwrap();
    let jar = dir.path().join("mod.jar");
    rewrite_jar_with_mtime(&jar, "sodium", epoch_plus(1_000));

    let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();
    assert_eq!(
        mods[0].metadata.as_ref().unwrap().mod_id,
        "sodium",
        "缓存损坏只该退化成全量重解析，不该让整份列表报错"
    );
    // 坏缓存已被本轮结果覆盖。
    let rebuilt: ModMetadataCache =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert!(rebuilt.entries.contains_key("mod.jar"));
    assert_eq!(rebuilt.schema, CACHE_SCHEMA);
}

#[tokio::test]
async fn cache_with_stale_schema_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    let jar = dir.path().join("mod.jar");
    rewrite_jar_with_mtime(&jar, "fresh", epoch_plus(1_000));
    let meta = std::fs::metadata(&jar).unwrap();
    // 判据与磁盘完全一致、但格式版本过期的缓存：内容必须被无视，否则会读出缓存里的旧 mod id。
    let stale = serde_json::json!({
        "schema": 0,
        "entries": {
            "mod.jar": {
                "stamp": {"size": meta.len(), "mtime_ms": 1_000_000},
                "metadata": {
                    "mod_id": "stale", "name": null, "version": null, "description": null,
                    "authors": [], "loader": "fabric", "format": "fabric"
                }
            }
        }
    });
    std::fs::write(&cache, serde_json::to_vec(&stale).unwrap()).unwrap();

    let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();
    assert_eq!(mods[0].metadata.as_ref().unwrap().mod_id, "fresh");
}

/// 严格解析时代把带裸换行的 jar 判成无元数据缓存了下来。jar 没变，判据就一直命中，
/// 放宽解析后已有用户的这些 Mod 只能靠缓存版本作废才读得出来。
#[tokio::test]
async fn parse_failure_cached_before_tolerance_is_reparsed() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    let jar = dir.path().join("emf.jar");
    build_jar(
        &jar,
        &[(
            "fabric.mod.json",
            b"{\"id\":\"entity_model_features\",\"description\":\"a\nb\"}",
        )],
    );
    std::fs::File::options()
        .write(true)
        .open(&jar)
        .unwrap()
        .set_modified(epoch_plus(1_000))
        .unwrap();
    // schema 写死成放宽之前的 1，不引用常量：这个用例保护的就是这次版本提升。
    let legacy = serde_json::json!({
        "schema": 1,
        "entries": {
            "emf.jar": {
                "stamp": {"size": std::fs::metadata(&jar).unwrap().len(), "mtime_ms": 1_000_000},
                "metadata": null
            }
        }
    });
    std::fs::write(&cache, serde_json::to_vec(&legacy).unwrap()).unwrap();

    let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();

    let meta = mods[0]
        .metadata
        .as_ref()
        .expect("旧缓存里的失败结果不能再命中");
    assert_eq!(meta.mod_id, "entity_model_features");
    assert_eq!(meta.description.as_deref(), Some("a\nb"));
    let persisted: ModMetadataCache =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert_eq!(persisted.schema, CACHE_SCHEMA);
    assert!(persisted.entries["emf.jar"].metadata.is_some());
}

/// 文件一时打不开（被别的程序独占）：本轮按无元数据列出，但不写进缓存，下一轮重新解析。
#[cfg(windows)]
#[tokio::test]
async fn transient_open_failure_is_not_cached_and_retried_next_scan() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    rewrite_jar_with_mtime(&dir.path().join("ok.jar"), "ok", epoch_plus(1_000));
    let locked = dir.path().join("locked.jar");
    rewrite_jar_with_mtime(&locked, "locked", epoch_plus(1_000));

    // 不放行任何共享：扫描时的打开以共享冲突失败，正是杀毒或别的启动器占着文件时的样子。
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&locked)
        .unwrap();
    let first = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].file_name, "locked.jar");
    assert!(first[0].metadata.is_none(), "打不开的这一轮按无元数据列出");
    assert_eq!(first[1].metadata.as_ref().unwrap().mod_id, "ok");
    let persisted: ModMetadataCache =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert!(persisted.entries.contains_key("ok.jar"));
    assert!(
        !persisted.entries.contains_key("locked.jar"),
        "瞬时的读盘失败不能当成「没有元数据」缓存下来"
    );

    drop(held);
    let second = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();
    assert_eq!(
        second[0].metadata.as_ref().unwrap().mod_id,
        "locked",
        "文件能打开之后的下一轮必须重新解析"
    );
    let persisted: ModMetadataCache =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert_eq!(
        persisted.entries["locked.jar"]
            .metadata
            .as_ref()
            .map(|m| m.mod_id.as_str()),
        Some("locked")
    );
}

/// 描述文件本身坏了（同一份字节每次都解析失败）：照旧缓存成「无元数据」，不每轮都重开 zip。
#[tokio::test]
async fn deterministic_descriptor_corruption_is_still_cached() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    let broken = dir.path().join("broken.jar");
    build_jar(&broken, &[("fabric.mod.json", b"{ this is not json ")]);
    std::fs::File::options()
        .write(true)
        .open(&broken)
        .unwrap()
        .set_modified(epoch_plus(1_000))
        .unwrap();

    let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();
    assert!(mods[0].metadata.is_none());
    let persisted: ModMetadataCache =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    let entry = persisted
        .entries
        .get("broken.jar")
        .expect("描述文件损坏是确定性的结果，应当缓存");
    assert_eq!(entry.metadata, None);
    assert_eq!(entry.stamp.size, std::fs::metadata(&broken).unwrap().len());
    assert_eq!(entry.stamp.mtime_ms, 1_000_000);
}

/// 描述文件里夹着不是 UTF-8 的字节（GBK 写的简介）：坏字节换成替换字符，其余照常读出。
#[tokio::test]
async fn descriptors_with_undecodable_bytes_are_still_read() {
    let dir = tempfile::tempdir().unwrap();
    let toml = dir.path().join("catburger.jar");
    build_jar(
            &toml,
            &[(
                FORGE_DESCRIPTOR,
                b"modLoader=\"javafml\"\n[[mods]]\nmodId=\"catburger\"\nversion=\"1.0.6\"\ndescription=\"a \xd6\xd0\"\n[[dependencies.catburger]]\nmodId=\"geckolib\"\nmandatory=true\n",
            )],
        );
    let meta = parse_mod_metadata(&toml).await.unwrap().unwrap();
    assert_eq!(meta.mod_id, "catburger");
    assert_eq!(meta.version.as_deref(), Some("1.0.6"));
    assert_eq!(meta.description.as_deref(), Some("a \u{FFFD}\u{FFFD}"));
    assert_eq!(meta.requires, vec![requirement("geckolib", None)]);

    let json = dir.path().join("fabric.jar");
    build_jar(
        &json,
        &[(
            FABRIC_DESCRIPTOR,
            b"{\"id\":\"burger\",\"description\":\"a \xd6\xd0\"}",
        )],
    );
    let meta = parse_mod_metadata(&json).await.unwrap().unwrap();
    assert_eq!(meta.mod_id, "burger");
    assert_eq!(meta.description.as_deref(), Some("a \u{FFFD}\u{FFFD}"));
}

#[test]
fn only_os_level_read_failures_count_as_transient() {
    let io = |kind: std::io::ErrorKind| std::io::Error::new(kind, "x");
    let open = |kind| {
        Error::Base(petalfall_base::Error::Io {
            path: PathBuf::from("a.jar"),
            source: io(kind),
        })
    };
    let zip_io = |kind| Error::Zip {
        path: PathBuf::from("a.jar"),
        source: Box::new(zip::result::ZipError::Io(io(kind))),
    };
    // 打不开、读到一半被拒：换个时机可能就好。
    assert!(is_transient_read_failure(&open(
        std::io::ErrorKind::PermissionDenied
    )));
    assert!(is_transient_read_failure(&open(
        std::io::ErrorKind::NotFound
    )));
    assert!(is_transient_read_failure(&zip_io(
        std::io::ErrorKind::PermissionDenied
    )));
    assert!(is_transient_read_failure(&zip_io(
        std::io::ErrorKind::Other
    )));
    // 校验和不对、压缩流损坏、文件被截断：同一份字节每次都一样。
    assert!(!is_transient_read_failure(&zip_io(
        std::io::ErrorKind::InvalidData
    )));
    assert!(!is_transient_read_failure(&zip_io(
        std::io::ErrorKind::InvalidInput
    )));
    assert!(!is_transient_read_failure(&zip_io(
        std::io::ErrorKind::UnexpectedEof
    )));
    assert!(!is_transient_read_failure(&Error::Zip {
        path: PathBuf::from("a.jar"),
        source: Box::new(zip::result::ZipError::UnsupportedArchive("x")),
    }));
    let json = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
    assert!(!is_transient_read_failure(&Error::Json {
        context: "a.jar".to_owned(),
        source: json,
    }));
}

#[tokio::test]
async fn concurrent_scan_keeps_order_and_isolates_broken_jars() {
    let dir = tempfile::tempdir().unwrap();
    // 数量刻意超过并发窗口上限，逼出「回收一个补一个」那条补位路径。
    for index in 0..40 {
        let path = dir.path().join(format!("mod{index:02}.jar"));
        build_jar(
            &path,
            &[(
                "fabric.mod.json",
                format!(r#"{{"id":"mod{index:02}"}}"#).as_bytes(),
            )],
        );
    }
    // 一个根本不是 zip 的文件：它该被列出来且 metadata 为 None，而不是让整轮扫描失败。
    std::fs::write(dir.path().join("broken.jar"), b"not a zip at all").unwrap();

    let mods = scan_mods_dir_cached(dir.path(), None).await.unwrap();
    assert_eq!(mods.len(), 41);

    let names: Vec<&str> = mods.iter().map(|m| m.file_name.as_str()).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(names, sorted, "并发解析后顺序仍必须按文件名稳定排列");

    let broken = mods.iter().find(|m| m.file_name == "broken.jar").unwrap();
    assert!(broken.metadata.is_none(), "坏 jar 按无元数据列出");
    assert_eq!(
        mods.iter().filter(|m| m.metadata.is_some()).count(),
        40,
        "其余 40 个必须都解析成功，不能被那个坏文件带偏"
    );
    // 逐条核对身份，确保并发回收时没有把结果串到别的下标上。
    for index in 0..40 {
        let name = format!("mod{index:02}.jar");
        let item = mods.iter().find(|m| m.file_name == name).unwrap();
        assert_eq!(
            item.metadata.as_ref().unwrap().mod_id,
            format!("mod{index:02}"),
            "{name} 的元数据被串到了别的 jar 上"
        );
    }
}

// ===== 依赖声明、provides 与内嵌 jar =====

/// 在内存里写一个 jar，返回它的字节，用来放进外层 jar 当内嵌 jar。
fn jar_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, data) in entries {
        zip.start_file(*name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn fabric_jar(id: &str, version: &str, jars: &[&str]) -> Vec<u8> {
    let jars: Vec<serde_json::Value> = jars
        .iter()
        .map(|file| serde_json::json!({ "file": file }))
        .collect();
    let descriptor = serde_json::json!({ "id": id, "version": version, "jars": jars });
    jar_bytes(&[(
        "fabric.mod.json",
        serde_json::to_vec(&descriptor).unwrap().as_slice(),
    )])
}

fn requirement(id: &str, version: Option<&str>) -> ModRequirement {
    ModRequirement {
        id: id.to_owned(),
        version: version.map(str::to_owned),
    }
}

fn nested(path: &str, mod_id: &str, version: Option<&str>, provides: &[&str]) -> NestedMod {
    NestedMod {
        path: path.to_owned(),
        mod_id: mod_id.to_owned(),
        version: version.map(str::to_owned),
        provides: provides.iter().map(|id| (*id).to_owned()).collect(),
    }
}

#[tokio::test]
async fn fabric_reads_requires_provides_and_nested_jars() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("fabric-api.jar");
    let base = fabric_jar("fabric-api-base", "0.4.31", &[]);
    let networking = jar_bytes(&[(
            "fabric.mod.json",
            br#"{"id":"fabric-networking-api-v1","version":"1.3.11","provides":["fabric-networking-v0"]}"#,
        )]);
    let descriptor = br#"{
            "id": "fabric-api",
            "version": "0.92.2+1.20.1",
            "provides": ["fabric"],
            "depends": {"fabricloader": ">=0.14.22", "minecraft": ["1.20.1", "1.20.2"]},
            "jars": [
                {"file": "META-INF/jars/fabric-api-base.jar"},
                {"file": "/META-INF/jars/fabric-networking-api-v1.jar"}
            ]
        }"#;
    build_jar(
        &jar,
        &[
            ("fabric.mod.json", descriptor),
            ("META-INF/jars/fabric-api-base.jar", &base),
            ("META-INF/jars/fabric-networking-api-v1.jar", &networking),
        ],
    );

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.provides, vec!["fabric"]);
    assert_eq!(
        meta.requires,
        vec![
            requirement("fabricloader", Some(">=0.14.22")),
            requirement("minecraft", Some("1.20.1 || 1.20.2")),
        ]
    );
    assert_eq!(
        meta.nested,
        vec![
            nested(
                "META-INF/jars/fabric-api-base.jar",
                "fabric-api-base",
                Some("0.4.31"),
                &[]
            ),
            nested(
                "META-INF/jars/fabric-networking-api-v1.jar",
                "fabric-networking-api-v1",
                Some("1.3.11"),
                &["fabric-networking-v0"]
            ),
        ]
    );
}

#[tokio::test]
async fn quilt_reads_both_provides_forms_and_nested_jars() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("qsl.jar");
    let inner = jar_bytes(&[(
        "quilt.mod.json",
        br#"{"quilt_loader":{"id":"qsl_base","version":"6.1.0","provides":["qsl_core"]}}"#,
    )]);
    let descriptor = br#"{
            "quilt_loader": {
                "group": "org.quiltmc",
                "id": "qsl",
                "version": "6.1.0",
                "provides": ["org.quiltmc:quilted_fabric_api", {"id": "fabric", "version": "0.92.0"}],
                "depends": [
                    "quilt_loader",
                    {"id": "com.mojang:minecraft", "versions": [">=1.20", "<1.21"]},
                    {"id": "jade", "optional": true}
                ],
                "jars": ["META-INF/jars/qsl_base.jar"]
            }
        }"#;
    build_jar(
        &jar,
        &[
            ("quilt.mod.json", descriptor),
            ("META-INF/jars/qsl_base.jar", &inner),
        ],
    );

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.provides, vec!["quilted_fabric_api", "fabric"]);
    assert_eq!(
        meta.requires,
        vec![
            requirement("quilt_loader", None),
            requirement("minecraft", Some(">=1.20 || <1.21")),
        ]
    );
    assert_eq!(
        meta.nested,
        vec![nested(
            "META-INF/jars/qsl_base.jar",
            "qsl_base",
            Some("6.1.0"),
            &["qsl_core"]
        )]
    );
}

/// Forgified Fabric API 的写法：主 Mod 与内嵌的各个模块都用 `provides` 声明自己顶替的 Fabric id。
#[tokio::test]
async fn toml_provides_are_kept_as_aliases_and_folded_into_nested_provides() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("ffapi.jar");
    let module = jar_bytes(&[(
            "META-INF/mods.toml",
            b"modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\n[[mods]]\nmodId=\"fabric_api_base\"\nversion=\"0.4.32\"\nprovides=[\"fabric-api-base\"]\n",
        )]);
    build_jar(
            &jar,
            &[
                (
                    "META-INF/mods.toml",
                    b"modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\n[[mods]]\nmodId=\"fabric_api\"\nversion=\"0.92.6\"\nprovides=[\"fabric\", \"fabric-api\"]\n[[mods]]\nmodId=\"second\"\n",
                ),
                (
                    JARJAR_METADATA,
                    br#"{"jars":[{"path":"META-INF/jarjar/base.jar"}]}"#,
                ),
                ("META-INF/jarjar/base.jar", &module),
            ],
        );

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.aliases, vec!["fabric", "fabric-api"]);
    assert_eq!(meta.provides, vec!["second"]);
    assert_eq!(
        meta.nested,
        vec![nested(
            "META-INF/jarjar/base.jar",
            "fabric_api_base",
            Some("0.4.32"),
            &["fabric-api-base"]
        )]
    );
}

#[tokio::test]
async fn forge_jar_in_jar_keeps_mods_and_skips_plain_libraries() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("create.jar");
    let flywheel = jar_bytes(&[(
            "META-INF/mods.toml",
            b"modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\n[[mods]]\nmodId=\"flywheel\"\nversion=\"0.6.10-7\"\n",
        )]);
    let library = jar_bytes(&[("com/example/Lib.class", b"class")]);
    let jarjar = br#"{"jars":[
            {"identifier":{"group":"com.jozufozu.flywheel","artifact":"flywheel-forge-1.20.1"},
             "version":{"range":"[0.6.10-7,0.6.11)","artifactVersion":"0.6.10-7"},
             "path":"META-INF/jarjar/flywheel.jar","isObfuscated":false},
            {"identifier":{"group":"com.example","artifact":"lib"},
             "version":{"range":"[1,)","artifactVersion":"1.0"},
             "path":"META-INF/jarjar/lib.jar","isObfuscated":false}
        ]}"#;
    build_jar(
            &jar,
            &[
                (
                    "META-INF/mods.toml",
                    b"modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\n[[mods]]\nmodId=\"create\"\nversion=\"0.5.1.f\"\n[[dependencies.create]]\nmodId=\"flywheel\"\nmandatory=true\nversionRange=\"[0.6.10,0.6.11)\"\n",
                ),
                (JARJAR_METADATA, jarjar),
                ("META-INF/jarjar/flywheel.jar", &flywheel),
                ("META-INF/jarjar/lib.jar", &library),
            ],
        );

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.mod_id, "create");
    assert_eq!(
        meta.requires,
        vec![requirement("flywheel", Some("[0.6.10,0.6.11)"))]
    );
    assert_eq!(
        meta.nested,
        vec![nested(
            "META-INF/jarjar/flywheel.jar",
            "flywheel",
            Some("0.6.10-7"),
            &[]
        )]
    );
}

#[tokio::test]
async fn server_side_dependencies_stay_in_depends_but_not_requires() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("sided.jar");
    let descriptor = br#"modLoader="javafml"
loaderVersion="[47,)"

[[mods]]
modId="sided"

[[dependencies.sided]]
modId="forge"
mandatory=true
versionRange="[47,)"
side="BOTH"

[[dependencies.sided]]
modId="servercore"
mandatory=true
side="SERVER"

[[dependencies.sided]]
modId="serverutils"
type="required"
side="server"

[[dependencies.sided]]
modId="clientlib"
mandatory=true
versionRange=" "
side="CLIENT"
"#;
    build_jar(&jar, &[("META-INF/mods.toml", descriptor)]);

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(
        meta.depends,
        vec!["forge", "servercore", "serverutils", "clientlib"]
    );
    // 只在服务端生效的不算客户端必需；空白区间等于没写约束。
    assert_eq!(
        meta.requires,
        vec![
            requirement("forge", Some("[47,)")),
            requirement("clientlib", None),
        ]
    );
}

#[tokio::test]
async fn jar_version_placeholder_takes_manifest_version() {
    let dir = tempfile::tempdir().unwrap();
    let placeholder_toml = |id: &str| {
        format!(
            "modLoader=\"javafml\"\nloaderVersion=\"*\"\n[[mods]]\nmodId=\"{id}\"\nversion=\"${{file.jarVersion}}\"\n"
        )
    };
    let inner_toml = placeholder_toml("inner");
    let inner = jar_bytes(&[
        ("META-INF/mods.toml", inner_toml.as_bytes()),
        (
            MANIFEST,
            b"Manifest-Version: 1.0\nImplementation-Version: 2.0.1\n",
        ),
    ]);
    let outer_toml = placeholder_toml("outer");
    let jar = dir.path().join("outer.jar");
    build_jar(
            &jar,
            &[
                ("META-INF/mods.toml", outer_toml.as_bytes()),
                (
                    MANIFEST,
                    b"Manifest-Version: 1.0\r\nImplementation-Version:  1.20.1-0.5.1 \r\n\r\nName: a/b\r\nImplementation-Version: 9.9.9\r\n",
                ),
                (
                    JARJAR_METADATA,
                    br#"{"jars":[{"path":"META-INF/jarjar/inner.jar"}]}"#,
                ),
                ("META-INF/jarjar/inner.jar", &inner),
            ],
        );

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.version.as_deref(), Some("1.20.1-0.5.1"));
    assert_eq!(meta.nested[0].version.as_deref(), Some("2.0.1"));

    // 没有 MANIFEST 时占位符原样保留。
    let bare = dir.path().join("bare.jar");
    build_jar(
        &bare,
        &[("META-INF/mods.toml", placeholder_toml("bare").as_bytes())],
    );
    let meta = parse_mod_metadata(&bare).await.unwrap().unwrap();
    assert_eq!(meta.version.as_deref(), Some(JAR_VERSION_PLACEHOLDER));
}

#[test]
fn manifest_attributes_are_read_only_from_the_main_section() {
    let version = |manifest: &str| main_attribute(manifest, "Implementation-Version");
    assert_eq!(
        version("Manifest-Version: 1.0\nimplementation-version: 3.1\n").as_deref(),
        Some("3.1")
    );
    // 超过 72 字节的值按规范折行，续行以一个空格开头。
    assert_eq!(
            version(
                "Manifest-Version: 1.0\r\nImplementation-Version: 1.20.1-0.5.1.f-build\r\n .1234\r\nBuilt-By: ci\r\n"
            )
            .as_deref(),
            Some("1.20.1-0.5.1.f-build.1234")
        );
    // 逐条目段里的同名属性不是 jar 的版本。
    assert_eq!(
        version("Manifest-Version: 1.0\n\nName: a/b\nImplementation-Version: 9\n"),
        None
    );
    assert_eq!(
        version("Manifest-Version: 1.0\nImplementation-Version:   \n"),
        None
    );
}

#[test]
fn oversized_nested_jar_is_skipped() {
    let small = fabric_jar("small", "1.0.0", &[]);
    // 压缩不掉的填充，让 big 的字节数确实大过 small。
    let filler: Vec<u8> = (0..4096_u32)
        .map(|i| i.wrapping_mul(2_654_435_761).to_be_bytes()[0])
        .collect();
    let big = jar_bytes(&[
        ("fabric.mod.json", br#"{"id":"big"}"#),
        ("filler.bin", &filler),
    ]);
    assert!(big.len() > small.len());
    let outer = jar_bytes(&[
        (
            "fabric.mod.json",
            br#"{"id":"outer","jars":[{"file":"small.jar"},{"file":"big.jar"}]}"#,
        ),
        ("small.jar", &small),
        ("big.jar", &big),
    ]);
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(outer)).unwrap();
    let limit = u64::try_from(small.len()).unwrap();

    let mut reading = Reading {
        max_nested_bytes: limit,
        ..Reading::new(ForgeDescriptor::default())
    };
    let meta = read_archive_metadata(&mut archive, Path::new("outer.jar"), 0, &mut reading)
        .unwrap()
        .unwrap();
    assert_eq!(
        meta.nested,
        vec![nested("small.jar", "small", Some("1.0.0"), &[])]
    );
}

#[tokio::test]
async fn nesting_stops_after_three_layers() {
    let dir = tempfile::tempdir().unwrap();
    let l4 = fabric_jar("l4", "4", &[]);
    let l3 = jar_bytes(&[
        (
            "fabric.mod.json",
            br#"{"id":"l3","version":"3","jars":[{"file":"j/l4.jar"}]}"#,
        ),
        ("j/l4.jar", &l4),
    ]);
    let l2 = jar_bytes(&[
        (
            "fabric.mod.json",
            br#"{"id":"l2","version":"2","jars":[{"file":"j/l3.jar"}]}"#,
        ),
        ("j/l3.jar", &l3),
    ]);
    let l1 = jar_bytes(&[
        (
            "fabric.mod.json",
            br#"{"id":"l1","version":"1","jars":[{"file":"j/l2.jar"}]}"#,
        ),
        ("j/l2.jar", &l2),
    ]);
    let jar = dir.path().join("outer.jar");
    build_jar(
        &jar,
        &[
            (
                "fabric.mod.json",
                br#"{"id":"outer","jars":[{"file":"j/l1.jar"}]}"#,
            ),
            ("j/l1.jar", &l1),
        ],
    );

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(
        meta.nested,
        vec![
            nested("j/l1.jar", "l1", Some("1"), &[]),
            nested("j/l1.jar!/j/l2.jar", "l2", Some("2"), &[]),
            nested("j/l1.jar!/j/l2.jar!/j/l3.jar", "l3", Some("3"), &[]),
        ]
    );
}

#[tokio::test]
async fn broken_nested_jars_are_skipped_without_failing_the_outer_jar() {
    let dir = tempfile::tempdir().unwrap();
    let good = fabric_jar("good", "1.0.0", &[]);
    let corrupt = jar_bytes(&[("fabric.mod.json", b"{ not json")]);
    let jar = dir.path().join("outer.jar");
    build_jar(
            &jar,
            &[
                (
                    "fabric.mod.json",
                    br#"{"id":"outer","jars":[{"file":"a.jar"},{"file":"b.jar"},{"file":"missing.jar"},{"file":"c.jar"}]}"#,
                ),
                ("a.jar", b"not a zip"),
                ("b.jar", &corrupt),
                ("c.jar", &good),
            ],
        );

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.mod_id, "outer");
    assert_eq!(
        meta.nested,
        vec![nested("c.jar", "good", Some("1.0.0"), &[])]
    );

    // Jar-in-Jar 清单本身坏了：按没有内嵌处理，主 Mod 照常读出。
    let forge = dir.path().join("forge.jar");
    build_jar(
        &forge,
        &[
            (
                "META-INF/mods.toml",
                b"modLoader=\"javafml\"\nloaderVersion=\"*\"\n[[mods]]\nmodId=\"forgeouter\"\n",
            ),
            (JARJAR_METADATA, b"{ broken"),
        ],
    );
    let meta = parse_mod_metadata(&forge).await.unwrap().unwrap();
    assert_eq!(meta.mod_id, "forgeouter");
    assert!(meta.nested.is_empty());
}

// ===== 外层没有描述文件、Mod 全在 Jar-in-Jar 里的壳 =====

/// 按 Kotlin for Forge 4.11.0 的真实结构写一个壳：外层只有 MANIFEST（`FMLModType: LIBRARY`）与
/// Jar-in-Jar 清单，kfflang 与 kfflib 没有描述文件，modId 只写在 kffmod 的 mods.toml 里。
/// `with_kffmod` 为假时清单里只剩那两个库。
fn write_kotlinforforge_shell(path: &Path, version: &str, with_kffmod: bool) {
    let lang = format!("META-INF/jarjar/kfflang-{version}.jar");
    let lib = format!("META-INF/jarjar/kfflib-{version}.jar");
    let module = format!("META-INF/jarjar/kffmod-{version}.jar");
    let kfflang = jar_bytes(&[(
        MANIFEST,
        b"Manifest-Version: 1.0\nFMLModType: LANGPROVIDER\n",
    )]);
    let kfflib = jar_bytes(&[(
        MANIFEST,
        b"Manifest-Version: 1.0\nFMLModType: GAMELIBRARY\n",
    )]);
    let kffmod_toml = format!(
        r#"modLoader="kotlinforforge"
loaderVersion="[4,)"
license='LGPL'

[[mods]]
modId="kotlinforforge"
version="{version}"
displayName="Kotlin For Forge"
logoFile="kotlinforforge_icon.png"
authors="thedarkcolour"

[[dependencies.kotlinforforge]]
modId="minecraft"
mandatory=true
versionRange="[1.19.3,1.21)"
side="BOTH"
"#
    );
    let kffmod = jar_bytes(&[
        ("META-INF/mods.toml", kffmod_toml.as_bytes()),
        ("kotlinforforge_icon.png", b"png"),
    ]);

    let mut listed = vec![lang.as_str(), lib.as_str()];
    if with_kffmod {
        listed.push(module.as_str());
    }
    let jarjar = serde_json::to_vec(&serde_json::json!({
        "jars": listed.iter().map(|jar| serde_json::json!({ "path": jar })).collect::<Vec<_>>()
    }))
    .unwrap();
    let mut entries: Vec<(&str, &[u8])> = vec![
        (MANIFEST, b"Manifest-Version: 1.0\nFMLModType: LIBRARY\n"),
        (JARJAR_METADATA, &jarjar),
        (&lang, &kfflang),
        (&lib, &kfflib),
    ];
    if with_kffmod {
        entries.push((&module, &kffmod));
    }
    build_jar(path, &entries);
}

#[tokio::test]
async fn jarjar_shell_takes_its_nested_mod_as_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("kotlinforforge-4.11.0-all.jar");
    write_kotlinforforge_shell(&jar, "4.11.0", true);

    let meta = parse_mod_metadata(&jar).await.unwrap().expect("应认成 Mod");
    assert_eq!(meta.mod_id, "kotlinforforge");
    assert_eq!(meta.version.as_deref(), Some("4.11.0"));
    assert_eq!(meta.name.as_deref(), Some("Kotlin For Forge"));
    assert_eq!(meta.authors, vec!["thedarkcolour"]);
    assert_eq!(meta.format, MetadataFormat::ForgeToml);
    assert_eq!(meta.minecraft_version.as_deref(), Some("[1.19.3,1.21)"));
    // 图标在 kffmod 里，按磁盘上这个 jar 的条目读不到。
    assert_eq!(meta.icon, None);
    // 被提升的那个不再重复记为内嵌，两个库没有描述文件。
    assert!(meta.nested.is_empty());

    // 清单里只剩库：仍不是 Mod。
    let libs_only = dir.path().join("libs-only.jar");
    write_kotlinforforge_shell(&libs_only, "4.11.0", false);
    assert!(parse_mod_metadata(&libs_only).await.unwrap().is_none());
}

#[tokio::test]
async fn jarjar_shell_keeps_the_other_nested_mods_relative_to_the_disk_jar() {
    let dir = tempfile::tempdir().unwrap();
    let toml = |id: &str, version: &str| {
        format!(
            "modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\n[[mods]]\nmodId=\"{id}\"\nversion=\"{version}\"\n"
        )
    };
    let deep = jar_bytes(&[("META-INF/neoforge.mods.toml", toml("deep", "3").as_bytes())]);
    let first = jar_bytes(&[
        ("META-INF/neoforge.mods.toml", toml("first", "1").as_bytes()),
        (
            JARJAR_METADATA,
            br#"{"jars":[{"path":"META-INF/jarjar/deep.jar"}]}"#,
        ),
        ("META-INF/jarjar/deep.jar", &deep),
    ]);
    let second = jar_bytes(&[(
        "META-INF/neoforge.mods.toml",
        toml("second", "2").as_bytes(),
    )]);
    let library = jar_bytes(&[("com/example/Lib.class", b"class")]);
    let jar = dir.path().join("shell.jar");
    build_jar(
        &jar,
        &[
            (
                JARJAR_METADATA,
                br#"{"jars":[
                        {"path":"META-INF/jarjar/lib.jar"},
                        {"path":"META-INF/jarjar/first.jar"},
                        {"path":"META-INF/jarjar/second.jar"}
                    ]}"#,
            ),
            ("META-INF/jarjar/lib.jar", &library),
            ("META-INF/jarjar/first.jar", &first),
            ("META-INF/jarjar/second.jar", &second),
        ],
    );

    let meta = parse_mod_metadata(&jar).await.unwrap().unwrap();
    assert_eq!(meta.mod_id, "first");
    assert_eq!(meta.loader, ModLoader::NeoForge);
    assert_eq!(meta.format, MetadataFormat::NeoForgeToml);
    assert_eq!(
        meta.nested,
        vec![
            nested(
                "META-INF/jarjar/first.jar!/META-INF/jarjar/deep.jar",
                "deep",
                Some("3"),
                &[]
            ),
            nested("META-INF/jarjar/second.jar", "second", Some("2"), &[]),
        ]
    );
}

/// 按 Sinytra Connector 1.0.0-beta.49+1.20.1 的真实结构写一个壳：外层没有描述文件也没有 Jar-in-Jar 清单，
/// 内嵌的 Mod 只写在 MANIFEST 里，路径超过 72 字节折成两行；内嵌 jar 的版本是占位符。
fn write_connector_shell(path: &Path) {
    let module = jar_bytes(&[
            (
                MANIFEST,
                b"Manifest-Version: 1.0\r\nImplementation-Version: 1.0.0-beta.49+1.20.1\r\n",
            ),
            (
                "META-INF/mods.toml",
                b"modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\n[[mods]]\nmodId=\"connectormod\"\nversion=\"${file.jarVersion}\"\n",
            ),
        ]);
    build_jar(
            path,
            &[
                (
                    MANIFEST,
                    b"Manifest-Version: 1.0\r\nEmbedded-Dependencies-Mod: META-INF/jarjar/Connector-1.0.0-beta.49+1.20.\r\n 1-mod.jar\r\nImplementation-Version: outer\r\n",
                ),
                ("fabric-mixin.jar", &jar_bytes(&[("a.class", b"class")])),
                (
                    "META-INF/jarjar/Connector-1.0.0-beta.49+1.20.1-mod.jar",
                    &module,
                ),
            ],
        );
}

#[tokio::test]
async fn connector_shell_takes_the_mod_named_in_its_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let jar = dir.path().join("Connector-1.0.0-beta.49+1.20.1.jar");
    write_connector_shell(&jar);

    let meta = parse_mod_metadata(&jar).await.unwrap().expect("应认成 Mod");
    assert_eq!(meta.mod_id, "connectormod");
    assert_eq!(meta.version.as_deref(), Some("1.0.0-beta.49+1.20.1"));
    assert_eq!(meta.loader, ModLoader::Forge);
    assert!(meta.nested.is_empty());
}

#[tokio::test]
async fn dependency_check_sees_the_mod_inside_a_jarjar_shell() {
    use crate::depcheck::{DependencyIssue, check_dependencies};

    let fzzy_config = br#"modLoader="kotlinforforge"
loaderVersion="[4.11,)"

[[mods]]
modId="fzzy_config"
version="0.5.9+1.20.1"

[[dependencies.fzzy_config]]
modId="kotlinforforge"
mandatory=true
versionRange="[4.11.0,4.99.0]"
side="BOTH"
"#;
    let dir = tempfile::tempdir().unwrap();
    build_jar(
        &dir.path().join("fzzy_config.jar"),
        &[("META-INF/mods.toml", fzzy_config)],
    );
    write_kotlinforforge_shell(
        &dir.path().join("kotlinforforge-4.11.0-all.jar"),
        "4.11.0",
        true,
    );
    let check = check_dependencies(&scan_mods_dir(dir.path()).await.unwrap());
    assert_eq!(check.issues, Vec::new());

    // 版本取自内嵌的 kffmod：低于约束时照样报出来。
    let old = tempfile::tempdir().unwrap();
    build_jar(
        &old.path().join("fzzy_config.jar"),
        &[("META-INF/mods.toml", fzzy_config)],
    );
    write_kotlinforforge_shell(
        &old.path().join("kotlinforforge-4.10.0-all.jar"),
        "4.10.0",
        true,
    );
    let check = check_dependencies(&scan_mods_dir(old.path()).await.unwrap());
    assert_eq!(
        check.issues,
        vec![DependencyIssue::VersionUnsatisfied {
            id: "kotlinforforge".to_owned(),
            version: "[4.11.0,4.99.0]".to_owned(),
            found: "4.10.0".to_owned(),
            provider: "kotlinforforge-4.10.0-all.jar".to_owned(),
            required_by: "fzzy_config.jar".to_owned(),
        }]
    );

    // 两个不同的壳都提供 kotlinforforge：是重复。
    write_kotlinforforge_shell(
        &dir.path().join("kotlinforforge-4.12.0-all.jar"),
        "4.12.0",
        true,
    );
    let check = check_dependencies(&scan_mods_dir(dir.path()).await.unwrap());
    assert_eq!(
        check.issues,
        vec![DependencyIssue::Duplicate {
            id: "kotlinforforge".to_owned(),
            files: vec![
                "kotlinforforge-4.11.0-all.jar".to_owned(),
                "kotlinforforge-4.12.0-all.jar".to_owned(),
            ],
        }]
    );
}

/// 格式号 2 的缓存里没有 provides 与内嵌：jar 没变、判据一直命中的话，新字段永远是空的。
#[tokio::test]
async fn cache_from_schema_2_is_discarded() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    let jar = dir.path().join("fabric-api.jar");
    build_jar(
        &jar,
        &[(
            "fabric.mod.json",
            br#"{"id":"fabric-api","provides":["fabric"]}"#,
        )],
    );
    std::fs::File::options()
        .write(true)
        .open(&jar)
        .unwrap()
        .set_modified(epoch_plus(1_000))
        .unwrap();
    // schema 写死成 2，不引用常量：这个用例保护的就是这次版本提升。
    let legacy = serde_json::json!({
        "schema": 2,
        "entries": {
            "fabric-api.jar": {
                "stamp": {"size": std::fs::metadata(&jar).unwrap().len(), "mtime_ms": 1_000_000},
                "metadata": {
                    "mod_id": "fabric-api", "name": null, "version": null, "description": null,
                    "authors": [], "depends": [], "loader": "fabric", "format": "fabric"
                }
            }
        }
    });
    std::fs::write(&cache, serde_json::to_vec(&legacy).unwrap()).unwrap();

    let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();

    assert_eq!(mods[0].metadata.as_ref().unwrap().provides, vec!["fabric"]);
    let persisted: ModMetadataCache =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert_eq!(persisted.schema, CACHE_SCHEMA);
    assert_eq!(
        persisted.entries["fabric-api.jar"]
            .metadata
            .as_ref()
            .map(|meta| meta.provides.clone()),
        Some(vec!["fabric".to_owned()])
    );
}

/// 格式号 3 的时候外层没有描述文件的壳一律记成无元数据：jar 没变、判据一直命中的话，已有实例上的
/// 「缺少前置」误报永远消不掉。
#[tokio::test]
async fn cache_from_schema_3_is_discarded() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    let jar = dir.path().join("kotlinforforge-4.11.0-all.jar");
    write_kotlinforforge_shell(&jar, "4.11.0", true);
    std::fs::File::options()
        .write(true)
        .open(&jar)
        .unwrap()
        .set_modified(epoch_plus(1_000))
        .unwrap();
    // schema 写死成 3，不引用常量：这个用例保护的就是这次版本提升。
    let legacy = serde_json::json!({
        "schema": 3,
        "entries": {
            "kotlinforforge-4.11.0-all.jar": {
                "stamp": {"size": std::fs::metadata(&jar).unwrap().len(), "mtime_ms": 1_000_000},
                "metadata": null
            }
        }
    });
    std::fs::write(&cache, serde_json::to_vec(&legacy).unwrap()).unwrap();

    let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();

    let meta = mods[0]
        .metadata
        .as_ref()
        .expect("旧缓存里的无元数据不能再命中");
    assert_eq!(meta.mod_id, "kotlinforforge");
    let persisted: ModMetadataCache =
        serde_json::from_slice(&std::fs::read(&cache).unwrap()).unwrap();
    assert_eq!(persisted.schema, CACHE_SCHEMA);
    assert_eq!(
        persisted.entries["kotlinforforge-4.11.0-all.jar"]
            .metadata
            .as_ref()
            .map(|meta| meta.mod_id.as_str()),
        Some("kotlinforforge")
    );
}

/// 格式号 5 的时候 Connector 的 1.20.1 版记成无元数据：jar 没变、判据一直命中的话，装着它的实例还是认不出。
#[tokio::test]
async fn cache_from_schema_5_is_discarded() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache.json");
    let jar = dir.path().join("connector.jar");
    write_connector_shell(&jar);
    std::fs::File::options()
        .write(true)
        .open(&jar)
        .unwrap()
        .set_modified(epoch_plus(1_000))
        .unwrap();
    // schema 写死成 5，不引用常量：这个用例保护的就是这次版本提升。
    let legacy = serde_json::json!({
        "schema": 5,
        "entries": {
            "connector.jar": {
                "stamp": {"size": std::fs::metadata(&jar).unwrap().len(), "mtime_ms": 1_000_000},
                "metadata": null
            }
        }
    });
    std::fs::write(&cache, serde_json::to_vec(&legacy).unwrap()).unwrap();

    let mods = scan_mods_dir_cached(dir.path(), Some(&cache))
        .await
        .unwrap();

    let meta = mods[0]
        .metadata
        .as_ref()
        .expect("旧缓存里的无元数据不能再命中");
    assert_eq!(meta.mod_id, "connectormod");
}
