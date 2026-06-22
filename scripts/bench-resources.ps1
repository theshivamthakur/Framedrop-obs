<#
.SYNOPSIS
  Resource-consumption benchmark for FramDrop vs Streamlabs (or any apps).

.DESCRIPTION
  Samples CPU%, RAM (working set + private), GPU%, GPU dedicated memory, handle
  and thread counts for ALL processes whose name matches a pattern, aggregated
  per app. Writes a per-run CSV plus a markdown summary, then can merge every run
  in the output folder into a single comparison table for README / website use.

  Methodology (important for a fair number):
    * Streamlabs Desktop is multi-process (Electron). FramDrop is one process.
      This script SUMS every matching process, so the totals are comparable.
    * Measure each app in its OWN run, never simultaneously - two encoders
      competing for the GPU distorts both. Use identical settings for each run:
      same canvas/output resolution, fps, encoder, bitrate, same scene/sources,
      and the same activity (idle / recording / streaming).
    * Let each app settle ~10s after you hit record/stream before sampling.

.EXAMPLE
  # 1. Start FramDrop, begin recording, let it settle, then:
  .\scripts\bench-resources.ps1 -Label FramDrop -ProcessName framdrop -Activity recording -Duration 120

  # 2. Close FramDrop. Start Streamlabs with the SAME settings, begin recording:
  .\scripts\bench-resources.ps1 -Label Streamlabs -ProcessName "Streamlabs OBS" -Activity recording -Duration 120

  # 3. Build the comparison table from every run in .\bench:
  .\scripts\bench-resources.ps1 -Compare
#>
[CmdletBinding(DefaultParameterSetName = 'Sample')]
param(
    # ---- sampling mode ----
    [Parameter(ParameterSetName = 'Sample', Mandatory = $true)]
    [string]$Label,

    # Process name(s) WITHOUT .exe. Wildcards ok. Comma-separate to sum several
    # process families into one app total - REQUIRED for Streamlabs, whose
    # rendering/encoding backend runs as separate processes:
    #   "Streamlabs OBS,obs64,obs-browser-page,obs-ffmpeg-mux"
    [Parameter(ParameterSetName = 'Sample', Mandatory = $true)]
    [string]$ProcessName,

    [Parameter(ParameterSetName = 'Sample')]
    [ValidateSet('idle', 'recording', 'streaming')]
    [string]$Activity = 'idle',

    [Parameter(ParameterSetName = 'Sample')]
    [int]$Duration = 120,            # seconds

    [Parameter(ParameterSetName = 'Sample')]
    [double]$Interval = 2,           # seconds between samples

    [Parameter(ParameterSetName = 'Sample')]
    [switch]$NoGpu,                  # skip GPU perf counters (faster, less noisy)

    # ---- compare mode ----
    [Parameter(ParameterSetName = 'Compare', Mandatory = $true)]
    [switch]$Compare,

    # ---- both modes ----
    [string]$OutDir = (Join-Path (Split-Path -Parent $PSScriptRoot) 'bench')
)

$ErrorActionPreference = 'Stop'
if (-not (Test-Path $OutDir)) { New-Item -ItemType Directory -Path $OutDir -Force | Out-Null }

$LogicalCPUs = [Environment]::ProcessorCount

function Get-MatchingProcs([string]$pattern) {
    # Accepts a comma-separated list of names (wildcards ok). Sums all of them,
    # de-duplicated by PID, so multi-process apps count as one total.
    $seen = @{}; $out = New-Object System.Collections.Generic.List[object]
    foreach ($pat in ($pattern -split ',')) {
        $p = $pat.Trim() -replace '\.exe$', ''
        if (-not $p) { continue }
        foreach ($proc in (Get-Process -Name $p -ErrorAction SilentlyContinue)) {
            if (-not $seen.ContainsKey($proc.Id)) { $seen[$proc.Id] = $true; $out.Add($proc) }
        }
    }
    $out
}

