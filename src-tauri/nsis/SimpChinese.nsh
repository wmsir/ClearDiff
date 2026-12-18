LangString addOrReinstall ${LANG_SIMPCHINESE} "覆盖安装 / 修复当前版本（保留个人配置与数据）"
LangString alreadyInstalled ${LANG_SIMPCHINESE} "检测到已安装版本"
LangString alreadyInstalledLong ${LANG_SIMPCHINESE} "检测到系统中已安装 ${PRODUCTNAME} ${VERSION}。您可以直接覆盖修复安装（保留配置与数据），或选择卸载当前版本。"
LangString appRunning ${LANG_SIMPCHINESE} "${PRODUCTNAME} 正在运行！请先关闭后再试。"
LangString noPermissionToCloseApp ${LANG_SIMPCHINESE} "权限不足，无法关闭 ${PRODUCTNAME}，请手动关闭后再试。"
LangString appRunningOkKill ${LANG_SIMPCHINESE} "${PRODUCTNAME} 正在运行！$\n点击「确定」自动关闭并继续安装。"
LangString chooseMaintenanceOption ${LANG_SIMPCHINESE} "选择覆盖修复或卸载操作。"
LangString chooseHowToInstall ${LANG_SIMPCHINESE} "支持直接覆盖升级（保留配置与数据），或先卸载旧版。"
LangString choowHowToInstall ${LANG_SIMPCHINESE} "支持直接覆盖升级（保留配置与数据），或先卸载旧版。"
LangString createDesktop ${LANG_SIMPCHINESE} "创建桌面快捷方式"
LangString dontUninstall ${LANG_SIMPCHINESE} "直接覆盖安装（推荐，保留个人配置与数据）"
LangString dontUninstallDowngrade ${LANG_SIMPCHINESE} "直接覆盖安装（此安装程序禁止未卸载直接降级）"
LangString failedToKillApp ${LANG_SIMPCHINESE} "无法终止 ${PRODUCTNAME}。请手动关闭后再试。"
LangString installingWebview2 ${LANG_SIMPCHINESE} "正在安装 WebView2 运行时..."
LangString newerVersionInstalled ${LANG_SIMPCHINESE} "检测到系统中已安装更新版本的 ${PRODUCTNAME}。您可以选择直接覆盖安装（保留配置与数据），或先卸载后再安装。"
LangString older ${LANG_SIMPCHINESE} "旧版本"
LangString olderOrUnknownVersionInstalled ${LANG_SIMPCHINESE} "检测到系统中已安装旧版本 ${PRODUCTNAME}。默认支持直接覆盖升级并保留个人配置与数据，也可选择先卸载旧版再安装。"
LangString silentDowngrades ${LANG_SIMPCHINESE} "降级操作在此安装程序上已禁用，无法进行静默安装，请使用图形向导界面。$\n"
LangString unableToUninstall ${LANG_SIMPCHINESE} "无法卸载旧版本！"
LangString uninstallApp ${LANG_SIMPCHINESE} "卸载 ${PRODUCTNAME}"
LangString uninstallBeforeInstalling ${LANG_SIMPCHINESE} "先卸载旧版本，再全新安装"
LangString unknown ${LANG_SIMPCHINESE} "未知版本"
LangString webview2AbortError ${LANG_SIMPCHINESE} "无法安装 WebView2 运行时！应用依赖此组件运行，请重新运行安装程序。"
LangString webview2DownloadError ${LANG_SIMPCHINESE} "错误：无法下载 WebView2 运行时 - $0"
LangString webview2DownloadSuccess ${LANG_SIMPCHINESE} "WebView2 引导程序下载成功"
LangString webview2Downloading ${LANG_SIMPCHINESE} "正在下载 WebView2 引导程序..."
LangString webview2InstallError ${LANG_SIMPCHINESE} "错误：安装 WebView2 失败，错误代码：$1"
LangString webview2InstallSuccess ${LANG_SIMPCHINESE} "成功安装 WebView2 运行时"
LangString deleteAppData ${LANG_SIMPCHINESE} "同时删除个人应用数据（谨慎勾选）"

