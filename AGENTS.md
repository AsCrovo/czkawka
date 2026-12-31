# AGENTS.md - AsCrovo/czkawka (Cedinia Android fork)

本仓库是 `AsCrovo/czkawka`，fork 自 `qarmin/czkawka`，主要维护 Android 端 **Cedinia 中文增强版**（包名 `io.github.qarmin.cedinia`）。上游桌面端（Krokiet / czkawka_gui / czkawka_cli / czkawka_core）尽量保持与上游一致，fork 改动集中在 `cedinia/` 与 `.github/workflows/android.yml`。用户向说明见 `cedinia/README.md`，发布页：https://github.com/AsCrovo/czkawka/releases 。

## 1. Fork 自定义特性

- **内嵌 CJK 子集字体**：
  `cedinia/assets/fonts/cedinia-cjk.ttf`（3,873,944 字节，SHA-256 `9C7131C8D6462A59FE6845DA56E73E12B59783E4037D4AEE1B5767C83B811F0F`，OFL 1.1，同目录 `OFL.txt`，`THIRD_PARTY_LICENSES.txt` 有 Noto Sans SC 条目）。
  `cedinia/ui/main_window.slint` 顶部 `import "../assets/fonts/cedinia-cjk.ttf";` 并设置 `default-font-family: "Cedinia CJK";`，解决缺少 CJK 字体的 ROM 上中文显示为豆腐块（□）的问题。
  字库 = GB2312 全部 6763 个汉字 + 生成时从全部 `cedinia/i18n/*/cedinia.ftl` 与 `cedinia/ui/**/*.slint` 收集的字符 + 基础 ASCII + 平假名/片假名；繁体、生僻字、emoji、其他语种特殊字符仍回退系统字体。

- **相似图片批量移动（防云同步双份）**：
  `cedinia/src/move_android.rs` 驱动 `cedinia/ui/components/move_target_sheet.slint`，并在 `settings_screen.slint` 提供 `move_use_mediastore` 开关（默认开）与 `move_last_target` 上次目标一键复用。
  Android 10+ 主路径经 `cedinia/java/CediniaFilePicker.java` 的 `ContentResolver.update(RELATIVE_PATH, DISPLAY_NAME)` 做 MediaStore 原子重索引（不是删除 + 新建），小米相册等云同步看不到文件消失再重建，从源头避免云端双份。
  首次 `SecurityException` 会把剩余批次升级为一次系统批量写授权（无头 `cedinia/java/CediniaWriteRequestFragment.java`：API 30+ 走 `MediaStore.createWriteRequest()`，API 29 走 `RecoverableSecurityException` 的 `PendingIntent`）；用户拒绝则整批中止，**绝不静默降级**为普通移动。
  桌面端、跨卷、非标准目录、未被 MediaStore 索引的文件走 `std::fs` 兜底车道：先 `rename`；失败则流式复制并校验字节长度、保留 `lastModified`，最后才删源文件；残留半成品会被清理；目标重名自动生成唯一文件名。
  全程只按**路径**扫描和操作文件，**禁止** `ContentResolver.delete(by _ID)`（Android 11+ FUSE 下旧媒体库行可能已指向移动后的新文件，按 ID 删除会毁掉已移动的图片）。
  SAF 目标选择器由 `cedinia/java/CediniaPickerFragment.java` 承载（独立 request code，不会与扫描目录选择混淆）；`/sdcard`、`/storage/self/primary` 规范化为 `/storage/emulated/0`；`content://` 目标会被拒绝并给出本地化提示；可在面板内直接新建子目录（带路径穿越校验）。

- **画廊重建修复**：
  `cedinia/src/model.rs::prune_gallery_groups` 在删除/移动后丢弃剩余不足 2 张的分组（此前只清理空组，会残留不可用的一图卡片），重建扁平模型时保留 `val_int` 与 `is_reference` 字段；对应 `rebuild_similar_images_after_delete` / `rebuild_similar_images_after_move`。

