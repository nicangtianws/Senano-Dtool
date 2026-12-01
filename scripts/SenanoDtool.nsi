; Senano Dtool  Windows 安装器（NSIS 3.x + Modern UI 2）
;
; 由 CI 调用 makensis 编译，关键路径与版本通过 /D 宏传入：
;   makensis /DVERSION=0.1.0 /DSRC_EXE=D:\...\senano-gpui-dltool-ai.exe
;            /DSETUP_EXE=D:\...\SenanoDtool-0.1.0-win64-setup.exe SenanoDtool.nsi
;
; 设计为 per-user（免管理员）安装：
;   - 安装目录  $LOCALAPPDATA\Programs\<AppName>
;   - 卸载信息写 HKCU，不触碰 HKLM
;   - 卸载时保留用户数据（%APPDATA%\Senano Dtool 与下载内容）

Unicode true

!include "MUI2.nsh"
!include "LogicLib.nsh"

; ---- 编译期宏（缺省值便于本机手工测试；CI 一律通过 /D 覆盖）----
!define APP_NAME    "Senano Dtool"
!define APP_EXE     "senano-gpui-dltool-ai.exe"
!define PUBLISHER   "Senano Dtool"
!ifndef VERSION
  !define VERSION   "0.0.0"
!endif
; makensis 的工作目录为 scripts，故相对路径基于该目录
!ifndef SRC_EXE
  !define SRC_EXE   "..\target\release\${APP_EXE}"
!endif
!ifndef SETUP_EXE
  !define SETUP_EXE "..\dist\SenanoDtool-${VERSION}-win64-setup.exe"
!endif
!define APP_ICON    "..\assets\app-icon.ico"

!define UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${APP_NAME}"
!define UNINST_ROOT_KEY HKCU

; ---- 安装器基本信息 ----
Name "${APP_NAME}"
OutFile "${SETUP_EXE}"

InstallDir "$LOCALAPPDATA\Programs\${APP_NAME}"
InstallDirRegKey HKCU "Software\${APP_NAME}" "InstallDir"
RequestExecutionLevel user

; 文件版本信息（VERSION 按 X.Y.Z 传参，补 .0 凑足 A.B.C.D）
VIAddVersionKey "ProductName"    "${APP_NAME}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${APP_NAME} Installer"
VIAddVersionKey "FileVersion"     "${VERSION}"
VIAddVersionKey "CompanyName"     "${PUBLISHER}"
VIAddVersionKey "LegalCopyright"  "Copyright (c) ${PUBLISHER}"
VIProductVersion "${VERSION}.0"
VIFileVersion "${VERSION}.0"

; ---- UI ----
Icon "${APP_ICON}"
!define MUI_ICON "${APP_ICON}"
!define MUI_UNICON "${APP_ICON}"
!define MUI_ABORTWARNING

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "SimpChinese"
!insertmacro MUI_LANGUAGE "English"

; per-user 安装：外壳变量一律取“当前用户”上下文
Section "Install"
  SetShellVarContext current

  SetOutPath "$INSTDIR"

  ; 主程序（保持原始文件名，进程名/互斥体/日志名等与正式安装一致）
  File "${SRC_EXE}"

  ; 卸载器
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; 控制面板 - 程序项（HKCU，per-user）
  WriteRegStr ${UNINST_ROOT_KEY} "${UNINST_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr ${UNINST_ROOT_KEY} "${UNINST_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr ${UNINST_ROOT_KEY} "${UNINST_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr ${UNINST_ROOT_KEY} "${UNINST_KEY}" "DisplayIcon" "$INSTDIR\${APP_EXE}"
  WriteRegStr ${UNINST_ROOT_KEY} "${UNINST_KEY}" "UninstallString" "$INSTDIR\Uninstall.exe"
  WriteRegStr ${UNINST_ROOT_KEY} "${UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegDWORD ${UNINST_ROOT_KEY} "${UNINST_KEY}" "NoModify" 1
  WriteRegDWORD ${UNINST_ROOT_KEY} "${UNINST_KEY}" "NoRepair" 1

  ; 安装目录回溯（供 InstallDirRegKey 下一次升级定位）
  WriteRegStr HKCU "Software\${APP_NAME}" "InstallDir" "$INSTDIR"

  ; 开始菜单快捷方式（per-user）
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\${APP_EXE}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\卸载 ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe"
SectionEnd

Section "Uninstall"
  SetShellVarContext current

  ; 快捷方式
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\卸载 ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  ; 安装的文件（保留 %APPDATA% 用户数据与下载内容）
  Delete "$INSTDIR\Uninstall.exe"
  Delete "$INSTDIR\${APP_EXE}"
  RMDir "$INSTDIR"

  ; 注册表
  DeleteRegKey ${UNINST_ROOT_KEY} "${UNINST_KEY}"
  DeleteRegKey HKCU "Software\${APP_NAME}"
SectionEnd
