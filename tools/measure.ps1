# Compares Fiu with a plain copy, with Robocopy and, if they are installed, with FastCopy and
# TeraCopy. It writes every sample to a CSV file as it goes.
#
#   cargo build --release --workspace
#   tools\measure.ps1 -Folder D:\fiu-measure -Rounds 3
#
# It only touches a folder that it creates itself inside -Folder, and deletes it at the end. TeraCopy
# has no switch to verify, so its setting is changed while it measures, and then put back.
#
# The clock starts with the order and stops when the program ends. TeraCopy has a window, so it needs a
# desktop, and opening the window counts.
param(
    [string]$Folder = $env:TEMP,
    [string]$Destination = $Folder,
    [int]$Rounds = 3,
    [int]$Small = 2000,
    [int]$BigMiB = 1024,
    # Only the tools whose name matches.
    [string]$Only = ".",
    [string]$Csv = "measure.csv",
    [string]$Bin = "$PSScriptRoot\..\target\release",
    [string]$FastCopy = "$env:USERPROFILE\FastCopy\fcp.exe",
    [string]$TeraCopy = "$env:ProgramFiles\TeraCopy\TeraCopy.exe"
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
$needed = 1GB + 3MB * $BigMiB
if ($free -lt $needed) { throw "It needs $([math]::Round($needed / 1GB, 1)) GB free" }

# Robocopy returns 1 when it copied everything and nothing else happened.
$robocopy = "/E /COPY:DAT /R:0 /W:0 /NFL /NDL /NJH /NJS /NP"
$tools = @(
    @{ Name = "plain"; Exe = $aid; Args = 'plain "{0}" "{1}"' }
    @{ Name = "robocopy MT1"; Exe = "robocopy"; Args = "`"{0}`" `"{1}`" $robocopy /MT:1"; Good = 1 }
    @{ Name = "robocopy MT8"; Exe = "robocopy"; Args = "`"{0}`" `"{1}`" $robocopy /MT:8"; Good = 1 }
)
foreach ($jobs in 1, 8) {
    foreach ($verify in "none", "blake3") {
        $tools += @{ Name = "fiu $jobs $verify"; Exe = $fiu
            Args = "copy `"{0}`" `"{1}`" --jobs $jobs --verify $verify" }
    }
}
if (Test-Path $FastCopy) {
    foreach ($verify in "FALSE", "TRUE") {
        $name = if ($verify -eq "TRUE") { "fastcopy xxh3" } else { "fastcopy none" }
        $tools += @{ Name = $name; Exe = $FastCopy
            Args = "/cmd=force_copy /verify=$verify /no_confirm_stop `"{0}`" /to=`"{1}`"" }
    }
}
$settings = "$env:APPDATA\TeraCopy\Options.ini"
$kept = $null
if ((Test-Path $TeraCopy) -and (Test-Path $settings)) {
    if (Get-Process TeraCopy -ErrorAction SilentlyContinue) { throw "TeraCopy is open. Close it first." }
    $kept = [IO.File]::ReadAllBytes($settings)
    foreach ($verify in 0, 1) {
        $name = if ($verify) { "teracopy xxh3" } else { "teracopy none" }
        # It puts the folder itself inside the destination.
        $tools += @{ Name = $name; Exe = $TeraCopy; Verify = $verify; Inside = $true
            Args = 'Copy "{0}" "{1}" /SkipAll /Close' }
    }
}
$tools = @($tools | Where-Object { $_.Name -match $Only })
$loads = @(
    @{ Name = "big"; Files = 1; MiB = $BigMiB }
    @{ Name = "small"; Files = $Small; MiB = $Small * 4 / 1024 }
)
$samples = @()
if (Test-Path $Csv) { Remove-Item $Csv }
try {
    & $aid make $from $Small $BigMiB
    if ($LASTEXITCODE) { throw "the sample data could not be created" }
    # Round 0 warms up and is not kept.
    foreach ($round in 0..$Rounds) {
        foreach ($load in $loads) {
            foreach ($tool in $tools | Get-Random -Count $tools.Count) {
                $source = Join-Path $from $load.Name
                $target = Join-Path $to "$($load.Name)-$round-$($tool.Name -replace ' ', '-')"
                $arrived = $target
                if ($tool.Inside) {
                    New-Item -ItemType Directory $target | Out-Null
                    $arrived = Join-Path $target $load.Name
                    $text = [IO.File]::ReadAllText($settings) -replace "TestAlways=\d", "TestAlways=$($tool.Verify)"
                    [IO.File]::WriteAllText($settings, $text)
                }
                $start = New-Object Diagnostics.ProcessStartInfo $tool.Exe, ($tool.Args -f $source, $target)
                $start.UseShellExecute = $false
                $start.RedirectStandardOutput = $true
                $clock = [Diagnostics.Stopwatch]::StartNew()
                $process = [Diagnostics.Process]::Start($start)
                $said = $process.StandardOutput.ReadToEnd()
                $process.WaitForExit()
                $seconds = $clock.Elapsed.TotalSeconds
                if ($process.ExitCode -ne [int]$tool.Good) { throw "$($tool.Name) returned $($process.ExitCode): $said" }
                & $aid same $source $arrived
                if ($LASTEXITCODE) { throw "$($tool.Name) did not copy everything" }
                Remove-Item -Recurse -Force $target
                if ($round) {
                    $sample = [pscustomobject]@{
                        load = $load.Name; tool = $tool.Name; round = $round
                        seconds = [math]::Round($seconds, 4)
                        mib_per_second = [math]::Round($load.MiB / $seconds, 1)
                        files_per_second = [math]::Round($load.Files / $seconds, 1)
                        cpu_seconds = [math]::Round($process.TotalProcessorTime.TotalSeconds, 3)
                    }
                    $sample | Export-Csv -NoTypeInformation -Append $Csv
                    $samples += $sample
                }
            }
        }
    }
} finally {
    if ($kept) { [IO.File]::WriteAllBytes($settings, $kept) }
    Remove-Item -Recurse -Force $from, $to
}
$cpu = (Get-CimInstance Win32_Processor | Select-Object -First 1).Name
"$cpu, $([Environment]::ProcessorCount) threads, $((Get-CimInstance Win32_OperatingSystem).Caption)"
"From $from to $to. $Rounds rounds, warm cache. One file of $BigMiB MiB, and $Small of 4 KiB."
$samples | Group-Object load, tool | ForEach-Object {
    $times = @($_.Group.seconds | Sort-Object)
    $middle = $times[[math]::Floor(($times.Count - 1) / 2)]
    $one = $_.Group | Where-Object seconds -eq $middle | Select-Object -First 1
    [pscustomobject]@{
        load = $one.load; tool = $one.tool; median = $middle; min = $times[0]; max = $times[-1]
        "MiB/s" = $one.mib_per_second; "files/s" = $one.files_per_second; cpu = $one.cpu_seconds
    }
} | Sort-Object load, median | Format-Table -AutoSize | Out-String -Width 200
