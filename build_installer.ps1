# Builds the release exe, then the Setup file. Run from the project folder:  .\build_installer.ps1
cargo build --release
if ($LASTEXITCODE -ne 0) { exit 1 }
$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
if (-not (Test-Path $iscc)) { $iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe" }
if (Test-Path $iscc) { & $iscc installer.iss; Write-Host "Done: installer-output\" }
else { Write-Host "Install Inno Setup 6 first: https://jrsoftware.org/isdl.php" }
