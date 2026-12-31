# Puts the built app into dist/Shiftover-windows.zip with a checksum. Run after: cargo build --release --bins
$ErrorActionPreference = "Stop"
$folder = "dist/Shiftover"
New-Item -ItemType Directory -Force $folder | Out-Null
Copy-Item target/release/shiftover.exe, target/release/shiftover-tool.exe, README.md, LICENSE, THIRD-PARTY-LICENSES.txt, assets/Inter-LICENSE.txt $folder
Compress-Archive -Path $folder -DestinationPath dist/Shiftover-windows.zip -Force
$hash = (Get-FileHash dist/Shiftover-windows.zip -Algorithm SHA256).Hash.ToLower()
"$hash  Shiftover-windows.zip" | Set-Content dist/SHA256SUMS.txt
