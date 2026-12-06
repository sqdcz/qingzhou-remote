@echo off
setlocal
echo Qingzhou Windows startup report. This reads local Windows Application Error records.
echo.
ver
"%SystemRoot%/System32/WindowsPowerShell/v1.0/powershell.exe" -NoProfile -Command "$events = Get-WinEvent -FilterHashtable @{LogName='Application';Id=1000;StartTime=(Get-Date).AddDays(-7)} -ErrorAction SilentlyContinue; $found = $false; foreach ($evt in $events) { $xml = [xml]$evt.ToXml(); $values = @($xml.GetElementsByTagName('Data')); if ($values.Count -ge 8 -and ([string]$values[0].InnerText) -match 'qingzhou|QingzhouRemote') { $found=$true; Write-Output $evt.TimeCreated; Write-Output ('Application: ' + $values[0].InnerText); Write-Output ('Version: ' + $values[1].InnerText); Write-Output ('Faulting module: ' + $values[3].InnerText); Write-Output ('Module version: ' + $values[4].InnerText); Write-Output ('Exception code: ' + $values[6].InnerText); Write-Output ('Fault offset: ' + $values[7].InnerText); break } }; if (!$found) { Write-Output 'No matching event in the last seven days. Check Event Viewer / Windows Logs / Application.' }"
echo.
pause
