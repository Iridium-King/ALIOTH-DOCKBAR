param(
    [string]$Match = "",
    [int]$ProcessId = 0,
    [int]$Seconds = 20,
    [switch]$Sweep,
    [int]$SweepY = -1,
    [int]$SweepX1 = -1,
    [int]$SweepX2 = -1,
    [string]$Out = ""
)

$ErrorActionPreference = "Stop"

Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class Win32Mouse {
    [DllImport("user32.dll")]
    public static extern bool SetCursorPos(int X, int Y);
    [DllImport("user32.dll")]
    public static extern IntPtr SetProcessDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")]
    public static extern int GetSystemMetrics(int nIndex);
}
"@
try { [void][Win32Mouse]::SetProcessDpiAwarenessContext([IntPtr](-4)) } catch {}

# Resolve target process
if ($ProcessId -le 0) {
    if ([string]::IsNullOrWhiteSpace($Match)) {
        Write-Error "Debe especificar -ProcessId o -Match."
        exit 1
    }
    $procs = Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -and $_.CommandLine -match $Match }
    if (-not $procs) {
        Write-Warning "No se encontró ningún proceso coincidente con '$Match'."
        exit 2
    }
    $chosen = $procs | Select-Object -First 1
    $ProcessId = [int]$chosen.ProcessId
    Write-Host "Proceso seleccionado: PID=$ProcessId Name=$($chosen.Name) Cmd=$($chosen.CommandLine)"
} else {
    $pCheck = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
    if (-not $pCheck) {
        Write-Warning "No se encontró el proceso PID=$ProcessId."
        exit 2
    }
    Write-Host "Proceso seleccionado: PID=$ProcessId Name=$($pCheck.ProcessName)"
}

$screenW = [Win32Mouse]::GetSystemMetrics(0)
$screenH = [Win32Mouse]::GetSystemMetrics(1)
if ($SweepX1 -lt 0) { $SweepX1 = [int][Math]::Round($screenW * 0.25) }
if ($SweepX2 -lt 0) { $SweepX2 = [int][Math]::Round($screenW * 0.75) }
if ($SweepY -lt 0) { $SweepY = $screenH - 56 }

$logicalCpus = [Environment]::ProcessorCount
$proc = Get-Process -Id $ProcessId -ErrorAction Stop

# Optional GPU counter availability check
$gpuCounterPattern = "\GPU Engine(pid_${ProcessId}_*)\Utilization Percentage"
$gpuSamples = New-Object System.Collections.Generic.List[double]

# Start parallel cursor sweep if requested
$sweepJob = $null
$sweepPs = $null
$stopFlag = [System.Collections.Concurrent.ConcurrentDictionary[string, bool]]::new()
$stopFlag["stop"] = $false

if ($Sweep) {
    Write-Host "Iniciando barrido del cursor: X=$SweepX1..$SweepX2 en Y=$SweepY durante $Seconds s..."
    if ($SweepY -gt ($screenH - 120)) {
        [void][Win32Mouse]::SetCursorPos($SweepX1, $screenH - 1)
        Start-Sleep -Milliseconds 400
    }
    $sweepPs = [powershell]::Create()
    $null = $sweepPs.AddScript({
        param($x1, $x2, $y, $flag)
        Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class Win32MouseSweep {
    [DllImport("user32.dll")]
    public static extern bool SetCursorPos(int X, int Y);
}
"@
        $x = $x1
        $dir = 1
        $step = [Math]::Max(8, [int][Math]::Round(([Math]::Abs($x2 - $x1)) / 90.0))
        while (-not $flag["stop"]) {
            [void][Win32MouseSweep]::SetCursorPos($x, $y)
            $x += ($dir * $step)
            if ($x -ge $x2) { $x = $x2; $dir = -1 }
            elseif ($x -le $x1) { $x = $x1; $dir = 1 }
            [System.Threading.Thread]::Sleep(8)
        }
    }).AddArgument($SweepX1).AddArgument($SweepX2).AddArgument($SweepY).AddArgument($stopFlag)
    $sweepJob = $sweepPs.BeginInvoke()
    Start-Sleep -Milliseconds 150
}

$cpuSamples = New-Object System.Collections.Generic.List[double]
$wsSamples = New-Object System.Collections.Generic.List[double]
$privSamples = New-Object System.Collections.Generic.List[double]

$proc.Refresh()
$prevCpu = $proc.TotalProcessorTime.TotalSeconds
$sw = [System.Diagnostics.Stopwatch]::StartNew()
$prevWall = $sw.Elapsed.TotalSeconds

