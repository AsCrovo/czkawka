<div align="center"><img src="https://github.com/user-attachments/assets/ed6dfeea-a984-49e8-a621-8d6ae521c760" alt="cedinia_logo" width="600" /></div>

---

# 本仓库是 Fork：`AsCrovo/czkawka` — Cedinia 中文增强版

> This repository is a community fork of [`qarmin/czkawka`](https://github.com/qarmin/czkawka). The upstream English documentation below is kept **completely unchanged**; this fork only layers the Android-side (Cedinia) improvements documented in this section. Desktop frontends (Krokiet / Czkawka GTK) behave exactly as upstream.

上游 `qarmin/czkawka` 的原始说明、MIT / GPL-3.0 / CC BY 4.0 许可与 AI usage 声明均在下文**完整保留**，本 fork 仅在其上叠加以下 **Android 端（Cedinia）改进**。

## 一、内嵌中文字体 `Cedinia CJK` —— 彻底解决中文豆腐块（□）

上游安卓包依赖系统默认字体渲染界面，在缺少 CJK 字形的设备或 ROM 上，中文会显示为豆腐块（□）。本 fork 将子集字体 **`cedinia/assets/fonts/cedinia-cjk.ttf`**（约 3.7 MB）直接编译进 APK 并全局注册，**无需设备预装中文字体**即可正常显示中文，从根本上消除豆腐块问题。

- **字库覆盖**：**GB2312 全集 6763 个汉字** + 常用中文标点 + 完整 ASCII／拉丁字符，按简体中文界面与文件名场景取子集，在体积与覆盖率之间取得平衡。
- **许可**：字库随 `OFL.txt` 一并分发，遵循 SIL Open Font License 1.1，可自由使用与再分发。
- **边界**：繁体中文字与生僻字（超出 GB2312 子集）仍回退到系统字体渲染，但**简体中文界面与绝大多数中英文混合文件名不再出现 □**。

## 二、相似图片批量移动 —— 防小米云同步「双份」

相似图片扫描结果页新增**移动（Move）**操作，可将选中的相似图片批量移动到指定目录以便快速清理重复图。核心难点是**不能触发云相册重新上传**，因此采用分车道策略：

**1）Android 10+ 主车道：MediaStore 原子移动**

通过 `ContentResolver.update` 更新 `RELATIVE_PATH` 与 `DISPLAY_NAME` 直接改写媒体库记录，这是一次**原子重索引**而非「删除 + 新建」。小米相册等云同步服务因此**看不到文件消失与重建**，不会把移动后的图片当作新文件再上传一份，从根本上避免云端出现双份副本（防小米云同步双份）。

**2）批量授权：`createWriteRequest`**

首次遇到 `SecurityException` 时，将剩余批次升级为一次 `MediaStore.createWriteRequest()` 批量授权（由无头 `CediniaWriteRequestFragment` 承载）。**用户拒绝则整批中止**，绝不静默退化为普通文件移动。

**3）`std::fs` 兜底车道**

桌面端、跨卷移动、非标准目录，以及未被 MediaStore 索引的文件，统一走加固后的文件移动：先尝试 `rename`；失败则流式复制，并**校验字节长度、保留 `lastModified`** 后才删除源文件；任何半成品目标文件都会被清理。

**4）绝不误删**

全程只按**路径**扫描与操作文件，**从不使用 `ContentResolver.delete(by _ID)`**。因为在 Android 11+ FUSE 下，旧媒体库记录可能已指向移动后的新文件，按 ID 删除会直接毁掉刚移动的图片。

**5）设置页开关**

设置中可切换是否启用 MediaStore 车道；遇到特定 ROM 兼容性问题时可退回纯文件移动（`std::fs` 兜底）。

## 三、相似图片移动目标选择器（SAF）与路径规范化修复

- **上次目标一键复用**：目标路径持久化于设置（`move_last_target`），下次移动可一键沿用，无需重复选择；从未选择过时给出「尚未选择目标」的本地化提示。
- **系统 SAF 目录选择器**：通过 `ACTION_OPEN_DOCUMENT_TREE` 调用系统目录选择器，由无头 **`CediniaPickerFragment`** 承载（`REQ_MOVE_TARGET` / tag `cedinia_picker_move`），**兼容 NativeActivity 宿主**。早期实现的「选择其他文件夹」按钮点击无反应，根因是 `CediniaFilePicker` 缺少 `pickMoveTargetDirectory` 方法，JNI 调用抛出的 `NoSuchMethodError` 被日志吞掉，且回调只挂在 `CediniaActivity.onActivityResult` 上 —— NativeActivity 宿主永远收不到。现已补齐带正确 `(Landroid/app/Activity;Ljava/lang/String;)V` 描述符的 `pickMoveTargetDirectory(Activity[, String])`，并保留文本输入 `AlertDialog` 作为兜底。
- **路径规范化**：将 `/sdcard`、`/storage/self/primary` 统一映射到 `/storage/emulated/0`，使解析出的路径与 MediaStore 的 `_DATA` 列一致；同时接受 `home:/Downloads/raw` 形式的 tree URI。`content://` 形式的选择会被**拒绝并给出本地化提示**，而不再静默存下一个不可用的目标。
- **直接新建子目录**：选择面板内可直接新建子文件夹（带路径穿越校验），「选目录 + 建目录」一次完成。
- **画廊修复**：删除或移动后仅剩一张图片的分组会被整体剔除（此前只清理空分组，会残留不可用的一图卡片）；同时修复重建扁平列表时丢失 `val_int` 与 `is_reference` 字段的问题，确保删除或移动后继续使用按大小/分辨率/智能勾选不会异常崩溃。

## 四、智能勾选 / 规则勾选（v1.1.0 / 12.0.3）

在全部 **4 个分组工具**（相似图片、重复文件、重复音乐、相似视频）的「选择」菜单顶部新增高亮入口 **「智能勾选...」**，支持组合目录偏好与回退排序链进行一键批量勾选：

- **自动提取目录偏好**：从当前扫描结果中自动提取所有涉及多图组的文件夹（按跨组出现次数降序排列，附组数徽章），点击即可在 **保留 / 不限 / 勾选** 三态间切换，无需手动输入路径；提供「重置」按钮。
- **同目录 / 平局回退链**：支持 **首选 + 次选** 两级条件（最高/最低分辨率仅相似图片可见、最大/最小文件、最新/最旧修改时间、最短/最长文件名按去扩展名字符数比较），平局时按完整路径字典序兜底，结果确定可复现。
- **安全护栏与去重模式**：默认开启 **「每组至少保留 1 项」** 护栏并遵守参考目录保护（参考项永远不被勾选）；可选 **「保留目录内互不淘汰」** 开关（默认关闭，即严格去重每组仅留 1 项）。
- **实时预览与偏好持久化**：调整目录或规则时实时显示预计勾选数量与涉及组数；上次使用的回退规则偏好自动保存至 `cedinia_settings.json`。
- **完整中文字形覆盖**：全部新增简体中文文案已校验 100% 落在内嵌 `cedinia-cjk.ttf` 子集中（无豆腐块），下拉箭头采用纯矢量绘制。

## 五、快速跳转到下一个已选中文件（v1.2.0 / 12.0.4）

在结果文件多、勾选分散时，只需点击底部左侧浮动胶囊按钮即可快速循环定位到已勾选的文件，无需在长列表中逐屏翻找：

- **紧凑防溢出入口**：仅在存在已选中项（`selected_count > 0`）时出现在底部左侧（与右下角扫描按钮对称），不挤占窄屏手机顶部操作栏；显示向下矢量箭头、短文案与 `当前序号/总数` 进度角标。
- **列表页全工具支持**：适用于相似图片列表、重复文件、相似视频、重复音乐及全部单列表工具；按当前游标向后循环查找下一个已选中行，精确计算 Y 坐标并滚动至可视区中上部，同时给出短暂的高亮底色与边框反馈。
- **相似图片画廊页支持**：按分组/卡片顺序向后循环查找下一张已选中图片，同时完成纵向滚动定位到对应分组和横向滚动定位到目标卡片，并显示清晰的卡片与分组聚焦高亮框。
- **安全边界重置**：全选、取消全选、智能勾选、删除、移动、重命名、清理 EXIF、切换工具页、切换列表/画廊视图及重新扫描时自动重置跳转游标，仅剩 1 个已选中项时仍可反复跳回并重新高亮。
- **版本号同步**：同步更新应用版本至 `12.0.4`（`versionCode` 同步递增），并修正设置页中遗留显示的旧版本号。

## 六、智能勾选新增「按扩展名偏好」回退规则（v1.3.0 / 12.0.5）

在智能勾选面板的「同目录 / 平局回退规则」中，首选与次选下拉选项均新增 **「按扩展名偏好」**，支持在同目录或平局时优先按文件格式决定保留或勾选（例如同分辨率下留 `.png`、勾 `.jpg`）：

- **自动提取扩展名**：从当前分组扫描结果自动提取所有出现过的扩展名（大小写统一小写，如 `.JPG`/`.jpg` 归一化为 `.jpg`，无扩展名单独显示为「无扩展名」），按出现组数与项数降序排列。
- **紧凑三态面板**：仅当首选或次选选为「按扩展名偏好」时在回退选择器下方展开，点击一键切换 **保留 / 不限 / 勾选** 三态并实时刷新预计勾选数；提供「重置」按钮，使用限高可滚动 `ListView` 适配竖屏手机；仅 1 种扩展名时显示简短提示。
- **完整规则联动**：作为首选时先按扩展名偏好排序再走次选与路径兜底，作为次选时先按首选排序再按扩展名偏好破平局；与参考目录保护、每组至少保留 1 项安全护栏、保留目录内互不淘汰开关及 4 个分组工具全部兼容，回退规则选择自动持久化。
- **版本号同步**：应用版本递增至 `12.0.5`（`versionCode` 递增至 `5`）。

## 七、智能勾选全回退条件核查与回归测试（v1.3.1 / 12.0.6）

针对「保留最短文件名 / 保留最长文件名」方向反馈，对 `smart_select.rs`、`selection.rs`、`smart_selection_sheet.slint` 与中英文 `cedinia.ftl` 进行了全链路核查：

- **核查结论**：代码层面全部 9 个回退条件（分辨率最高/最低、文件最大/最小、日期最新/最旧、文件名最短/最长、按扩展名偏好）在 `has_resolution=true`（相似图片）与 `has_resolution=false`（重复文件/相似视频/重复音乐）两种场景下的排序方向、下拉索引映射、文案键与 `checked` 保留/勾选语义均一一对应，未发现反转或索引错位。
- **抽取纯函数并补充回归测试**：将下拉索引映射抽离为 `Tiebreaker::resolve_indices` 与 `Tiebreaker::indices_from_config` 供 `selection.rs` 复用，并新增回归测试覆盖 `NameShortestKeep` / `NameLongestKeep`（含 `a.jpg` vs `very_long_name.jpg` 与中文文件名）、全部 9 个 `Tiebreaker` 变体的正反向输入以及双场景索引往返映射。
- **排查提示**：文件名长度按去扩展名字符数（stem）比较（例如 `photo.jpg` 与 `photo.jpeg` 去扩展名同为 5 字符，会继续走次选规则或完整路径字典序，`photo.jpeg` 排在 `photo.jpg` 之前）；同时界面中**被勾选（高亮）表示待删除/待移动，未勾选表示保留**。
- **版本号同步**：应用版本递增至 `12.0.6`（`versionCode` 递增至 `6`）。

## 八、全面体检修复与体验视觉升级（v1.4.0 / 12.1.0）

针对移动端高频清理场景完成全量 P0 隐患修复与 P1 体验/视觉升级：

- **并发与数据安全（P0）**：
  - 列表视图新增删除/操作进度遮罩与停止按钮；删除完成事件绑定发起时的工具类型，彻底防止途中切换工具误删新列表；重命名失败项保留在列表中供重试；修复 EXIF 清理确认按钮误显示红色「删除」的问题，改为「清理 EXIF」。
  - 扫描任务改为 UI 侧单源 `scan_id`，所有结果回调均在主线程闭包内校验代次；引入独立 `thumb_gen` 与路径校验，删除/移动重排画廊后自动取消旧缩略图线程，杜绝缩略图贴错卡片；移除非测试 `.unwrap()`。
  - Android `moveToFolder` 增加并发重入拒绝保护，修复 `CediniaWriteRequestFragment` 在 Activity 分离时漏回调导致的遮罩卡死；`volumeRootOf` 补齐 `/storage/self/primary` 映射；`moveFileHardened` 流式复制补充 `fsync`；新建子文件夹后立即持久化；将「已在目标目录跳过」与真实失败分离，状态栏独立显示跳过数与普通移动兜底数；启动 MediaStore 批量移动时进度从 `0 / N` 开始。
  - 对比页（`ImageCompare`）禁止勾选参考目录文件（改为只读 `R` 徽标），画廊删除前/执行前补充 `!is_reference` 纵深防御。
  - 简体中文 `zh-CN` 纳入自动语言检测并统一 `detect_os_language_idx` 与 `apply_language_preference` 逻辑，根治“首次中文、改设置重启变英文”的问题。
  - 智能勾选面板改为草稿开关（取消时自动回滚）、保护次选分辨率规则不被非相似图工具覆盖，并缓存 `SmartItem` 快照消除大结果集切换卡顿。
  - 补齐 `zh-CN` 缺失的 10 个磁盘占用（Disk Usage）翻译键，修复「选择/取消选择」多余句点、底部导航遗漏「相似视频」入口、`FileRow` 越界守卫及 Android 目录选取去重。
- **性能、交互与视觉升级（P1）**：
  - 收紧移动端缩略图内存预算并增加 256MB 磁盘 LRU 淘汰上限；缩放改用 `Bilinear`、磁盘缓存改为 JPEG 85 提速省空间；UI 定时器每帧最多回填 12 张缩略图防卡顿；对比页缓存已加载图像供「差异」模式复用并用整数 `isqrt` 加速。
  - 智能勾选面板与选择菜单改为限高可滚动布局（成对选择项合并为双列），小屏永不裁按钮；扩大开关/重置按钮触控热区；移动目标面板去除重复主按钮并按错误/警告着色提示。
  - 新增 7 个统一风格矢量 SVG 图标替换 `"X"`、`"🏷"`、圆圈内的 `"确定"` 与播放/停止 Emoji；列表/画廊删除弹窗显示预计释放空间与整组清空警告；画廊空状态补齐无权限引导；列表底部增加 84px 安全留白。
  - 优化亮色主题对比度（导航激活色、禁用文字色、独立 `row_reference` 色、对比关闭按钮亮色适配）；修复 `TopAppBar` 扫描呼吸点静止 Bug；`SegmentRow` 增高至 36px 并支持换行；微调 CJK 字号呼吸感并清理波兰语残留默认值。
  - `JumpSelectedFab` 升级为双向紧凑胶囊（上一个 / 下一个），支持前向与后向循环跳转并强化画廊横向滚动同步。
  - 清理 `directories_screen.slint` 布局 `20000px` hack 与 `Divider` 定位问题，统一遮罩透明度；优化外部存储卷名称显示。
- **版本号同步**：应用版本递增至 `12.1.0`（`versionCode` 递增至 `7`）。

## 九、智能勾选下拉菜单触控与重开修复（v1.4.1 / 12.1.1）

修复智能勾选弹窗「同目录 / 平局回退规则」中「首选」「次选」下拉菜单的两个交互缺陷：

- **修复选中后无法重新展开**：此前 `CompactRulePicker` 将 `expanded` 声明为 `in-out` 并在选中项点击时直接赋值 `root.expanded = false;`，会永久破坏父组件传入的单向绑定 `expanded: root.primary_expanded / secondary_expanded`，导致再次点击标题无法展开。现改为只读 `in property <bool> expanded` 并由父组件在 `option_selected` 回调中收起，同时在关闭/取消/应用时显式重置展开状态。
- **修复下拉菜单有时无法滑动**：此前 `CompactRulePicker` 在外层 `Flickable` 内嵌套了垂直 `ListView`，在 Android 触控下两者竞争垂直滑动手势。现参考设置页 `DropdownRow` 改为内联手风琴 `VerticalLayout`（7-10 项无需虚拟化），统一交由外层 `Flickable` 顺畅滑动；同时为选项、文件夹、扩展名行补充 8px 拖动防误触判断，并为外层 `Flickable` 增加基于内容溢出的 `interactive` 约束。
- **版本号同步**：应用版本递增至 `12.1.1`（`versionCode` 递增至 `8`）。

## 十、固定发布签名 - 支持覆盖安装升级

CI 使用**固定签名配置**构建 Release APK（keystore 由仓库 Secrets 注入，且 dev / rdebug / release 各签名 profile **共用同一密钥**），因此后续版本**可直接覆盖安装升级**，无需卸载、不会丢失应用数据。

下载后可校验 APK 是否由本 fork 正式构建：

- **证书 DN**：`CN=Cedinia, OU=Personal, O=AsCrovo, L=Beijing, ST=Beijing, C=CN`
- **证书 SHA-256**：`6258ecde0075e156bdb9dc64c51d78a605f191329688ad75d6602058d19985fa`

## 下载指引

请从**本 fork 的 Releases 页面**下载 APK：

**https://github.com/AsCrovo/czkawka/releases**

> ⚠️ **务必区分上游官方夜间包**：上游 [`qarmin/czkawka` Releases](https://github.com/qarmin/czkawka/releases) 提供的是**官方夜间包**（`Nightly` tag，每日滚动覆盖，**不含**上述内嵌 CJK 字体、相似图片移动与智能勾选功能）。本 fork 的版本使用独立 tag（自 `cedinia-cjk-v1.0.0` 起）并附 `SHA256SUMS.txt`。两者**签名不同，不能互相覆盖安装**，请勿混用。

每个 Release 包含两个资产：

| 资产 | 说明 |
| --- | --- |
| `cedinia-cjk-release.apk` | aarch64 Release APK（固定签名，可覆盖升级） |
| `SHA256SUMS.txt` | 校验和文件，格式为 `<sha256>  cedinia-cjk-release.apk` |

校验方式（任选其一）：

```bash
sha256sum -c SHA256SUMS.txt
```

```powershell
Get-FileHash .\cedinia-cjk-release.apk -Algorithm SHA256
```

---

Cedinia is a new Android touch friendly GUI frontend for Czkawka Core, built with Slint.

Supports the same scanning tools as Krokiet (duplicates, similar images and videos, empty files and folders, large files, invalid extensions, duplicate music, and more). The only missing features are similar video detection based on frames, detection of corrupted video files, and video optimization, all of which require FFmpeg.

The name refers to the Battle of Cedynia in 972, a victory that was significant for the early Polish state.

<div align="center"><img src="https://github.com/user-attachments/assets/d1e486a2-1d11-4df8-9fff-0e0af2d003da" alt="cedinia_logo" width="1000" /></div>

## Installation

The easiest way to install it (at least for now) is to download the latest release APK from the releases page: https://github.com/qarmin/czkawka/releases

Alternatively, you can download the latest nightly build here: https://github.com/qarmin/czkawka/releases/download/Nightly/cedinia.apk

There is currently no distribution via F-Droid, Google Play Store, or any other app store, but I am open to suggestions and contributions in this area.

Other OS support, such as iOS, is not planned at this time (although it is likely possible to port it manually)

## Compilation / Setup

The build process is relatively complex and documentation is limited. You can refer to the Android GitHub workflow for more details, but complete and up-to-date instructions are still missing.

## Known issues and missing features

- Keyboard support currently has multiple issues due to bugs in Slint
- Only portrait mode is supported with specific aspect ratios, which may cause issues on some devices, especially tablets  

## AI usage

Because this project touches parts of Android I am not deeply familiar with, I used AI assistance during development, mainly for the bridge code between this application and Android via `jni-rs`. The code was carefully tested.

## License

The code is licensed under the MIT license, however the overall project is distributed under GPL-3.0 due to Slint licensing restrictions.

All icons and images are licensed under the [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) license.
