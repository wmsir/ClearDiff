; ClearDiff NSIS Installer Hooks
; FWPT Standard NSIS UI & Overwrite-Upgrade Hooks
; - Right-aligned crisp 3x header banner + HiDPI smoothing (Welcome / Finish / Header)
; - Default-selected overwrite upgrade on PageReinstall (keeps settings & data; uninstall optional)
; - Localized 17-language installer selector dialog title & prompt based on OS UI language
; - App-branded uninstaller icon
!define FWPT_WINDOWS_DIR "${__FILEDIR__}"
!define /ifndef FWPT_LICENSE_LANGSTRING
!define /ifndef MUI_LANGDLL_WINDOWTITLE "$FWPT_LangDlgTitle"
!define /ifndef MUI_LANGDLL_INFO "$FWPT_LangDlgInfo"
!define /ifndef MUI_UNICON "${__FILEDIR__}\..\icons\icon.ico"
!define /ifndef MUI_HEADERIMAGE_RIGHT
!define /ifndef MUI_CUSTOMFUNCTION_GUIINIT FWPT_GuiInit
!define /ifndef MUI_CUSTOMFUNCTION_UNGUIINIT un.FWPT_UnGuiInit
!define /ifndef MUI_PAGE_CUSTOMFUNCTION_SHOW FWPT_WelcomeShow
!define /ifndef MUI_PAGE_CUSTOMFUNCTION_LEAVE FWPT_WelcomeLeave

!macro FWPT_SET_LANGDLL_TEXT
  ${If} $LANGUAGE == "2052"
    StrCpy $FWPT_LangDlgTitle "明镜比对 ClearDiff — 安装语言"
    StrCpy $FWPT_LangDlgInfo "请选择安装语言："
  ${ElseIf} $LANGUAGE == "1028"
    StrCpy $FWPT_LangDlgTitle "明鏡比對 ClearDiff — 安裝語言"
    StrCpy $FWPT_LangDlgInfo "請選擇安裝語言："
  ${ElseIf} $LANGUAGE == "1031"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — Installationssprache"
    StrCpy $FWPT_LangDlgInfo "Bitte wählen Sie eine Sprache:"
  ${ElseIf} $LANGUAGE == "1041"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — インストール言語"
    StrCpy $FWPT_LangDlgInfo "言語を選択してください："
  ${ElseIf} $LANGUAGE == "1081"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — इंस्टॉलर भाषा"
    StrCpy $FWPT_LangDlgInfo "कृपया इंस्टॉलेशन के लिए भाषा चुनें:"
  ${ElseIf} $LANGUAGE == "1036"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — Langue d'installation"
    StrCpy $FWPT_LangDlgInfo "Veuillez sélectionner une langue :"
  ${ElseIf} $LANGUAGE == "1049"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — Язык установки"
    StrCpy $FWPT_LangDlgInfo "Выберите язык установки:"
  ${ElseIf} $LANGUAGE == "1040"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — Lingua di installazione"
    StrCpy $FWPT_LangDlgInfo "Seleziona una lingua:"
  ${ElseIf} $LANGUAGE == "1046"
  ${OrIf} $LANGUAGE == "2070"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — Idioma do instalador"
    StrCpy $FWPT_LangDlgInfo "Selecione um idioma:"
  ${ElseIf} $LANGUAGE == "1042"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — 설치 언어"
    StrCpy $FWPT_LangDlgInfo "설치 언어를 선택하세요:"
  ${ElseIf} $LANGUAGE == "1034"
  ${OrIf} $LANGUAGE == "3082"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — Idioma del instalador"
    StrCpy $FWPT_LangDlgInfo "Seleccione un idioma:"
  ${ElseIf} $LANGUAGE == "1055"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — Kurulum Dili"
    StrCpy $FWPT_LangDlgInfo "Lütfen bir dil seçin:"
  ${ElseIf} $LANGUAGE == "1057"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — Bahasa Penginstal"
    StrCpy $FWPT_LangDlgInfo "Silakan pilih bahasa:"
  ${ElseIf} $LANGUAGE == "1043"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — Installatietaal"
    StrCpy $FWPT_LangDlgInfo "Selecteer een taal:"
  ${ElseIf} $LANGUAGE == "1025"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — لغة التثبيت"
    StrCpy $FWPT_LangDlgInfo "يرجى اختيار لغة التثبيت:"
  ${ElseIf} $LANGUAGE == "1066"
    StrCpy $FWPT_LangDlgTitle "ClearDiff — Ngôn ngữ cài đặt"
    StrCpy $FWPT_LangDlgInfo "Vui lòng chọn ngôn ngữ:"
  ${Else}
    StrCpy $FWPT_LangDlgTitle "ClearDiff — Installer Language"
    StrCpy $FWPT_LangDlgInfo "Please select a language:"
  ${EndIf}
!macroend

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
