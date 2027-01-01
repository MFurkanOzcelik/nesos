; Nesos installer (NSIS 3, Unicode). Built by installer/build.ps1:
;   makensis /DVERSION=x.y.z /DSRC_EXE=<release adacik.exe> /DOUTFILE=<setup.exe> nesos.nsi
;
; Contract with 1.3.0's electron-updater: it runs the downloaded setup as `/S --updated
; --force-run` after the Electron app quit. /S is NSIS' own silent switch; --updated keeps the
; user's desktop choice; --force-run (or --updated) starts the island when done.
;
; Per user, no admin rights (Electron offered both; the per-user default is the common case).
; Settings live in %APPDATA%\klon-notch\state.json and are never touched here, so a 1.3.0 user
; keeps them and an uninstall keeps them too.
;
; The app was called Adacık before: its program file and shortcuts are replaced. What Windows and
; other programs know it by (AUMID, uninstall key, state folder) stays, or settings would be lost.

Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma
RequestExecutionLevel user

!ifndef VERSION
  !error "VERSION is not defined (use build.ps1)"
!endif
!ifndef SRC_EXE
  !error "SRC_EXE is not defined (use build.ps1)"
!endif
!ifndef OUTFILE
  !define OUTFILE "Nesos-Setup-${VERSION}.exe"
!endif

!define APPNAME "Nesos"
!define EXE "Nesos.exe"
!define OLDNAME "Adacık"
!define OLDEXE "Adacik.exe"
!define AUMID "com.adacik.app"
!define PUBLISHER "MFurkanOzcelik"
!define UNKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${AUMID}"
; electron-builder's uninstall key for appId com.adacik.app (UUID v5 of the app id)
!define OLDKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\f9356685-f736-5482-affb-8c412eecb8cd"
!define RUNKEY "Software\Microsoft\Windows\CurrentVersion\Run"
!define APPROVEDKEY "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"
!include "unlock.nsh"

Name "${APPNAME}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\Nesos"
InstallDirRegKey HKCU "${UNKEY}" "InstallLocation"
BrandingText "${APPNAME} ${VERSION}"

VIProductVersion "${VERSION}.0"
!macro VersionInfo LANG DESCRIPTION
  VIAddVersionKey /LANG=${LANG} "ProductName" "${APPNAME}"
  VIAddVersionKey /LANG=${LANG} "ProductVersion" "${VERSION}"
  VIAddVersionKey /LANG=${LANG} "FileVersion" "${VERSION}"
  VIAddVersionKey /LANG=${LANG} "FileDescription" "${DESCRIPTION}"
  VIAddVersionKey /LANG=${LANG} "CompanyName" "${PUBLISHER}"
  VIAddVersionKey /LANG=${LANG} "LegalCopyright" "${PUBLISHER}"
!macroend
!insertmacro VersionInfo 1033 "${APPNAME} setup"
!insertmacro VersionInfo 1055 "${APPNAME} kurulumu"

!define MUI_ICON "nesos.ico"
!define MUI_UNICON "nesos.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "$(RunText)"

!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
; Follows Windows like the island does: Turkish on a Turkish one, the first here on any other.
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "Turkish"
LangString RunText ${LANG_ENGLISH} "Start ${APPNAME}"
LangString RunText ${LANG_TURKISH} "${APPNAME}'u başlat"
LangString AskOld ${LANG_ENGLISH} "A version of ${APPNAME} under its old name (${OLDNAME} 1.3.0) is installed. Remove it?$\r$\nYour settings and notes are kept."
LangString AskOld ${LANG_TURKISH} "${APPNAME}'un eski adıyla (${OLDNAME} 1.3.0) bir sürümü kurulu. Kaldırılsın mı?$\r$\nAyarların ve notların korunur."
LangString RemovingOld ${LANG_ENGLISH} "Removing the old version…"
LangString RemovingOld ${LANG_TURKISH} "Eski sürüm kaldırılıyor…"
LangString InUse ${LANG_ENGLISH} "The program is still in use and cannot be replaced.$\r$\nClose ${APPNAME} and try again."
LangString InUse ${LANG_TURKISH} "Program hâlâ kullanımda, değiştirilemiyor.$\r$\n${APPNAME}'u kapatıp yeniden dene."
LangString NotInstalled ${LANG_ENGLISH} "Not installed: the program is in use."
LangString NotInstalled ${LANG_TURKISH} "Program kullanımda olduğu için kurulmadı."

Var Updated
Var ForceRun
; where the program is installed under its old name, "" when it is not
Var OldDir

; Asks the running island (ours, or one of the old name, 1.3.0's too) to close, then ends it if it
; is still there: files in use could not be replaced otherwise.
!macro CloseApp
  nsExec::Exec 'taskkill /IM "${EXE}" /IM "${OLDEXE}"'
  Pop $0
  Sleep 1500
  nsExec::Exec 'taskkill /F /IM "${EXE}" /IM "${OLDEXE}"'
  Pop $0
  Sleep 300
!macroend

Function .onInit
  ${GetParameters} $R0
  StrCpy $Updated 0
  StrCpy $ForceRun 0
  ClearErrors
  ${GetOptions} $R0 "--updated" $R1
  ${IfNot} ${Errors}
    StrCpy $Updated 1
  ${EndIf}
  ClearErrors
  ${GetOptions} $R0 "--force-run" $R1
  ${IfNot} ${Errors}
    StrCpy $ForceRun 1
  ${EndIf}
  ; InstallDir was just read from the old install. Its default folder has the old name, so the
  ; program moves; a folder the user chose stays.
  StrCpy $OldDir ""
  ReadRegStr $0 HKCU "${UNKEY}" "InstallLocation"
  ${If} $0 != ""
  ${AndIf} ${FileExists} "$0\${OLDEXE}"
    StrCpy $OldDir $0
    ${If} $INSTDIR == "$LOCALAPPDATA\Programs\Adacik"
      StrCpy $INSTDIR "$LOCALAPPDATA\Programs\Nesos"
    ${EndIf}
  ${EndIf}
FunctionEnd

; Starts the program that is there after a failed update.
Function StartAgain
  ${If} ${FileExists} "$INSTDIR\${EXE}"
    Exec '"$INSTDIR\${EXE}"'
  ${ElseIf} $OldDir != ""
    Exec '"$OldDir\${OLDEXE}"'
  ${EndIf}
FunctionEnd

; 1.3.0 (Electron) installed for everyone or for this user: remove it so two islands do not
; start. Its uninstaller keeps %APPDATA%\klon-notch (deleteAppDataOnUninstall is off).
; ExecShellWait, not ExecWait: a for-everyone install needs the admin prompt.
Function RemoveOld
  StrCpy $R2 ""
  ; The setup is a 32-bit program: without this HKLM\Software reads land in WOW6432Node, where
  ; the 64-bit Electron installer's key is not (it was never found before this).
  SetRegView 64
  ReadRegStr $R2 HKLM "${OLDKEY}" "QuietUninstallString"
  SetRegView default
  ${If} $R2 == ""
    ReadRegStr $R2 HKCU "${OLDKEY}" "QuietUninstallString"
  ${EndIf}
  ${If} $R2 == ""
    Return
  ${EndIf}
  ${IfNot} ${Silent}
    MessageBox MB_YESNO|MB_ICONQUESTION "$(AskOld)" IDYES +2
    Return
  ${EndIf}
  DetailPrint "$(RemovingOld)"
  ; "<path>" <args>: the path between the quotes, the rest as arguments
  StrCpy $R5 1
  find_quote:
    StrCpy $R6 $R2 1 $R5
    StrCmp $R6 '"' found_quote
    StrCmp $R6 "" found_quote
    IntOp $R5 $R5 + 1
    Goto find_quote
  found_quote:
  IntOp $R7 $R5 - 1
  StrCpy $R3 $R2 $R7 1
  IntOp $R5 $R5 + 1
  StrCpy $R4 $R2 "" $R5
  ExecShellWait "open" "$R3" "$R4"
FunctionEnd

Section "${APPNAME}"
  close_app:
  !insertmacro CloseApp
  ; Before anything is changed: with the program file still in use the copy below would fail and
  ; leave the old program under the new version's number.
  !insertmacro WaitUnlocked "$INSTDIR\${EXE}" $0
  ${If} $0 == 0
  ${AndIf} $OldDir != ""
    !insertmacro WaitUnlocked "$OldDir\${OLDEXE}" $0
  ${EndIf}
  ${If} $0 == 1
    ${IfNot} ${Silent}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(InUse)" IDRETRY close_app
    ${EndIf}
    SetErrorLevel 2
    ; an update from inside the island closed it: the old version comes back
    ${If} $ForceRun == 1
      Call StartAgain
    ${EndIf}
    Abort "$(NotInstalled)"
  ${EndIf}
  Call RemoveOld

  SetOutPath "$INSTDIR"
  File "/oname=${EXE}" "${SRC_EXE}"
  File "nesos.ico"
  WriteUninstaller "$INSTDIR\Kaldır.exe"

  ; Start menu (and desktop) shortcut with the AppUserModelID; the program writes them itself
  ; (see `--shortcut` in crates/app). The desktop one only on a fresh install or when it is there.
  ExecWait '"$INSTDIR\${EXE}" --shortcut "$SMPROGRAMS\${APPNAME}.lnk"'
  ${If} $Updated == 0
  ${OrIf} ${FileExists} "$DESKTOP\${APPNAME}.lnk"
  ${OrIf} ${FileExists} "$DESKTOP\${OLDNAME}.lnk"
    ExecWait '"$INSTDIR\${EXE}" --shortcut "$DESKTOP\${APPNAME}.lnk"'
  ${EndIf}

  ; The old name's files, only ours and only now that the new ones are there; the folder goes when
  ; nothing else is in it.
  ${If} $OldDir != ""
    Delete "$OldDir\${OLDEXE}"
    Delete "$OldDir\adacik.ico"
    ${If} $OldDir != $INSTDIR
      Delete "$OldDir\Kaldır.exe"
      RMDir "$OldDir"
    ${EndIf}
    Delete "$SMPROGRAMS\${OLDNAME}.lnk"
    Delete "$DESKTOP\${OLDNAME}.lnk"
  ${EndIf}

  ; "Start with Windows": 1.3.0's entry (or one from an earlier copy) now starts this one.
  ReadRegStr $0 HKCU "${RUNKEY}" "electron.app.${OLDNAME}"
  ReadRegStr $1 HKCU "${RUNKEY}" "${AUMID}"
  ${If} $0 != ""
  ${OrIf} $1 != ""
    DeleteRegValue HKCU "${RUNKEY}" "electron.app.${OLDNAME}"
    DeleteRegValue HKCU "${APPROVEDKEY}" "electron.app.${OLDNAME}"
    WriteRegStr HKCU "${RUNKEY}" "${AUMID}" '"$INSTDIR\${EXE}"'
  ${EndIf}

  WriteRegStr HKCU "${UNKEY}" "DisplayName" "${APPNAME}"
  WriteRegStr HKCU "${UNKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNKEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNKEY}" "DisplayIcon" "$INSTDIR\nesos.ico"
  WriteRegStr HKCU "${UNKEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNKEY}" "UninstallString" '"$INSTDIR\Kaldır.exe"'
  WriteRegStr HKCU "${UNKEY}" "QuietUninstallString" '"$INSTDIR\Kaldır.exe" /S'
  WriteRegDWORD HKCU "${UNKEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNKEY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${UNKEY}" "EstimatedSize" "$0"

  ; Explorer keeps the pictures it has drawn: without this an update goes on showing the old icon.
  ; SHCNE_ASSOCCHANGED, SHCNF_IDLIST.
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'

  ${If} ${Silent}
    ${If} $Updated == 1
    ${OrIf} $ForceRun == 1
      Exec '"$INSTDIR\${EXE}"'
    ${EndIf}
  ${EndIf}
SectionEnd

Section "Uninstall"
  !insertmacro CloseApp
  !insertmacro WaitUnlocked "$INSTDIR\${EXE}" $0
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\nesos.ico"
  Delete "$INSTDIR\Kaldır.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${APPNAME}.lnk"
  Delete "$DESKTOP\${APPNAME}.lnk"
  ; only our own startup entry, not one that points somewhere else
  ReadRegStr $0 HKCU "${RUNKEY}" "${AUMID}"
  ${If} $0 == '"$INSTDIR\${EXE}"'
    DeleteRegValue HKCU "${RUNKEY}" "${AUMID}"
    DeleteRegValue HKCU "${APPROVEDKEY}" "${AUMID}"
  ${EndIf}
  ; downloaded updates (net::update)
  RMDir /r "$LOCALAPPDATA\adacik-updater"
  DeleteRegKey HKCU "${UNKEY}"
SectionEnd
