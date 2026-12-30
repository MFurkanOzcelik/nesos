; Waits until FILE can be replaced: a program that has just been told to end keeps its file locked
; for a moment longer. Up to 10 s, then OUT is 1 (still locked), else 0. A missing file is free.
; Opening for append changes nothing in the file.
!macro WaitUnlocked FILE OUT
  Push $R8
  Push $R9
  StrCpy $R9 0
  ${Do}
    ${IfNot} ${FileExists} "${FILE}"
      StrCpy $R8 0
      ${ExitDo}
    ${EndIf}
    ClearErrors
    FileOpen $R8 "${FILE}" a
    ${IfNot} ${Errors}
      FileClose $R8
      StrCpy $R8 0
      ${ExitDo}
    ${EndIf}
    StrCpy $R8 1
    IntOp $R9 $R9 + 1
    ${If} $R9 >= 40
      ${ExitDo}
    ${EndIf}
    Sleep 250
  ${Loop}
  ClearErrors
  StrCpy ${OUT} $R8
  Pop $R9
  Pop $R8
!macroend
