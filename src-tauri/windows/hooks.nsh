!macro NSIS_HOOK_POSTINSTALL
  ExecWait '"$INSTDIR\ClearDiff.exe" --register-context-menu'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ExecWait '"$INSTDIR\ClearDiff.exe" --unregister-context-menu'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  DeleteRegKey HKCU "Software\Classes\AllFilesystemObjects\shell\ClearDiffCompare"
  DeleteRegKey HKCU "Software\Classes\AllFilesystemObjects\shell\ClearDiffSelectLeft"
  DeleteRegKey HKCU "Software\Classes\AllFilesystemObjects\shell\ClearDiffCompareWithLeft"
!macroend
