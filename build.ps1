$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$version = [regex]::Match((Get-Content -LiteralPath (Join-Path $root "Cargo.toml") -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
if (-not $version) { throw "Missing package version." }
$target = "x86_64-pc-windows-msvc"
$vswhere = Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio\Installer\vswhere.exe"
$install = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if ($LASTEXITCODE -ne 0 -or -not $install) { throw "Visual Studio C++ x64 build tools were not found." }
$setup = Join-Path $install "Common7\Tools\VsDevCmd.bat"
$originalPath = $env:PATH
try {
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
    & $env:ComSpec /c ('call "' + $setup + '" -arch=x64 >nul && cd /d "' + $root + '" && cargo test --target ' + $target + ' && cargo build --release --target ' + $target)
} finally {
    $env:PATH = $originalPath
}
if ($LASTEXITCODE -ne 0) { throw "Tests or build failed." }
$dll = Join-Path $root "target\$target\release\aml_thelapboard.dll"
$info = [System.Diagnostics.FileVersionInfo]::GetVersionInfo($dll)
if ($info.FileVersion -ne $version -or $info.ProductVersion -ne $version -or $info.CompanyName -ne "suderek22") {
    throw "DLL metadata does not match the package."
}
$package = Join-Path $root "dist\$version"
New-Item -ItemType Directory -Path $package -Force | Out-Null
Copy-Item -LiteralPath $dll -Destination (Join-Path $package "plugin.dll") -Force
Copy-Item -LiteralPath (Join-Path $root "LICENSE") -Destination (Join-Path $package "LICENSE") -Force
Copy-Item -LiteralPath (Join-Path $root "README.md") -Destination (Join-Path $package "README.md") -Force
$zip = Join-Path $root "dist\AML-TheLapboard-$version-win64.zip"
Compress-Archive -LiteralPath (Join-Path $package "plugin.dll"), (Join-Path $package "LICENSE"), (Join-Path $package "README.md") -DestinationPath $zip -Force
Write-Output "Built $zip"
