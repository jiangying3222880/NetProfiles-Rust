@echo off
setlocal
rem Build NetProfiles.exe with the built-in .NET Framework 4 compiler.
rem This script must be run by double-clicking. It needs no admin rights.

set CSC=%WINDIR%\Microsoft.NET\Framework64\v4.0.30319\csc.exe
if not exist "%CSC%" set CSC=%WINDIR%\Microsoft.NET\Framework\v4.0.30319\csc.exe
if not exist "%CSC%" (
  echo [ERROR] .NET Framework 4 compiler not found.
  pause
  exit /b 1
)

echo Building NetProfiles.exe ...
"%CSC%" /nologo /codepage:65001 /target:winexe /platform:anycpu /optimize+ ^
  /out:"%~dp0NetProfiles.exe" ^
  /win32icon:"%~dp0src\app.ico" ^
  /win32manifest:"%~dp0src\app.manifest" ^
  /r:System.dll /r:System.Core.dll /r:System.Drawing.dll /r:System.Windows.Forms.dll ^
  "%~dp0src\MiniJson.cs" "%~dp0src\Profile.cs" "%~dp0src\NetUtil.cs" "%~dp0src\AppCore.cs" "%~dp0src\MainForm.cs" "%~dp0src\TrayContext.cs" "%~dp0src\MaskForm.cs" "%~dp0src\MultiPingForm.cs" "%~dp0src\PortScanForm.cs" "%~dp0src\AboutForm.cs" "%~dp0src\SettingsForm.cs"

if errorlevel 1 (
  echo.
  echo [ERROR] Build failed. See messages above.
) else (
  echo.
  echo [OK] Build succeeded: NetProfiles.exe
  echo You can now double-click NetProfiles.exe to run it.
)
pause