# Sum GPU engine utilization (%) and dedicated GPU memory (bytes) for a set of PIDs.
function Get-GpuForPids([int[]]$pids) {
    $util = 0.0; $mem = 0.0
    if ($pids.Count -eq 0) { return @{ Gpu = 0.0; GpuMemMB = 0.0 } }
    $set = @{}; foreach ($id in $pids) { $set["pid_$id" + '_'] = $true }
    try {
        $u = (Get-Counter '\GPU Engine(*)\Utilization Percentage' -ErrorAction Stop).CounterSamples
        foreach ($s in $u) {
            if ($s.CookedValue -le 0) { continue }
            foreach ($k in $set.Keys) { if ($s.InstanceName -like "*$k*") { $util += $s.CookedValue; break } }
        }
    } catch {}
    try {
        $m = (Get-Counter '\GPU Process Memory(*)\Dedicated Usage' -ErrorAction Stop).CounterSamples
        foreach ($s in $m) {
            if ($s.CookedValue -le 0) { continue }
            foreach ($k in $set.Keys) { if ($s.InstanceName -like "*$k*") { $mem += $s.CookedValue; break } }
        }
    } catch {}
    return @{ Gpu = [math]::Round($util, 1); GpuMemMB = [math]::Round($mem / 1MB, 1) }
}

