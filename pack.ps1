# ============================================================================
# NetProfiles 发版打包脚本
# ============================================================================
#
# 用法：
#   powershell -ExecutionPolicy Bypass -File pack.ps1
#   powershell -ExecutionPolicy Bypass -File pack.ps1 -SkipTests
#
# 为什么要这个脚本：dist/ 原来是手工产物（手点复制、手打 zip），发出去
# 的 exe 有没有清单、版本号对不对全靠人眼。历史上就出现过 windres
# 静默失败 → exe 没有 requireAdministrator → 改 IP 静默失效的事故。
# 这个脚本把「构建 → 自检 → 打包 → 校验」固化成一条命令。
#
# 关键设计：**自检不过就直接失败，不产出包**。宁可不发版，也不要发出
# 一个"能跑但功能坏了"的 exe。

param(
    [switch]$SkipTests
)

$ErrorActionPreference = 'Stop'
Set-Location -LiteralPath $PSScriptRoot

function Fail($msg) {
    Write-Host ""
    Write-Host "✗ 打包中止：$msg" -ForegroundColor Red
    exit 1
}

function Step($msg) {
    Write-Host ""
    Write-Host "== $msg" -ForegroundColor Cyan
}

# ---------- 0. 版本号（单一来源：Cargo.toml） ----------
Step "读取版本号"
$cargo = Get-Content -LiteralPath 'Cargo.toml' -Raw -Encoding UTF8
if ($cargo -notmatch '(?m)^version\s*=\s*"([^"]+)"') {
    Fail "Cargo.toml 里找不到 package.version"
}
$ver = $Matches[1]
$fourPart = if ($ver -match '^(\d+)\.(\d+)\.(\d+)$') { "$ver.0" } else { $ver }
Write-Host "版本：$ver（VersionInfo 期望 $fourPart）"

# ---------- 1. 前置检查：windres ----------
Step "检查 windres"
$windres = $null
if ($env:WINDRES -and (Test-Path $env:WINDRES)) {
    $windres = $env:WINDRES
} elseif (Get-Command windres -ErrorAction SilentlyContinue) {
    $windres = (Get-Command windres).Source
} elseif (Test-Path 'D:\Rust\mingw64\bin\windres.exe') {
    $windres = 'D:\Rust\mingw64\bin\windres.exe'
}
if (-not $windres) {
    Fail @"
找不到 windres。

没有 windres 时 build.rs 会 fail-fast（这是故意的），因为图标、清单、
VERSIONINFO 都在同一个 .o 里：缺了它 exe 会同时丢掉
  - requireAdministrator → 改 IP 静默失效
  - comctl32 v6          → 控件退化成 Win95 灰样式
  - PerMonitorV2 DPI     → 高分屏文字糊
  - VERSIONINFO          → 属性面板显示空版本

解决办法：安装 mingw-w64，把它的 bin 目录加进 PATH；
或设环境变量 WINDRES 指向 windres.exe 的完整路径。
"@
}
Write-Host "windres：$windres"
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Fail "cargo 不在 PATH 里。请先把 Rust 工具链的 bin 目录加进 PATH。"
}

# ---------- 2. 测试（默认跑，发版前必过） ----------
if (-not $SkipTests) {
    Step "跑测试"
    # NP_SKIP_MANIFEST=1：测试二进制不能带 requireAdministrator，
    # 否则非提权 shell 里起不来（os error 740）。
    $env:NP_SKIP_MANIFEST = '1'
    & cargo test --offline
    if ($LASTEXITCODE -ne 0) { Fail "测试未通过，不打包" }
    # 黄金样本回归需要 devtools feature（它驱动 /menudump 与 /dragtest=）
    & cargo test --offline --features devtools
    if ($LASTEXITCODE -ne 0) { Fail "黄金样本回归未通过，不打包" }
    Remove-Item Env:\NP_SKIP_MANIFEST -ErrorAction SilentlyContinue
}

# ---------- 3. 正式构建（不带 devtools） ----------
Step "正式构建"
# 注意：这里绝对不能设 NP_SKIP_MANIFEST —— 那会跳过清单与 VERSIONINFO。
if ($env:NP_SKIP_MANIFEST) { Remove-Item Env:\NP_SKIP_MANIFEST }
& cargo build --release --offline
if ($LASTEXITCODE -ne 0) { Fail "构建失败" }

$exe = Join-Path $PSScriptRoot 'target\release\NetProfiles.exe'
if (-not (Test-Path $exe)) { Fail "构建产物不存在：$exe" }

# ---------- 4. 产物自检（发版前最后一道闸） ----------
Step "产物自检"

$size = (Get-Item $exe).Length
Write-Host ("  体积：{0:N0} 字节（{1:N0} KB）" -f $size, ($size / 1KB))
if ($size -lt 500KB) {
    Fail "exe 只有 $([math]::Round($size/1KB)) KB，小于 500KB 下限 —— 极可能丢了资源（图标/清单/版本信息）"
}

# 二进制按 ASCII 读成字符串再搜。要搜的关键字都是 ASCII，
# 中文在转换时会变 '?' 但不影响判断。
$bytes = [System.IO.File]::ReadAllBytes($exe)
$ascii = [System.Text.Encoding]::ASCII.GetString($bytes)