- **智能勾选 / 规则勾选**：
  `cedinia/src/callbacks/smart_select.rs`（10 个单测）覆盖全部 4 个分组工具（相似图片、重复文件、重复音乐、相似视频）。
  `selection_menu_sheet.slint` 顶部入口打开 `smart_selection_sheet.slint`：自动提取多图组所在目录并按跨组出现次数降序展示，目录三态（保留 / 不限 / 勾选）。
  支持首选 + 次选两级回退规则（分辨率最高/最低仅相似图片可见、最大/最小文件、最新/最旧修改时间、最短/最长文件名按去扩展名字符数比较），平局按完整路径字典序兜底，结果确定可复现。
  参考项永远不被勾选且满足保留护栏；默认开启 `smart_select_keep_at_least_one=true`，`smart_select_keep_folder_no_dedup=false`（严格去重，每组仅留 1 项）；偏好持久化在 `cedinia_settings.json`。

- **独立版本线与固定发布签名**：
  当前应用版本 `12.1.1`（`versionCode = 8`）；fork 使用独立 release tag（`cedinia-cjk-vX.Y.Z`）与固定 keystore，可与历史 fork 包直接覆盖安装升级；与上游官方 `Nightly` 包签名不同，不能互相覆盖安装。详见第 3 节。

## 2. 核心文件映射

> `cedinia/AGENTS.md` 保留完整架构说明（入口、设置、翻译、JNI 等），但其 Source Layout 未列出 fork 新增的 `move_android.rs` / `callbacks/smart_select.rs` / `smart_selection_sheet.slint` / `move_target_sheet.slint`，且部分依赖版本号已落后于 `cedinia/Cargo.toml`；涉及这些文件时以本表为准。