function Invoke-Sample {
    Write-Host "Benchmarking '$Label' (proc '$ProcessName', activity '$Activity') for $Duration s @ ${Interval}s ..." -ForegroundColor Cyan

    $found = Get-MatchingProcs $ProcessName
    if (-not $found) { throw "No running process matches '$ProcessName'. Start the app first." }
    Write-Host ("Matched {0} process(es): {1}" -f $found.Count, (($found | Select-Object -Expand ProcessName -Unique) -join ', ')) -ForegroundColor DarkGray

    $rows = New-Object System.Collections.Generic.List[object]
    # prevCpu maps PID -> TotalProcessorTime ticks at the last snapshot.
    $prev = @{}; $prevStamp = $null
    $end = (Get-Date).AddSeconds($Duration)

    while ((Get-Date) -lt $end) {
        $now = Get-Date
        $procs = Get-MatchingProcs $ProcessName
        if (-not $procs) { Write-Host "  (process gone - stopping)" -ForegroundColor Yellow; break }

        # CPU%: delta of TotalProcessorTime over wall time, normalized to all cores.
        $cpuPct = $null
        $curCpu = @{}
        foreach ($p in $procs) { try { $curCpu[$p.Id] = $p.TotalProcessorTime.Ticks } catch {} }
        if ($prevStamp) {
            $wall = ($now - $prevStamp).TotalSeconds
            if ($wall -gt 0) {
                $deltaTicks = 0.0
                foreach ($id in $curCpu.Keys) {
                    if ($prev.ContainsKey($id)) { $deltaTicks += ($curCpu[$id] - $prev[$id]) }
                    else { $deltaTicks += $curCpu[$id] }   # new helper proc
                }
                $cpuSecs = $deltaTicks / 1e7   # 100ns ticks -> seconds
                $cpuPct = [math]::Round(($cpuSecs / ($wall * $LogicalCPUs)) * 100, 1)
            }
        }
        $prev = $curCpu; $prevStamp = $now

        $ws  = ($procs | Measure-Object WorkingSet64 -Sum).Sum
        $pvt = ($procs | Measure-Object PrivateMemorySize64 -Sum).Sum
        $thr = ($procs | ForEach-Object { $_.Threads.Count } | Measure-Object -Sum).Sum
        $hnd = ($procs | Measure-Object HandleCount -Sum).Sum

        $gpu = if ($NoGpu) { @{ Gpu = $null; GpuMemMB = $null } } else { Get-GpuForPids ($procs | Select-Object -Expand Id) }

        # Skip the very first tick (no CPU baseline yet).
        if ($null -ne $cpuPct) {
            $row = [PSCustomObject]@{
                Timestamp = $now.ToString('s')
                Label     = $Label
                Activity  = $Activity
                Procs     = $procs.Count
                CPU_pct   = $cpuPct
                RAM_MB    = [math]::Round($ws / 1MB, 1)
                Private_MB= [math]::Round($pvt / 1MB, 1)
                GPU_pct   = $gpu.Gpu
                GPUmem_MB = $gpu.GpuMemMB
                Threads   = $thr
                Handles   = $hnd
            }
            $rows.Add($row)
            Write-Host ("  {0}  CPU {1,5}%  RAM {2,7} MB  GPU {3,5}%  thr {4}" -f `
                $now.ToString('HH:mm:ss'), $row.CPU_pct, $row.RAM_MB, $row.GPU_pct, $row.Threads)
        }

        $sleep = $Interval - ((Get-Date) - $now).TotalSeconds
        if ($sleep -gt 0) { Start-Sleep -Seconds $sleep }
    }

    if ($rows.Count -eq 0) { throw "No samples collected." }

    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    $safe  = ($Label -replace '[^\w\-]', '_')
    $csv   = Join-Path $OutDir "$safe-$Activity-$stamp.csv"
    $rows | Export-Csv -Path $csv -NoTypeInformation -Encoding utf8
    Write-Host "`nWrote $($rows.Count) samples -> $csv" -ForegroundColor Green

    Write-Summary -Rows $rows -Label $Label -Activity $Activity
}

function Get-Stat($rows, $prop) {
    $vals = $rows | ForEach-Object { $_.$prop } | Where-Object { $_ -ne $null -and $_ -ne '' } | ForEach-Object { [double]$_ }
    if (-not $vals) { return $null }
    $sorted = $vals | Sort-Object
    $median = if ($sorted.Count % 2) { $sorted[[int]([math]::Floor($sorted.Count/2))] }
              else { ($sorted[$sorted.Count/2 - 1] + $sorted[$sorted.Count/2]) / 2 }
    [PSCustomObject]@{
        Avg    = [math]::Round(($vals | Measure-Object -Average).Average, 1)
        Median = [math]::Round($median, 1)
        Max    = [math]::Round(($vals | Measure-Object -Maximum).Maximum, 1)
        Min    = [math]::Round(($vals | Measure-Object -Minimum).Minimum, 1)
    }
}

function Write-Summary($Rows, $Label, $Activity) {
    $metrics = 'CPU_pct','RAM_MB','Private_MB','GPU_pct','GPUmem_MB','Threads','Handles'
    Write-Host "`n=== $Label / $Activity (avg over $($Rows.Count) samples, $LogicalCPUs logical CPUs) ===" -ForegroundColor Cyan
    foreach ($m in $metrics) {
        $s = Get-Stat $Rows $m
        if ($s) { Write-Host ("  {0,-11} avg {1,8}  median {2,8}  max {3,8}" -f $m, $s.Avg, $s.Median, $s.Max) }
    }
    Write-Host "`nRun the same activity on the other app, then: .\scripts\bench-resources.ps1 -Compare" -ForegroundColor DarkGray
}

function Invoke-Compare {
    $csvs = Get-ChildItem -Path $OutDir -Filter '*.csv' -ErrorAction SilentlyContinue
    if (-not $csvs) { throw "No run CSVs found in $OutDir. Run a -Label sample first." }

    $all = foreach ($f in $csvs) { Import-Csv $f.FullName }
    $metrics = 'CPU_pct','RAM_MB','Private_MB','GPU_pct','GPUmem_MB','Threads','Handles'

    # Group by Label + Activity (one row per app per activity).
    $groups = $all | Group-Object { "{0}|{1}" -f $_.Label, $_.Activity } | Sort-Object Name

    $md = New-Object System.Collections.Generic.List[string]
    $md.Add("# Resource consumption comparison")
    $md.Add("")
    $md.Add("Machine: $env:COMPUTERNAME - $LogicalCPUs logical CPUs. CPU% is normalized across all cores (100% = one full core). GPU% sums all GPU engines for the app's processes. Each app measured separately under identical settings; values are per-sample averages.")
    $md.Add("")
    $md.Add("Generated $(Get-Date -Format 'yyyy-MM-dd HH:mm').")
    $md.Add("")

    # One table per activity so idle/recording/streaming compare cleanly.
    foreach ($act in ($groups | ForEach-Object { ($_.Name -split '\|')[1] } | Sort-Object -Unique)) {
        $md.Add("## Activity: $act")
        $md.Add("")
        $header = "| App | Samples | " + (($metrics | ForEach-Object { ($_ -replace '_',' ') + ' (avg)' }) -join ' | ') + " |"
        $sep    = "|" + ("---|" * ($metrics.Count + 2))
        $md.Add($header); $md.Add($sep)
        foreach ($g in ($groups | Where-Object { ($_.Name -split '\|')[1] -eq $act })) {
            $label = ($g.Name -split '\|')[0]
            $cells = foreach ($m in $metrics) { $s = Get-Stat $g.Group $m; if ($s) { $s.Avg } else { '-' } }
            $md.Add("| **$label** | $($g.Group.Count) | " + ($cells -join ' | ') + " |")
        }
        $md.Add("")
    }

    $out = Join-Path $OutDir 'comparison.md'
    $md -join "`n" | Out-File -FilePath $out -Encoding utf8
    Write-Host "Wrote comparison -> $out" -ForegroundColor Green
    Get-Content $out | Write-Host
}

if ($Compare) { Invoke-Compare } else { Invoke-Sample }