; ============================================================================
; FWPT Unified HiDPI HALFTONE Bitmap Renderer & Overwrite-Upgrade Default Hook
; Compiled once after Var ReinstallPageCheck and MUI2 page declarations.
; ============================================================================
!ifndef FWPT_RUNTIME_HELPERS_DEFINED
!define FWPT_RUNTIME_HELPERS_DEFINED

!macro FWPT_DEFINE_SMOOTH_BITMAP UN
; Stack IN (push order): hwndCtrl, bmpPath, saveBack (1 = overwrite bmpPath with DPI-native DIB)
; Stack OUT: new HBITMAP (or 0 if skipped / failed)
Function ${UN}FWPT_ApplySmoothBitmap
  Exch $2 ; saveBack
  Exch
  Exch $1 ; bmpPath
  Exch 2
  Exch $0 ; hwndCtrl
  Push $3
  Push $4
  Push $5
  Push $6
  Push $7
  Push $8
  Push $9
  Push $R0
  Push $R1
  Push $R2
  Push $R3
  Push $R4
  Push $R5
  Push $R6
  Push $R7
  Push $R8
  Push $R9

  StrCpy $R9 0

  ${If} $0 P= 0
  ${OrIfNot} ${FileExists} "$1"
    Goto fwpt_bmp_done_${UN}
  ${EndIf}

  ; 1. Query destination static control client size in exact DPI-scaled pixels
  System::Call '*(i0,i0,i0,i0)p.r3'
  System::Call 'USER32::GetClientRect(pr0, pr3)i.r4'
  System::Call '*$3(i,i,i.r5,i.r6)' ; $5=dstW, $6=dstH
  System::Free $3
  ${If} $4 = 0
  ${OrIf} $5 <= 0
  ${OrIf} $6 <= 0
    Goto fwpt_bmp_done_${UN}
  ${EndIf}

  ; 2. Load full-resolution 3x BMP without Windows nearest-neighbor stretching
  ; IMAGE_BITMAP=0, LR_LOADFROMFILE(0x10)|LR_CREATEDIBSECTION(0x2000)=0x2010
  System::Call 'USER32::LoadImage(p0, tr1, i0, i0, i0, i0x2010)p.r7'
  ${If} $7 P= 0
    Goto fwpt_bmp_done_${UN}
  ${EndIf}

  ; 3. Read source bitmap dimensions (compatible with both x86 and x64/arm64)
  System::Call '*(i0,i0,i0,i0,&i2 0,&i2 0,p0,p0)p.r3'
  System::Call 'GDI32::GetObject(pr7, i24, pr3)i.r4'
  ${If} $4 = 0
    System::Call 'GDI32::GetObject(pr7, i32, pr3)i.r4'
  ${EndIf}
  System::Call '*$3(i,i.r8,i.r9)' ; $8=srcW, $9=srcH
  System::Free $3
  ${If} $4 = 0
  ${OrIf} $8 <= 0
  ${OrIf} $9 <= 0
    System::Call 'GDI32::DeleteObject(pr7)'
    Goto fwpt_bmp_done_${UN}
  ${EndIf}

  ; Already exact pixel match -> no resample required
  ${If} $8 = $5
  ${AndIf} $9 = $6
    System::Call 'GDI32::DeleteObject(pr7)'
    Goto fwpt_bmp_done_${UN}
  ${EndIf}

  ; 4. Create 24-bit bottom-up DIBSection of exact (dstW, dstH)
  IntOp $R1 $5 * 3
  IntOp $R1 $R1 + 3
  IntOp $R1 $R1 / 4
  IntOp $R1 $R1 * 4 ; 4-byte aligned stride
  IntOp $R2 $R1 * $6 ; biSizeImage

  System::Call '*(i40, ir5, ir6, &i2 1, &i2 24, i0, iR2, i0, i0, i0, i0)p.R3'
  System::Call 'USER32::GetDC(pr0)p.R4'
  System::Call 'GDI32::CreateDIBSection(pR4, pR3, i0, *p.R5, p0, i0)p.R6'
  ${If} $R6 P= 0
    System::Call 'USER32::ReleaseDC(pr0, pR4)'
    System::Free $R3
    System::Call 'GDI32::DeleteObject(pr7)'
    Goto fwpt_bmp_done_${UN}
  ${EndIf}

  ; 5. Smooth anti-aliased HALFTONE StretchBlt
  System::Call 'GDI32::CreateCompatibleDC(pR4)p.R7'
  System::Call 'GDI32::CreateCompatibleDC(pR4)p.R8'
  System::Call 'GDI32::SelectObject(pR7, pr7)p.R0'
  Push $R0 ; oldSrc
  System::Call 'GDI32::SelectObject(pR8, pR6)p.R0'
  Push $R0 ; oldDst

  System::Call 'GDI32::SetStretchBltMode(pR8, i4)' ; HALFTONE
  System::Call 'GDI32::SetBrushOrgEx(pR8, i0, i0, p0)'
  System::Call 'GDI32::StretchBlt(pR8, i0, i0, ir5, ir6, pR7, i0, i0, ir8, ir9, i0x00CC0020)i.R0'
  System::Call 'GDI32::GdiFlush()'

  Pop $R0 ; oldDst
  System::Call 'GDI32::SelectObject(pR8, pR0)'
  Pop $R0 ; oldSrc
  System::Call 'GDI32::SelectObject(pR7, pR0)'
  System::Call 'GDI32::DeleteDC(pR7)'
  System::Call 'GDI32::DeleteDC(pR8)'
  System::Call 'USER32::ReleaseDC(pr0, pR4)'
  System::Call 'GDI32::DeleteObject(pr7)'

  ; 6. Optionally save the exact DPI-scaled 24-bit BMP back to $PLUGINSDIR so
  ;    Finish page loads it 1:1 without nearest-neighbor stretching on all Tauri versions
  ${If} $2 = 1
  ${AndIf} $R5 P<> 0
    IntOp $R4 $R2 + 54 ; bfSize
    System::Call '*(&i2 0x4D42, iR4, &i2 0, &i2 0, i54)p.R7'
    System::Call 'KERNEL32::CreateFile(tr1, i0x40000000, i0, p0, i2, i0x80, p0)p.R8'
    ${If} $R8 P<> -1
      System::Call 'KERNEL32::WriteFile(pR8, pR7, i14, *i.R0, p0)'
      System::Call 'KERNEL32::WriteFile(pR8, pR3, i40, *i.R0, p0)'
      System::Call 'KERNEL32::WriteFile(pR8, pR5, iR2, *i.R0, p0)'
      System::Call 'KERNEL32::CloseHandle(pR8)'
    ${EndIf}
    System::Free $R7
  ${EndIf}
  System::Free $R3

  ; 7. Swap crisp bitmap into static control and free previous bitmap
  SendMessage $0 ${STM_SETIMAGE} ${IMAGE_BITMAP} $R6 $R0
  ${If} $R0 P<> 0
    System::Call 'GDI32::DeleteObject(pR0)'
  ${EndIf}
  StrCpy $R9 $R6

  fwpt_bmp_done_${UN}:
  StrCpy $0 $R9
  Pop $R9
  Pop $R8
  Pop $R7
  Pop $R6
  Pop $R5
  Pop $R4
  Pop $R3
  Pop $R2
  Pop $R1
  Pop $R0
  Pop $9
  Pop $8
  Pop $7
  Pop $6
  Pop $5
  Pop $4
  Pop $3
  Exch $0 ; top of stack = return HBITMAP
  Exch 2
  Pop $1
  Pop $2