| 文件 | 作用 / 要点 |
|---|---|
| `cedinia/Cargo.toml` | 包版本 `12.1.1`；`[lib] crate-type = ["cdylib", "rlib"]`；Android 打包元数据（`package = io.github.qarmin.cedinia`，仓库内 `min_sdk_version = 21`、`target_sdk_version = 34`，CI 用 sed 改成 `MIN_SDK_VERSION=26`、`TARGET_SDK_VERSION=35`；签名 profile dev / rdebug / release 均指向 `cedinia/android/keystore/*.keystore`）。 |
| `cedinia/src/common.rs` | `FileEntry` 列索引常量：`STR_IDX_NAME/PATH/SIZE/MODIFIED`、`INT_IDX_MOD_HI/LO`、`INT_IDX_SIZE_HI/LO` 及各工具的 `StrData*` / `IntData*` 枚举与最大列数。 |
| `cedinia/src/model.rs` | 行模型构建、`toggle_row` / `count_checked`、画廊分组与 `prune_gallery_groups`；含 17 个单测。 |
| `cedinia/src/scanners.rs` | 各工具 `scan_*` 扫描构建器（封装 `czkawka_core` 的 search/progress 并转换成 `FileItem`）。 |
| `cedinia/src/callbacks/selection.rs` | 选择动作回调（全选/反选/每组保留一项/按大小或分辨率等）与 `wire_smart_select`；`is_grouped_tool` 定义 4 个分组工具。 |
| `cedinia/src/callbacks/selection_ops.rs` | `FileEntry` / 模型共享操作：`vm_of`、`get_val_str/int`、`full_path_of`、`size_from_entry` 及分组选择算法。 |
| `cedinia/src/callbacks/smart_select.rs` | 智能勾选纯逻辑：`FolderMode`、`Tiebreaker`、`extract_folders`、`evaluate_smart_select`、`SmartItem`，含 10 个单测。 |
| `cedinia/src/move_android.rs` | 相似图片移动：纯函数辅助（`normalize_dir`、`validate_subfolder_name`、`validate_picked_target`、`move_path_fs`、`parse_move_result`）、`MoveEvent` 线程、`request_move` / `confirm_move` / `wire_move`；当前 23 个单测，文件约 999 行（后续拆分模块时注意 500 行约定）。 |
| `cedinia/src/file_actions.rs` | 删除 / 重命名 / 清理 EXIF 的后台执行与 `DeleteEvent`；`delete_path` 在 Android 为永久删除、桌面走回收站。 |
| `cedinia/src/lib.rs`, `cedinia/src/app.rs` | Android / 桌面入口；`run_app_inner` 建窗、接线、启动工作线程，并把 `MoveEvent` / `DeleteEvent` 接入事件循环。 |
| `cedinia/ui/main_window.slint` | 根组件：字体 import 与 `default-font-family`；挂载 `SmartSelectionSheet`（z:120，高度扣除上下 safe-area）；装配各 screen。 |
| `cedinia/ui/globals/app_state.slint` | 所有设置 global（`GeneralSettings`、`SimilarImagesSettings` 等）与 `AppState`（含 `smart_select_*`、`move_*` 属性与 callback）；`ui/globals/common.slint` 定义枚举/结构体。 |
| `cedinia/ui/globals/translations.slint` | 全部 UI 文案属性，与 `cedinia/src/translations.rs` 的 `flc!("...")` 绑定一一对应；新增文案两处都要加。 |
| `cedinia/ui/components/scrim_dialog.slint` | 全屏遮罩 + 居中卡片基类（`card_max_width`、`side_margin`、`card_padding`、`card_spacing`、`dismissible`、`strong_scrim` 等）；各弹窗/sheet 继承或直接使用它。 |
| `cedinia/ui/components/smart_selection_sheet.slint` | 智能勾选面板：`CompactRulePicker`、`CompactSwitchRow`、目录 `ListView`、预览与应用按钮；`dismissible: false`。 |
| `cedinia/ui/components/move_target_sheet.slint` | 移动目标面板：复用上次目标、SAF 选择、内联新建子文件夹、MediaStore 关闭警告、取消/确认；`dismissible: false`；在 `results_list.slint` 与 `similar_images_gallery.slint` 中以 z:45 挂载。 |
| `cedinia/ui/components/selection_menu_sheet.slint`, `deselection_menu_sheet.slint`, `context_menu_sheet.slint` | 选择 / 取消选择菜单（含智能勾选入口）与文件、目录上下文菜单。 |
| `cedinia/ui/components/settings/*.slint`, `buttons/*.slint`, `file_row.slint` | 设置行组件（`ToggleRow`、`SegmentRow`、`DropdownRow`、`TextInputRow` 等）、触控按钮与列表行。 |
| `cedinia/ui/screens/*.slint` | `home_screen`、`results_list`、`similar_images_gallery`、`settings_screen`、`directories_screen`、`image_compare`、`scan_progress`、`disk_usage_screen`、`top_bar`、`bottom_nav`。 |
| `cedinia/i18n/en/cedinia.ftl`, `cedinia/i18n/zh-CN/cedinia.ftl` | 英文与简体中文文案；fork 新增 key 必须同时补 en 与 zh-CN，并同步 `translations.rs` 与 `ui/globals/translations.slint`；其他语种沿用上游文件。 |
| `.github/workflows/android.yml` | 唯一启用的 CI：Rust 缓存、单元测试、release/debug APK 构建、artifact 上传与可选 Release 步骤；详见第 3 节。 |

## 3. 硬约束与避坑清单

- **每次改动同步递增 versionCode / versionName**：
  功能或发布改动需同步递增 `cedinia/Cargo.toml` 的 `version`、`cedinia/android/app/build.gradle.kts` 的 `versionCode` 与 `versionName`，并更新 `cedinia/ui/screens/settings_screen.slint` 的 `Cedinia X.Y.Z` 显示（当前为 `Cedinia 12.1.1`）及 README 版本说明。
  cargo-apk 从 Cargo 包版本生成 APK `versionCode = (1 << 24) | (major << 16) | (minor << 8) | patch`（12.1.1 -> `17563905`）；gradle 的 `versionCode` 是独立整数（当前 `8`），必须单独递增；`misc/change_version.py` 不会自动改 `versionCode`。

