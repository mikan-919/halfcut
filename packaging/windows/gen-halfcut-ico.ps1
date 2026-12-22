[CmdletBinding()]
param(
    [string]$OutPath = "",
    [string[]]$OutPaths = @()
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$AllTargets = New-Object System.Collections.Generic.List[string]
if (-not [string]::IsNullOrWhiteSpace($OutPath)) {
    $AllTargets.Add($OutPath)
}
foreach ($P in $OutPaths) {
    if (-not [string]::IsNullOrWhiteSpace($P)) {
        $AllTargets.Add($P)
    }
}
if ($AllTargets.Count -eq 0) {
    throw "Specify -OutPath or -OutPaths."
}

# Deterministic zero-dependency 4x4-supersampled multi-resolution Windows .ico generator (16, 32, 48, 64 px)
# matching halfcutd::tray_assets::render_halfcut_icon_bgra so Explorer, Start Menu, Taskbar, Setup, and
# Windows 11 "Installed Apps" display the authentic Halfcut blue-cyan 'H' badge.

function New-HalfcutDibFrame([int]$Dim) {
    $AndStride = [int]([Math]::Floor(($Dim + 31) / 32) * 4)
    $XorBytes = New-Object byte[] ($Dim * $Dim * 4)
    $AndBytes = New-Object byte[] ($AndStride * $Dim)
    $FDim = [double]$Dim
    $Inv16 = 1.0 / 16.0

    for ($py = 0; $py -lt $Dim; $py++) {
        $DibRow = ($Dim - 1) - $py
        for ($px = 0; $px -lt $Dim; $px++) {
            $ar = 0.0; $ag = 0.0; $ab = 0.0; $aa = 0.0
            for ($sy = 0; $sy -lt 4; $sy++) {
                $ny = ($py + ($sy + 0.5) * 0.25) / $FDim
                for ($sx = 0; $sx -lt 4; $sx++) {
                    $nx = ($px + ($sx + 0.5) * 0.25) / $FDim
                    $dx = [Math]::Abs($nx - 0.5) - 0.24
                    $dy = [Math]::Abs($ny - 0.5) - 0.24
                    $qx = [Math]::Max($dx, 0.0)
                    $qy = [Math]::Max($dy, 0.0)
                    $outside = [Math]::Sqrt($qx * $qx + $qy * $qy) + [Math]::Min([Math]::Max($dx, $dy), 0.0) - 0.20
                    if ($outside -le 0.0) {
                        $t = [Math]::Min([Math]::Max($ny, 0.0), 1.0)
                        $r = 0.145 * (1.0 - $t) + 0.118 * $t
                        $g = 0.388 * (1.0 - $t) + 0.227 * $t
                        $b = 0.922 * (1.0 - $t) + 0.541 * $t
                        if ($outside -gt -0.045) {
                            $r = [Math]::Min($r + 0.16, 1.0)
                            $g = [Math]::Min($g + 0.20, 1.0)
                            $b = [Math]::Min($b + 0.18, 1.0)
                        }
                        $inY = ($ny -ge 0.23 -and $ny -le 0.77)
                        $inL = ($inY -and $nx -ge 0.25 -and $nx -le 0.38)
                        $inR = ($inY -and $nx -ge 0.62 -and $nx -le 0.75)
                        $inB = ($nx -ge 0.36 -and $nx -le 0.64 -and $ny -ge 0.44 -and $ny -le 0.56)
                        $diag = ($nx - 0.68) + ($ny - 0.24)
                        $inAcc = ($nx -ge 0.58 -and $nx -le 0.80 -and $ny -ge 0.18 -and $ny -le 0.32 -and [Math]::Abs($diag) -lt 0.06)
                        if ($inL -or $inR -or $inB) {
                            $r = 0.98; $g = 0.99; $b = 1.00
                        } elseif ($inAcc) {
                            $r = 0.220; $g = 0.741; $b = 0.973
                        }
                        $ar += $r; $ag += $g; $ab += $b; $aa += 1.0
                    }
                }
            }
            $pb = [byte][Math]::Min([Math]::Max([Math]::Floor($ab * $Inv16 * 255.0 + 0.5), 0.0), 255.0)
            $pg = [byte][Math]::Min([Math]::Max([Math]::Floor($ag * $Inv16 * 255.0 + 0.5), 0.0), 255.0)
            $pr = [byte][Math]::Min([Math]::Max([Math]::Floor($ar * $Inv16 * 255.0 + 0.5), 0.0), 255.0)
            $pa = [byte][Math]::Min([Math]::Max([Math]::Floor($aa * $Inv16 * 255.0 + 0.5), 0.0), 255.0)

            $off = ($DibRow * $Dim + $px) * 4
            $XorBytes[$off]     = $pb
            $XorBytes[$off + 1] = $pg
            $XorBytes[$off + 2] = $pr
            $XorBytes[$off + 3] = $pa
            if ($pa -eq 0) {
                $mIdx = $DibRow * $AndStride + ($px -shr 3)
                $AndBytes[$mIdx] = [byte]($AndBytes[$mIdx] -bor (1 -shl (7 - ($px -band 7))))
            }
        }
    }

    $Ms = New-Object IO.MemoryStream
    $Bw = New-Object IO.BinaryWriter($Ms)
    $Bw.Write([uint32]40)                                  # biSize
    $Bw.Write([int32]$Dim)                                 # biWidth
    $Bw.Write([int32]($Dim * 2))                           # biHeight (XOR + AND)
    $Bw.Write([uint16]1)                                   # biPlanes
    $Bw.Write([uint16]32)                                  # biBitCount
    $Bw.Write([uint32]0)                                   # biCompression (BI_RGB)
    $Bw.Write([uint32]($XorBytes.Length + $AndBytes.Length))
    $Bw.Write([int32]0)
    $Bw.Write([int32]0)
    $Bw.Write([uint32]0)
    $Bw.Write([uint32]0)
    $Bw.Write($XorBytes)
    $Bw.Write($AndBytes)
    $Bw.Flush()
    return ,($Ms.ToArray())
}

$Sizes = @(16, 32, 48, 64)
$Frames = @()
foreach ($S in $Sizes) {
    $Frames += ,(New-HalfcutDibFrame -Dim $S)
}

$OutStream = New-Object IO.MemoryStream
$Writer = New-Object IO.BinaryWriter($OutStream)
$Writer.Write([uint16]0)                 # idReserved
$Writer.Write([uint16]1)                 # idType = ICON
$Writer.Write([uint16]$Sizes.Count)      # idCount

$Offset = [uint32](6 + 16 * $Sizes.Count)
for ($i = 0; $i -lt $Sizes.Count; $i++) {
    $DimByte = [byte]$Sizes[$i]
    $DataLen = [uint32]$Frames[$i].Length
    $Writer.Write($DimByte)              # bWidth
    $Writer.Write($DimByte)              # bHeight
    $Writer.Write([byte]0)               # bColorCount
    $Writer.Write([byte]0)               # bReserved
    $Writer.Write([uint16]1)             # wPlanes
    $Writer.Write([uint16]32)            # wBitCount
    $Writer.Write($DataLen)              # dwBytesInRes
    $Writer.Write($Offset)               # dwImageOffset
    $Offset += $DataLen
}
for ($i = 0; $i -lt $Sizes.Count; $i++) {
    $Writer.Write($Frames[$i])
}
$Writer.Flush()

$IcoBytes = $OutStream.ToArray()
foreach ($Target in $AllTargets) {
    $ParentDir = Split-Path -Parent $Target
    if ($ParentDir -and -not (Test-Path $ParentDir)) {
        New-Item -ItemType Directory -Force -Path $ParentDir | Out-Null
    }
    [IO.File]::WriteAllBytes($Target, $IcoBytes)
}
