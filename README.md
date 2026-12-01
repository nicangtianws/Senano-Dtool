# 简介
比星奏跑的更快的下载器（并非XD）
使用Rust+Gpui实现的一个轻量级下载器，仅支持解析Url下载，前台常驻小于100M，后台常驻小于50M。

![主界面](doc/img/MainView.png)

![设置](doc/img/Settings.png)

## 打包与发布

支持平台：**Windows**、**Linux**（macOS 待接入）。

### 1. 本地打包（Windows 便携版）

`scripts/package.ps1` 会先执行 `cargo build --release`（LTO + strip），再把产物复制到
`dist/` 并生成 SHA256 校验：

```powershell
# 仅便携版 exe + SHA256SUMS.txt
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/package.ps1

# 指定版本并额外生成 zip（exe + SHA256SUMS）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/package.ps1 -Version 0.1.0 -Zip
```

### 2. NSIS 安装器（免管理员，per-user 安装）

安装脚本位于 `scripts/SenanoDtool.nsi`（安装到 `%LOCALAPPDATA%\Programs\Senano Dtool`，
含开始菜单快捷方式与卸载器，卸载时保留用户数据）。需要先安装 [NSIS](https://nsis.sourceforge.io/)，
然后：

```bash
cd scripts
makensis SenanoDtool.nsi                  # 使用脚本内默认相对路径，版本取默认 0.0.0
# 或显式指定版本与输入/输出路径（CI 采用此方式）：
makensis /DVERSION=0.1.0 \
  /DSRC_EXE=..\target\release\senano-gpui-dltool-ai.exe \
  /DSETUP_EXE=..\dist\SenanoDtool-0.1.0-win64-setup.exe \
  SenanoDtool.nsi
```

> 注意：脚本含非 ASCII 注释，必须保持 **UTF-8 带 BOM** 编码，否则 makensis 会报
> `Bad text encoding`（Windows 下编辑时留意别被存成无 BOM 的 UTF-8）。

### 3. CI 自动构建（GitHub Actions）

`.github/workflows/build.yml` 负责 Linux / Windows 矩阵构建：

| 触发 | 行为 |
| --- | --- |
| `push` / `pull_request` | release 构建 + 测试 + 打包，产物上传为 Artifact |
| 标签 `v*`（如 `v0.1.0`） | 构建后自动发布 GitHub Release（合并两个平台的 SHA256SUMS.txt） |
| `workflow_dispatch` | 手动触发，可通过输入项 `version` 覆盖版本号（默认取 `Cargo.toml`） |

Linux 构建所需系统依赖（X11/XCB/Wayland/xkbcommon/fontconfig/gtk3 等）详见 workflow 中的
「Install Linux system dependencies」步骤，本地 Linux 构建需自行安装等价包。

### 4. 发布产物

| 平台 | 文件 | 说明 |
| --- | --- | --- |
| Windows | `SenanoDtool-<Version>-win64.exe` | 便携版单文件（图标已嵌入） |
| Windows | `SenanoDtool-<Version>-win64.zip` | 便携版 exe + SHA256SUMS |
| Windows | `SenanoDtool-<Version>-win64-setup.exe` | NSIS 安装器（免管理员） |
| Linux | `SenanoDtool-<Version>-linux-x86_64` | 便携版单文件 |
| Linux | `SenanoDtool-<Version>-linux-x86_64.tar.gz` | 便携版 + SHA256SUMS |
| 通用 | `SHA256SUMS.txt` | 各平台 SHA256 校验清单 |
