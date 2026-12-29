# Compares Fiu with a plain copy and with Robocopy, and writes every sample to a CSV file.
#
#   cargo build --release --workspace
#   tools\measure.ps1 -Folder D:\fiu-measure -Rounds 3
#
# It only touches a folder that it creates itself inside -Folder, and deletes it at the end.
param(
    [string]$Folder = $env:TEMP,
    [string]$Destination = $Folder,
    [int]$Rounds = 3,
    [int]$Small = 5000,
    [string]$Csv = "measure.csv",
    [string]$Bin = "$PSScriptRoot\..\target\release"
)
$ErrorActionPreference = "Stop"
# So that numbers are written the same way whatever the language of Windows is.
[Threading.Thread]::CurrentThread.CurrentCulture = [Globalization.CultureInfo]::InvariantCulture
$fiu = (Resolve-Path "$Bin\fiu.exe").Path
$aid = (Resolve-Path "$Bin\measure-aid.exe").Path
$id = "fiu-measure-$PID"
$from = Join-Path $Folder "$id-from"
$to = Join-Path $Destination "$id-to"
foreach ($path in $from, $to) { New-Item -ItemType Directory $path | Out-Null }
$free = (Get-Item $to).PSDrive.Free
if ($free -lt 2GB) { throw "It needs 2 GB free, and there are $([math]::Round($free / 1GB, 1))" }

# Robocopy returns 1 when it copied everything and nothing else happened.
$robocopy = "/E /COPY:DAT /R:0 /W:0 /NFL /NDL /NJH /NJS /NP"
$tools = @(
    @{ Name = "plain"; Exe = $aid; Args = 'plain "{0}" "{1}"'; Good = 0 }
    @{ Name = "robocopy MT1"; Exe = "robocopy"; Args = "`"{0}`" `"{1}`" $robocopy /MT:1"; Good = 1 }
    @{ Name = "robocopy MT8"; Exe = "robocopy"; Args = "`"{0}`" `"{1}`" $robocopy /MT:8"; Good = 1 }
)
foreach ($jobs in 1, 8) {
    foreach ($verify in "none", "blake3") {
        $tools += @{ Name = "fiu $jobs $verify"; Exe = $fiu; Good = 0
            Args = "copy `"{0}`" `"{1}`" --jobs $jobs --verify $verify" }
    }
}
$loads = @(
    @{ Name = "big"; Files = 1; MiB = 256 }
    @{ Name = "small"; Files = $Small; MiB = $Small * 4 / 1024 }
)
$samples = @()
try {
    & $aid make $from $Small
    if ($LASTEXITCODE) { throw "the sample data could not be created" }
    # Round 0 warms up and is not kept.
    foreach ($round in 0..$Rounds) {
        foreach ($load in $loads) {
            foreach ($tool in $tools | Get-Random -Count $tools.Count) {
                $source = Join-Path $from $load.Name
                $target = Join-Path $to "$($load.Name)-$round-$($tool.Name -replace ' ', '-')"
                $start = New-Object Diagnostics.ProcessStartInfo $tool.Exe, ($tool.Args -f $source, $target)
                $start.UseShellExecute = $false
                $start.RedirectStandardOutput = $true
                $clock = [Diagnostics.Stopwatch]::StartNew()
                $process = [Diagnostics.Process]::Start($start)
                $said = $process.StandardOutput.ReadToEnd()
                $process.WaitForExit()
                $seconds = $clock.Elapsed.TotalSeconds
                if ($process.ExitCode -ne $tool.Good) { throw "$($tool.Name) returned $($process.ExitCode): $said" }
                & $aid same $source $target
                if ($LASTEXITCODE) { throw "$($tool.Name) did not copy everything" }
                Remove-Item -Recurse -Force $target
                if ($round) {
                    $samples += [pscustomobject]@{
                        load = $load.Name; tool = $tool.Name; round = $round
                        seconds = [math]::Round($seconds, 4)
                        mib_per_second = [math]::Round($load.MiB / $seconds, 1)
                        files_per_second = [math]::Round($load.Files / $seconds, 1)
                        cpu_seconds = [math]::Round($process.TotalProcessorTime.TotalSeconds, 3)
                    }
                }
            }
        }
    }
} finally {
    Remove-Item -Recurse -Force $from, $to
}
$samples | Export-Csv -NoTypeInformation $Csv
$cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
"$cpu, $([Environment]::ProcessorCount) threads, $((Get-CimInstance Win32_OperatingSystem).Caption)"
"From $from to $to. $Rounds rounds, warm cache."
$samples | Group-Object load, tool | ForEach-Object {
    $times = @($_.Group.seconds | Sort-Object)
    $middle = $times[[math]::Floor(($times.Count - 1) / 2)]
    $one = $_.Group | Where-Object seconds -eq $middle | Select-Object -First 1
    [pscustomobject]@{
        load = $one.load; tool = $one.tool; median = $middle; min = $times[0]; max = $times[-1]
        "MiB/s" = $one.mib_per_second; "files/s" = $one.files_per_second; cpu = $one.cpu_seconds
    }
} | Sort-Object load, median | Format-Table -AutoSize | Out-String -Width 200