- **新增中文文案必须检查 `cedinia-cjk.ttf` 字形覆盖**：
  任何中文文案改动后，必须确认 `i18n/zh-CN/cedinia.ftl` 与 `ui/**/*.slint` 中的汉字、CJK 标点、全角符号都在内嵌字体 cmap 中，否则会出现豆腐块（□）。检查命令（在仓库根目录执行，无缺失时退出码 0）：
  ```powershell
  python -c "from fontTools.ttLib import TTFont; from pathlib import Path; import sys; r=Path('cedinia'); cm=TTFont(r/'assets/fonts/cedinia-cjk.ttf').getBestCmap(); s=(r/'i18n/zh-CN/cedinia.ftl').read_text(encoding='utf-8')+''.join(p.read_text(encoding='utf-8') for p in (r/'ui').rglob('*.slint')); miss=sorted({c for c in s if ('\u4e00'<=c<='\u9fff' or '\u3000'<=c<='\u303f' or '\uff00'<=c<='\uffef') and ord(c) not in cm}); print('MISSING CJK:', ''.join(miss)); sys.exit(bool(miss))"
  ```
  若有缺失，用 `D:\orca\duplicate image cleaner\tools\build_cedinia_cjk.py`（需要 `NotoSansSC-VF.ttf` 源字体）重新生成子集并替换 `cedinia/assets/fonts/cedinia-cjk.ttf`，同时更新 `cedinia/THIRD_PARTY_LICENSES.txt`；不要手工编辑字体二进制或忽略检查结果。

- **ScrimDialog 高度与 ListView 滚动约束**：
  `ScrimDialog` 的卡片高度等于内部 `VerticalLayout` 的 `preferred-height`、宽度为 `min(parent.width - side_margin, card_max_width)`，卡片 `clip: true` 且**没有内建滚动**。给 `@children` 放入未限高的 `ListView` 或超长内容会在卡片边界被裁剪，甚至把卡片顶出屏幕。
  长列表必须在内部显式限高：参考 `SmartSelectionSheet` 目录列表 `height: min(目录数 * 48px, max(96px, min(192px, root.height - 390px)))`，约 390px 预算留给标题、规则选择器、开关与按钮；`CompactRulePicker` 只有 7-10 个选项，采用内联手风琴 `VerticalLayout`（由外层 `Flickable` 统一滚动，禁止再嵌垂直 `ListView`），且 `expanded` 必须为只读 `in property`。
  `SmartSelectionSheet` 在 `main_window.slint` 里 z:120，覆盖高度已扣除顶部与底部 safe-area；`MoveTargetSheet` 在 `results_list.slint` / `similar_images_gallery.slint` 里 z:45、覆盖宿主 root 大小，卡片自适应高度且 `dismissible: false`，新增内容要保持紧凑。新增 overlay 必须在宿主显式设置 `x` / `y` / `width` / `height` / `z`。
  列表（几十行以上）一律用 `ListView`，禁止 `ScrollView` + `VerticalLayout { for ... }`（会一次性实例化全部行，参考 Slint issue #11021）；设置页用内联手风琴 `DropdownRow`，不要嵌套 `ScrollView` 或 `PopupWindow`。

- **Slint 模型不变式**：
  同步用户触发的回调里 `ModelRc::row_data(index)` 返回 `None` 说明索引与模型已失步，是程序错误，必须 `panic!`（带清晰上下文）而不是 `if let Some(...)` 静默跳过；仅 `0..model.row_count()` 循环边界或带 generation/scan-id 过期检查的后台任务可合法跳过。

- **固定发布签名 Secrets 与证书**：
  仓库 Secrets 必须保留 `ANDROID_KEYSTORE_PASSWORD` 与 `ANDROID_KEYSTORE_B64`（当前已配置）；CI 把同一 keystore 复制为 `debug.keystore`、`rdebug.keystore`、`release.keystore`，保证 dev / rdebug / release 签名一致。若 Secrets 缺失，workflow 会用 `just gen_keystores` 生成一次性 keystore，产出的 APK 无法覆盖安装。
  正式证书期望：DN `CN=Cedinia, OU=Personal, O=AsCrovo, L=Beijing, ST=Beijing, C=CN`；证书 SHA-256 `6258ecde0075e156bdb9dc64c51d78a605f191329688ad75d6602058d19985fa`。不要提交 `cedinia/android/keystore/*.keystore` 或 `keystore_pass`（已被 `.gitignore` 忽略）。

