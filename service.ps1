param([ValidateSet('start','stop')][string]$Action='start')
$ErrorActionPreference='Stop'
& (Join-Path $PSScriptRoot 'GatewayTray.exe') $Action