if (-not $ascii.Contains('requireAdministrator')) {
    Fail "exe 里没有 requireAdministrator —— 清单没编进去，改 IP 会静默失效"
}
if ($ascii.Contains('asInvoker')) {
    Fail @"
exe 里出现了 asInvoker —— 说明存在**双清单**（我们的清单 + mingw 默认清单）。

后果：Windows 取第一个清单，可能是 asInvoker → 程序不提权 → 改 IP 静默失效。
检查 mingw-endfile-nomanifest.specs 是否还在、build.rs 有没有把它传给链接器。
"@
}

$vi = (Get-Item $exe).VersionInfo
$fv = ("$($vi.FileVersion)").Trim()
if ($fv -ne $fourPart) {
    Fail @"
VERSIONINFO 不对：期望 "$fourPart"，实际 "$fv"。

常见原因：GNU windres 不处理 .rc 里的 #include（且找不到时静默忽略、退出码仍为 0）。
build.rs 必须生成**完整自包含的 .rc**（把 VERSIONINFO 内联展开），
不能依赖 #include 引入版本块。见 build.rs 的 generate_full_rc 注释。
"@
}
Write-Host "  VersionInfo：$fv ✓"
Write-Host "  ProductName：$($vi.ProductName)"
Write-Host "  CompanyName：$($vi.CompanyName)"

# 正式版不该带调试参数。注意：只查那些会带来副作用/暴露内部能力的。
foreach ($dbg in @('/menudump', '/dragtest=', '/nicdump', '/shotwindow=', '/camdump')) {
    if ($ascii.Contains($dbg)) {
        Fail "正式版 exe 里残留调试参数 $dbg —— devtools feature 没关掉，会被误触发（这些参数在提权进程下运行）"
    }
}
Write-Host "  调试参数残留：无 ✓"

# ---------- 5. 打包 ----------
Step "打包"
$pkgName = "NetProfiles-v$ver-win64"
$distRoot = Join-Path $PSScriptRoot 'dist'
$pkgDir = Join-Path $distRoot $pkgName
$zipPath = Join-Path $distRoot "$pkgName.zip"

if (Test-Path $pkgDir) { Remove-Item $pkgDir -Recurse -Force }
New-Item -ItemType Directory -Path $pkgDir -Force | Out-Null

Copy-Item $exe (Join-Path $pkgDir 'NetProfiles.exe')

# 使用说明用仓库里的模板，不用 dist 里上一次的产物
$readmeSrc = Join-Path $PSScriptRoot 'packaging\使用说明.txt'
if (-not (Test-Path $readmeSrc)) { Fail "找不到 packaging\使用说明.txt" }
$readme = Get-Content -LiteralPath $readmeSrc -Raw -Encoding UTF8
$readme = $readme.Replace('@VERSION@', $ver)
# 带 BOM 写出：记事本/老版本 Windows 没有 BOM 会把中文当 ANSI 解释成乱码
[System.IO.File]::WriteAllText(
    (Join-Path $pkgDir '使用说明.txt'),
    $readme,
    (New-Object System.Text.UTF8Encoding($true))
)

# 包里绝对不能有用户数据（含真实内网 IP、MAC）
$leaked = Get-ChildItem $pkgDir -Filter 'profiles.json*' -ErrorAction SilentlyContinue
if ($leaked) {
    Fail "包内出现用户配置文件 $($leaked.Name) —— 里面有真实内网 IP/MAC，严禁随包分发"
}
Write-Host "  包内文件：$((Get-ChildItem $pkgDir).Name -join ', ')"

if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
Compress-Archive -Path (Join-Path $pkgDir '*') -DestinationPath $zipPath -CompressionLevel Optimal

# ---------- 6. 校验：zip 里的 exe 与 dist 里的必须同一份 ----------
Step "校验包完整性"
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("npzip_" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp -Force | Out-Null
try {
    Expand-Archive -Path $zipPath -DestinationPath $tmp -Force
    $innerExe = Join-Path $tmp 'NetProfiles.exe'
    if (-not (Test-Path $innerExe)) { Fail "zip 里没有 NetProfiles.exe" }
    $h1 = (Get-FileHash $exe -Algorithm SHA256).Hash
    $h2 = (Get-FileHash $innerExe -Algorithm SHA256).Hash
    if ($h1 -ne $h2) { Fail "zip 内的 exe 与构建产物哈希不一致（压缩过程出错？）" }
    Write-Host "  exe SHA256：$h1"
} finally {
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

# 校验收到的包内文件也检查一遍，防止 zip 里混进 profiles.json
$zipEntries = [System.IO.Compression.ZipFile]::OpenRead($zipPath).Entries.FullName
if ($zipEntries | Where-Object { $_ -like 'profiles.json*' }) {
    Fail "zip 内含用户配置文件，终止发版"
}

# ---------- 7. 校验和 ----------
$sums = Join-Path $distRoot 'SHA256SUMS.txt'
$hashExe = (Get-FileHash (Join-Path $pkgDir 'NetProfiles.exe') -Algorithm SHA256).Hash
$hashZip = (Get-FileHash $zipPath -Algorithm SHA256).Hash
@(
    "$hashExe  $pkgName/NetProfiles.exe"
    "$hashZip  $pkgName.zip"
) | Set-Content -LiteralPath $sums -Encoding UTF8

Write-Host ""
Write-Host "✓ 打包完成" -ForegroundColor Green
Write-Host "  $pkgDir"
Write-Host "  $zipPath"
Write-Host "  $sums"
Write-Host ""
Write-Host "发给同事前请确认：exe 右键 → 属性 → 详细信息，FileVersion 应为 $fourPart"