- **CI 与工作流红线**：
  只有 `.github/workflows/android.yml` 处于 active；`linux.yml`、`mac.yml`、`quality.yml`、`windows.yml` 均为 `disabled_manually`，不要修改或启用它们，也不要为本任务启用其他 workflow。
  `android.yml` 在 master push 时走 release（sed 打开 `lto` 与 `codegen-units`，产出 `cedinia-release-apk`，约 30 分钟），非 master 或 PR 走 debug 构建；两条路径前都会跑 `cargo test -p cedinia --lib`。
  纯文档或仅 CI 配置改动必须在 commit message 末尾加 `[skip ci]`（例如 `docs(cedinia): ... [skip ci]`），避免白跑 30 分钟；涉及功能代码的提交不得加 `[skip ci]`。
  工作流内置 `Release` 步骤要求 `vars.HAVE_PAT_REPOSITORY_TOKEN == '1'` 且写死 tag `Nightly`（当前变量未设置）；不要用它发 fork 包，fork 发版统一手动 `gh release create`（tag `cedinia-cjk-vX.Y.Z`），不要覆盖上游 `Nightly`。
  上游 `qarmin/czkawka` 只读：不向 `upstream` push、不向上游开 PR/issue/评论；不修改 `D:\orca\PhotoSweep`、`D:\orca\acg-image-tracer`，不用外层 `D:\orca` 仓库提交本仓库（外层 `.git/info/exclude` 已忽略 `/czkawka/`）。

- **本机环境与构建入口**：
  Windows 本机默认 PATH 中没有 cargo/rustup，未安装 `cargo-apk`，Android 环境变量（`ANDROID_HOME` / `ANDROID_NDK_ROOT`）未按 CI 配置，且本机 NDK 版本与 CI（`27.2.12479018`）不一致；**不要把本机当作可信构建或发版环境**。真实编译、单测与 APK 产出统一走 GitHub Actions（`ubuntu-26.04`、JDK 17、NDK 27.2.12479018、platform/build-tools 35、目标 `aarch64-linux-android`）；本地只做文档、脚本、YAML 与字形校验。

- **Rust 编译缓存（`android.yml`）**：
  使用 `Swatinem/rust-cache@v2`，步骤放在 checkout 之后、任何 `cargo` 命令之前（这样 `cargo install cargo-apk` 也能复用缓存的 `~/.cargo/bin`）。单个 job 共用一份 cache，同时缓存宿主机 `cargo test -p cedinia --lib` 依赖与 Android `aarch64-linux-android` release 依赖产物。
  关键配置：`prefix-key: v1-android`、`shared-key: cedinia-apk`、`workspaces: ". -> target"`、`cache-targets: "true"`、`cache-bin: "true"`、`cache-all-crates: "false"`、`cache-workspace-crates: "false"`、`cache-on-failure: "true"`、`env-vars: "NDK_VERSION MIN_SDK_VERSION TARGET_SDK_VERSION"`、`save-if: ${{ github.ref == 'refs/heads/master' }}`。
  宿主与 Android 产物按 target 目录分离（`target/debug` 对比 `target/aarch64-linux-android/release`），同一 key 不会互相覆盖；`cache-targets` 保留依赖产物但排除 workspace crate，`cache-all-crates: false` 只保留实际使用的 registry crate，`save-if` 仅 master 保存避免 PR 缓存占满配额；修改 NDK/SDK 常量会通过 `env-vars` 自动重建缓存。调整缓存时不要改成只缓存 registry 或全量缓存 workspace。

- **`.gitignore` 陷阱**：
  `.gitignore` 含 `*.txt` 与 `i18n` 规则；`cedinia/assets/fonts/OFL.txt`、`cedinia/THIRD_PARTY_LICENSES.txt`、`cedinia/i18n/**` 已跟踪、可正常修改，但新增 `.txt` 或新的 i18n 文件需要 `git add -f`，否则会静默遗漏。

## 4. 常用验证与发布命令

