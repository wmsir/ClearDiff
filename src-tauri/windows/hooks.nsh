!macro NSIS_HOOK_POSTINSTALL
  StrCmp $LANGUAGE 1033 cleardiff_ctx_en cleardiff_ctx_zh
cleardiff_ctx_en:
  ExecWait '"$INSTDIR\ClearDiff.exe" --register-context-menu en-US'
  Goto cleardiff_ctx_done
cleardiff_ctx_zh:
  ExecWait '"$INSTDIR\ClearDiff.exe" --register-context-menu zh-CN'
cleardiff_ctx_done:
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ExecWait '"$INSTDIR\ClearDiff.exe" --unregister-context-menu'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Classes\AllFilesystemObjects\shell\ClearDiffCompare"
  DeleteRegKey HKCU "Software\Classes\AllFilesystemObjects\shell\ClearDiffSelectLeft"
  DeleteRegKey HKCU "Software\Classes\AllFilesystemObjects\shell\ClearDiffCompareWithLeft"
!macroend