FunctionEnd
!macroend

!insertmacro FWPT_DEFINE_SMOOTH_BITMAP ""
!insertmacro FWPT_DEFINE_SMOOTH_BITMAP "un."

Function FWPT_GuiInit
  ${If} ${FileExists} "$PLUGINSDIR\modern-header.bmp"
    Push $0
    Push $mui.Header.Image
    Push "$PLUGINSDIR\modern-header.bmp"
    Push 0
    Call FWPT_ApplySmoothBitmap
    Pop $0
    Pop $0
  ${EndIf}
FunctionEnd

Function un.FWPT_UnGuiInit
  ${If} ${FileExists} "$PLUGINSDIR\modern-header.bmp"
    Push $0
    Push $mui.Header.Image
    Push "$PLUGINSDIR\modern-header.bmp"
    Push 0
    Call un.FWPT_ApplySmoothBitmap
    Pop $0
    Pop $0
  ${EndIf}
FunctionEnd

Function FWPT_WelcomeShow
  ${If} ${FileExists} "$PLUGINSDIR\modern-wizard.bmp"
    Push $0
    Push $mui.WelcomePage.Image
    Push "$PLUGINSDIR\modern-wizard.bmp"
    Push 1
    Call FWPT_ApplySmoothBitmap
    Pop $0
    ${If} $0 P<> 0
      StrCpy $mui.WelcomePage.Image.Bitmap $0
    ${EndIf}
    Pop $0
  ${EndIf}