```powershell
# 1) 观察 / 触发 CI（Android APK 是唯一 active workflow）
gh run list -R AsCrovo/czkawka --workflow android.yml --limit 5
gh run watch <run-id> -R AsCrovo/czkawka --exit-status
gh run view <run-id> -R AsCrovo/czkawka --json headSha,conclusion,jobs
gh workflow run "🤖 Android APK" -R AsCrovo/czkawka --ref master
gh run download <run-id> -R AsCrovo/czkawka -n cedinia-release-apk   # 非 master 为 cedinia-debug-apk

# 2) 单测（在 CI 的 Linux 上执行；本机无工具链时不要本地跑）
cargo test -p cedinia --lib   # 需要 libfontconfig1-dev libfreetype-dev libxkbcommon-dev；当前 72 个测试

# 3) APK 核验（Windows 本机 SDK build-tools）
python "D:\orca\duplicate image cleaner\dist\verify_apk.py"   # 先把 APK 放到脚本硬编码路径；校验体积、.so、CJK 字体逐字节
& "D:\apps\android-sdk\build-tools\35.0.0\apksigner.bat" verify --verbose --print-certs .\cedinia-cjk-vX.Y.Z-release.apk
& "D:\apps\android-sdk\build-tools\35.0.0\aapt.exe" dump badging .\cedinia-cjk-vX.Y.Z-release.apk
# 期望：package name=io.github.qarmin.cedinia；versionName 与版本联动；sdkVersion 26 / targetSdkVersion 35；native-code arm64-v8a；
# apksigner 输出 Signer #1 certificate SHA-256 = 6258ecde...85fa，v2 + v3 校验通过。

# 4) 发布 fork Release（独立 tag，不使用上游 Nightly）
$apk = "cedinia-cjk-vX.Y.Z-release.apk"
$h = (Get-FileHash $apk -Algorithm SHA256).Hash.ToLower()
"$h  $apk" | Set-Content -Encoding ascii SHA256SUMS.txt   # 两个空格分隔
gh release create cedinia-cjk-vX.Y.Z $apk SHA256SUMS.txt -R AsCrovo/czkawka --title "Cedinia CJK vX.Y.Z" --notes-file notes.md --latest
gh release view cedinia-cjk-vX.Y.Z -R AsCrovo/czkawka --json tagName,assets
```

- 仓库位于 `D:\orca\czkawka`（独立 git 仓库）；外层 `D:\orca` 只通过 `.git/info/exclude` 忽略 `/czkawka/`，不要在外层 `git add` 或提交它。
- 查看仓库配置：`gh secret list -R AsCrovo/czkawka`、`gh variable list -R AsCrovo/czkawka`、`gh workflow list -R AsCrovo/czkawka --all`；除 Android 外其他 workflow 必须保持 disabled。
- 提交与推送：`git -C D:\orca\czkawka status --short`，`git -C D:\orca\czkawka push origin master`；纯文档/CI 配置 commit 以 `[skip ci]` 结尾后，用 `gh run list -R AsCrovo/czkawka --limit 3` 确认没有新 run 产生。
- 本地 YAML 语法自检：`python -c "import yaml; yaml.safe_load(open(r'.github/workflows/android.yml', encoding='utf-8'))"`。

## 5. 编码约定速记

- 代码、注释、commit message 用英文；面向用户文档可中文。上游完整规范见 `git show upstream/master:AGENTS.md`，关键项已压缩进本节。
- 禁止在代码、注释、commit message、文档中使用 em/en dash 字符（U+2014 / U+2013）或省略号字符 U+2026，统一用 ASCII `-` 与 `...`。
- Rust 沿用仓库格式：`max_width = 120`；错误优先 `?` / `ok_or_else` / `map_err`，`unwrap()` 只用于测试，`expect()` 只用于无恢复路径且带可操作信息；新增逻辑尽量放纯函数并配同文件 `#[cfg(test)]` 单测。
- Slint：状态用 enum 与 global（`AppState` 等），列表用 `ListView`，设置项放 `ui/components/settings/` 组合，新增 UI 文案同时更新 `translations.slint` 与 `translations.rs`。
- 文件尽量不超过 500 行（`move_android.rs`、`smart_select.rs` 等已超长的文件改动时不要继续堆叠无关逻辑）。
- 本仓库改动后先跑第 3 节的字形检查与 YAML 检查；真实测试与 APK 构建交给 CI，发布前按第 4 节完成 apksigner / aapt / verify_apk.py 核验。