$iterations = [Math]::Max(1, [int][Math]::Ceiling(($Seconds * 1000.0) / 250.0))
$gpuCheckTick = 0

try {
    for ($i = 0; $i -lt $iterations; $i++) {
        Start-Sleep -Milliseconds 250
        $proc.Refresh()
        if ($proc.HasExited) {
            Write-Warning "El proceso PID=$ProcessId finalizó durante la medición."
            break
        }
        $nowWall = $sw.Elapsed.TotalSeconds
        $nowCpu = $proc.TotalProcessorTime.TotalSeconds
        $dWall = $nowWall - $prevWall
        $dCpu = $nowCpu - $prevCpu
        if ($dWall -gt 0.001) {
            $cpuPct = ($dCpu / $dWall / $logicalCpus) * 100.0
            if ($cpuPct -lt 0) { $cpuPct = 0.0 }
            $cpuSamples.Add([double]$cpuPct)
        }
        $prevWall = $nowWall
        $prevCpu = $nowCpu

        $wsMb = $proc.WorkingSet64 / 1MB
        $privMb = $proc.PrivateMemorySize64 / 1MB
        $wsSamples.Add([double]$wsMb)
        $privSamples.Add([double]$privMb)

        # Sample GPU best-effort every ~4s (every 16 ticks) so 20s runs stay close to 20s wall time
        $gpuCheckTick++
        if (($gpuCheckTick % 16) -eq 0) {
            try {
                $ctr = Get-Counter -Counter $gpuCounterPattern -ErrorAction Stop
                $sumGpu = ($ctr.CounterSamples | Measure-Object -Property CookedValue -Sum).Sum
                if ($null -ne $sumGpu) {
                    $gpuSamples.Add([double]$sumGpu)
                }
            } catch {
                # Ignore if GPU counter is unavailable
            }
        }
    }
}
finally {
    $stopFlag["stop"] = $true
    if ($sweepPs -and $sweepJob) {
        try { $null = $sweepPs.EndInvoke($sweepJob) } catch {}
        $sweepPs.Dispose()
    }
}

function Get-Stats($list) {
    if (-not $list -or $list.Count -eq 0) { return @{ avg = $null; max = $null } }
    $m = $list | Measure-Object -Average -Maximum
    return @{
        avg = [Math]::Round($m.Average, 2)
        max = [Math]::Round($m.Maximum, 2)
    }
}

$cpuStats = Get-Stats $cpuSamples
$wsStats = Get-Stats $wsSamples
$privStats = Get-Stats $privSamples
$gpuStats = Get-Stats $gpuSamples

$result = [ordered]@{
    timestamp = (Get-Date).ToString("o")
    pid = $ProcessId
    process_name = $proc.ProcessName
    seconds = $Seconds
    sweep = [bool]$Sweep
    sweep_params = if ($Sweep) { @{ x1 = $SweepX1; x2 = $SweepX2; y = $SweepY } } else { $null }
    logical_cpus = $logicalCpus
    samples = $wsSamples.Count
    cpu_pct_avg = $cpuStats.avg
    cpu_pct_peak = $cpuStats.max
    ws_mb_avg = $wsStats.avg
    ws_mb_peak = $wsStats.max
    private_mb_avg = $privStats.avg
    private_mb_peak = $privStats.max
    gpu_pct_avg = $gpuStats.avg
}

$tableRow = [PSCustomObject]@{
    PID = $result.pid
    Modo = if ($Sweep) { "Barrido" } else { "Reposo" }
    CPU_Avg_Pct = $result.cpu_pct_avg
    CPU_Peak_Pct = $result.cpu_pct_peak
    WS_Avg_MB = $result.ws_mb_avg
    WS_Peak_MB = $result.ws_mb_peak
    Priv_Avg_MB = $result.private_mb_avg
    Priv_Peak_MB = $result.private_mb_peak
    GPU_Avg_Pct = if ($null -ne $result.gpu_pct_avg) { $result.gpu_pct_avg } else { "N/D" }
}

$tableRow | Format-Table -AutoSize

if (-not [string]::IsNullOrWhiteSpace($Out)) {
    $outDir = Split-Path -Parent $Out
    if ($outDir -and -not (Test-Path $outDir)) {
        $null = New-Item -ItemType Directory -Path $outDir -Force
    }
    $result | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $Out -Encoding UTF8
    Write-Host "Guardado en: $Out"
}
