@echo off
cd /d "%~dp0" || exit /b 1
"%SystemRoot%\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe /reference:System.Web.Extensions.dll /codepage:65001 /out:GatewayTray.exe GatewayTray.cs
