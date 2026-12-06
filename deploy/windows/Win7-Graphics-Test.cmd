@echo off
setlocal
pushd "%~dp0"
set "report=%TEMP%\Qingzhou-Win7-Graphics.txt"
>"%report%" echo Qingzhou graphics test
ver >>"%report%"
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -Command "Get-WmiObject Win32_VideoController | ForEach-Object { 'Adapter: ' + $_.Name + '  Driver: ' + $_.DriverVersion }" >>"%report%" 2>&1
>>"%report%" echo Automatic context selection
start "" /b /wait "%~dp0qingzhou-native.exe" --graphics-selftest >>"%report%" 2>&1
>>"%report%" echo Exit code %errorlevel%
>>"%report%" echo Desktop GL compatibility request only
start "" /b /wait "%~dp0qingzhou-native.exe" --graphics-compat-selftest >>"%report%" 2>&1
>>"%report%" echo Exit code %errorlevel%
type "%report%"
echo Report saved to "%report%"
popd
pause