FunctionEnd

!ifdef FWPT_HAS_PREFINISHPAGE
Function FWPT_FinishShow
  ${If} ${FileExists} "$PLUGINSDIR\modern-wizard.bmp"
    Push $0
    Push $mui.FinishPage.Image
    Push "$PLUGINSDIR\modern-wizard.bmp"
    Push 0
    Call FWPT_ApplySmoothBitmap
    Pop $0
    ${If} $0 P<> 0
      StrCpy $mui.FinishPage.Image.Bitmap $0
    ${EndIf}
    Pop $0
  ${EndIf}
FunctionEnd
!endif

; Before PageReinstall appears, default to Overwrite Installation (keeps settings & data)
; when upgrading from an older/unknown version, while keeping uninstall-first selectable.
Function FWPT_WelcomeLeave
  ${If} $ReinstallPageCheck == ""
    Push $0
    Push $1
    ReadRegStr $0 SHCTX "${UNINSTKEY}" "DisplayVersion"
    ${If} $0 == ""
      ReadRegStr $1 SHCTX "${UNINSTKEY}" "UninstallString"
      ${If} $1 != ""
        StrCpy $ReinstallPageCheck 2
      ${Else}
        ReadRegStr $0 HKLM "${UNINSTKEY}" "DisplayVersion"
        ${If} $0 == ""
          ReadRegStr $0 HKCU "${UNINSTKEY}" "DisplayVersion"
        ${EndIf}
      ${EndIf}
    ${EndIf}
    ${If} $0 != ""
      nsis_tauri_utils::SemverCompare "${VERSION}" $0
      Pop $1
      ${If} $1 = 1
        ; Upgrading older -> newer: pre-select Option 2 (Overwrite install, no uninstall)
        StrCpy $ReinstallPageCheck 2
      ${ElseIf} $1 = 0
        ; Same version: pre-select Option 1 (Overwrite / Repair current version)
        StrCpy $ReinstallPageCheck 1
      ${ElseIf} $1 = -1
        ; Downgrading: pre-select Option 2 (Overwrite) when downgrades are allowed
        !if "${ALLOWDOWNGRADES}" == "true"
          StrCpy $ReinstallPageCheck 2
        !endif
      ${EndIf}
    ${EndIf}
    Pop $1
    Pop $0
  ${EndIf}
FunctionEnd

!endif ; FWPT_RUNTIME_HELPERS_DEFINED
