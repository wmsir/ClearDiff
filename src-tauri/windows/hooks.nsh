; ClearDiff NSIS Installer Hooks
; FWPT Standard NSIS UI & Overwrite-Upgrade Hooks
; - Right-aligned crisp 3x header banner + HALFTONE HiDPI smoothing (Welcome / Finish / Header)
; - Default-selected overwrite upgrade on PageReinstall (keeps settings & data; uninstall optional)
; - App-branded uninstaller icon
!define FWPT_WINDOWS_DIR "${__FILEDIR__}"
!define /ifndef FWPT_LICENSE_LANGSTRING
!define /ifndef MUI_LANGDLL_WINDOWTITLE "Installer Language / 选择安装语言"
!define /ifndef MUI_LANGDLL_INFO "Please select a language / 请选择安装语言："
!define /ifndef MUI_UNICON "${__FILEDIR__}\..\icons\icon.ico"
!define /ifndef MUI_HEADERIMAGE_RIGHT
!define /ifndef MUI_CUSTOMFUNCTION_GUIINIT FWPT_GuiInit
!define /ifndef MUI_CUSTOMFUNCTION_UNGUIINIT un.FWPT_UnGuiInit
!define /ifndef MUI_PAGE_CUSTOMFUNCTION_SHOW FWPT_WelcomeShow
!define /ifndef MUI_PAGE_CUSTOMFUNCTION_LEAVE FWPT_WelcomeLeave

!macro NSIS_HOOK_PREFINISHPAGE
  !define /ifndef FWPT_HAS_PREFINISHPAGE
  !define MUI_PAGE_CUSTOMFUNCTION_SHOW FWPT_FinishShow
!macroend

!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "${MANUPRODUCTKEY}" "Installer Language" "$LANGUAGE"
  StrCpy $R9 "en"
  StrCmp $LANGUAGE "2052" 0 +2
    StrCpy $R9 "zh-CN"
  StrCmp $LANGUAGE "1028" 0 +2
    StrCpy $R9 "zh-TW"
  StrCmp $LANGUAGE "1031" 0 +2
    StrCpy $R9 "de"
  StrCmp $LANGUAGE "1041" 0 +2
    StrCpy $R9 "ja"
  StrCmp $LANGUAGE "1081" 0 +2
    StrCpy $R9 "hi"
  StrCmp $LANGUAGE "1036" 0 +2
    StrCpy $R9 "fr"
  StrCmp $LANGUAGE "1049" 0 +2
    StrCpy $R9 "ru"
  StrCmp $LANGUAGE "1040" 0 +2
    StrCpy $R9 "it"
  StrCmp $LANGUAGE "1046" 0 +2
    StrCpy $R9 "pt"
  StrCmp $LANGUAGE "2070" 0 +2
    StrCpy $R9 "pt"
  StrCmp $LANGUAGE "1042" 0 +2
    StrCpy $R9 "ko"
  StrCmp $LANGUAGE "1034" 0 +2
    StrCpy $R9 "es"
  StrCmp $LANGUAGE "3082" 0 +2
    StrCpy $R9 "es"
  StrCmp $LANGUAGE "1055" 0 +2
    StrCpy $R9 "tr"
  StrCmp $LANGUAGE "1057" 0 +2
    StrCpy $R9 "id"
  StrCmp $LANGUAGE "1043" 0 +2
    StrCpy $R9 "nl"
  StrCmp $LANGUAGE "1025" 0 +2
    StrCpy $R9 "ar"
  StrCmp $LANGUAGE "1066" 0 +2
    StrCpy $R9 "vi"
  WriteRegStr HKCU "Software\FWPT\ClearDiff" "InstallLocale" "$R9"
  ExecWait '"$INSTDIR\ClearDiff.exe" --register-context-menu $R9'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ExecWait '"$INSTDIR\ClearDiff.exe" --unregister-context-menu'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Classes\AllFilesystemObjects\shell\ClearDiffCompare"
  DeleteRegKey HKCU "Software\Classes\AllFilesystemObjects\shell\ClearDiffSelectLeft"
  DeleteRegKey HKCU "Software\Classes\AllFilesystemObjects\shell\ClearDiffCompareWithLeft"
!macroend
