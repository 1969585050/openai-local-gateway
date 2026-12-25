param(
    [Parameter(Mandatory=$true)][string]$NodeArchive,
    [Parameter(Mandatory=$true)][string]$Destination
)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$nodeHash='4263b6f719b291ceec663d4416100e745429f3981e76eb97d362409e635e3366'
if ((Get-FileHash -LiteralPath $NodeArchive -Algorithm SHA256).Hash -ne $nodeHash) {
    throw '请使用官方 node-v22.24.0-win-x64.zip，校验值不匹配。'
}
$target=[IO.Path]::GetFullPath($Destination)
if (Test-Path -LiteralPath $target) { throw '目标已存在，请选择新的文件名。' }
$compiler=Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$folder='OpenAI-Gateway'
$manifest=Join-Path $PSScriptRoot 'panel\Cargo.toml'
& cargo build --manifest-path $manifest --locked --release
if ($LASTEXITCODE) { throw 'Rust 面板编译失败。' }
$metadata=& cargo metadata --format-version 1 --no-deps --manifest-path $manifest | ConvertFrom-Json
$panel=Join-Path $metadata.target_directory 'release\gateway-panel.exe'
$tempBase=[IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$stage=Join-Path $tempBase ('GatewayPack-'+[guid]::NewGuid().ToString('N'))
$bundle=Join-Path $stage $folder
$runtime=Join-Path $bundle 'runtime'
[IO.Directory]::CreateDirectory($runtime) | Out-Null
try {
    $nodeZip=[IO.Compression.ZipFile]::OpenRead((Resolve-Path -LiteralPath $NodeArchive).Path)
    try {
        foreach ($file in 'node.exe','LICENSE') {
            $entry=$nodeZip.GetEntry("node-v22.24.0-win-x64/$file")
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,(Join-Path $runtime $file))
        }
    } finally { $nodeZip.Dispose() }

    $exe=Join-Path $runtime 'node.exe'
    $signature=Get-AuthenticodeSignature -LiteralPath $exe
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'OpenJS Foundation') {
        throw 'Node.js 签名无效。'
    }
    # 仅打包明确指定的文件，排除本机配置、快捷方式和开发目录。
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'bridge.mjs') -Destination $bundle
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'portable.default.json') -Destination (Join-Path $bundle 'gateway.json')
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'portable.txt') -Destination (Join-Path $bundle '使用说明.txt')
    Copy-Item -LiteralPath $panel -Destination (Join-Path $bundle '网关面板.exe')
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'panel\THIRD-PARTY.txt') -Destination $runtime
    $source=Join-Path $PSScriptRoot 'GatewayTray.cs'
    foreach ($name in '启动网关','停止网关') {
        $flags=if($name -eq '启动网关'){'PORTABLE'}else{'PORTABLE;STOP_ONLY'}
        $out=Join-Path $bundle "$name.exe"
        & $compiler /nologo /target:winexe /reference:System.Web.Extensions.dll /optimize+ /codepage:65001 "/define:$flags" "/out:$out" $source
        if($LASTEXITCODE){throw "编译失败 $name"}
    }
    & $exe --check (Join-Path $bundle 'bridge.mjs')
    if ($LASTEXITCODE) {throw '脚本检查失败。'}
    $zip=Join-Path $stage 'gateway.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory($bundle,$zip,[IO.Compression.CompressionLevel]::Optimal,$true,[Text.Encoding]::UTF8)
    [IO.File]::Copy($zip,$target,$false)
    Get-FileHash -LiteralPath $target -Algorithm SHA256
} finally {
    $absolute=(Resolve-Path -LiteralPath $stage).Path
    if ($absolute -eq $stage -and (Split-Path -Leaf $absolute) -match '^GatewayPack-[0-9a-f]{32}$' -and
        (Split-Path -Parent $absolute) -eq $tempBase.TrimEnd('\') -and !(Get-Item -LiteralPath $absolute).LinkType) {
        Remove-Item -LiteralPath $absolute -Recurse -Force
    }
}
