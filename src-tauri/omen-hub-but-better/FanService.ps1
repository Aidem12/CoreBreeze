# FanService.ps1
#
# Long-running helper used by fanControl. It keeps one CIM session open to the
# HP BIOS WMI interface (same calls as OmenHwCtl.ps1) and answers one command
# per line on stdin with one line on stdout, prefixed with '@@ ':
#
#   GET              -> OK <cpuLevel> <gpuLevel> <maxFan>
#   SET <cpu> <gpu>  -> OK          (levels are RPM / 100, 0-255)
#   MAX <0|1>        -> OK          (BIOS "max fan speed" switch)
#   AUTO             -> OK          (fans back on the BIOS curve)
#   POWER <0|1|3>    -> OK          (HP thermal profile: 0 balanced (also Eco), 1 performance, 3 quiet)
#   TEMP             -> OK <cpuC> <biosC> <cpuLoad%> <cpuMHz>  (-1 if unknown)
#   GPUTEMP          -> OK <gpuC> <gpuLoad%>          (NVIDIA GPU via nvidia-smi, -1 if unknown)
#
# Codes for the Victus 16-d/16-e (boards 88EE, 88F8, 8A25, 8A26) as used by
# the Linux hp-wmi driver.
#   QUIT             -> (exits)
#
# Any failure is reported as: ERR <message>
# Must run elevated (the hpqBIntM methods refuse non-admin callers).

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

# Replies always go out as UTF-8: Windows PowerShell would otherwise use the
# console code page, and localized error messages (accents) break the reader.
$Utf8 = New-Object System.Text.UTF8Encoding $False
$Out = New-Object System.IO.StreamWriter ([Console]::OpenStandardOutput(), $Utf8)
$Out.AutoFlush = $True

# Every reply starts with '@@ ' so the app can tell it apart from anything
# else PowerShell prints (start-up notices, warnings).
function Write-Reply([string] $Text) {
    $Out.WriteLine('@@ ' + $Text)
}

try {
    $Session = New-CimSession -Name 'hpqFanService' -SkipTestConnection
    $BiosMethods = Get-CimInstance -ClassName 'hpqBIntM' -CimSession $Session -Namespace 'root\wmi'
} catch {
    Write-Reply ('ERR Cannot open the HP BIOS WMI interface: ' + $_.Exception.Message)
    exit 1
}

# Same request layout as Send-OmenBiosWmi in OmenHwCtl.ps1, but returns the
# output bytes instead of printing them, and throws on a BIOS error code.
function Invoke-OmenBios {
    param (
        [Parameter(Mandatory)] [UInt32] $CommandType,
        [Byte[]] $Data = $Null,
        [ValidateSet('0', '4', '128', '1024', '4096')] [String] $OutputSize = '0',
        [UInt32] $Command = 0x20008
    )

    $Properties = @{
        Command     = $Command
        CommandType = $CommandType
        Sign        = [Byte[]] @(0x53, 0x45, 0x43, 0x55)
        Size        = [UInt32] 0
    }
    If($Data -ne $Null) {
        $Properties.hpqBData = $Data
        $Properties.Size = [UInt32] $Data.Length
    }

    $BiosDataIn = New-CimInstance -ClassName 'hpqBDataIn' -ClientOnly -Namespace 'root\wmi' -Property $Properties
    $Result = Invoke-CimMethod -InputObject $BiosMethods -MethodName ('hpqBIOSInt' + $OutputSize) `
        -Arguments @{ InData = [CimInstance] $BiosDataIn }

    $Code = $Result.OutData.rwReturnCode
    If($Code -ne 0) {
        $Hint = switch($Code) { 3 { ' (command not available)' } 5 { ' (input or output size too small)' } default { '' } }
        throw ('BIOS returned error ' + $Code + $Hint + ' for command 0x' + ('{0:X2}' -f $CommandType))
    }

    If($OutputSize -ne '0') { return ,([Byte[]] $Result.OutData.Data) }
    return ,([Byte[]] @())
}

function ConvertTo-Level([String] $Text) {
    $Value = [Int32]::Parse($Text)
    If($Value -lt 0 -or $Value -gt 255) { throw ('Fan level out of range: ' + $Value) }
    return [Byte] $Value
}

# Speed of the fastest core [MHz] since the previous call, turbo included; -1
# the first time. Cores that were almost idle do not count.
$LastClocks = @{}
function Get-CpuMhz {
    $Best = -1
    $Cores = @(Get-CimInstance -ClassName 'Win32_PerfRawData_Counters_ProcessorInformation' -CimSession $Session `
        -Property Name, ActualFrequency, ActualFrequency_Base | Where-Object { $_.Name -notlike '*_Total' })
    $Worked = @(foreach($Core in $Cores) {
        $Last = $LastClocks[$Core.Name]
        $LastClocks[$Core.Name] = $Core
        If($Last) {
            # The base counter is 32 bits and wraps around
            $Base = ([Int64] $Core.ActualFrequency_Base - [Int64] $Last.ActualFrequency_Base) -band 0xFFFFFFFFL
            $Sum = [Double] $Core.ActualFrequency - [Double] $Last.ActualFrequency
            If($Base -gt 0 -and $Sum -gt 0) { [PSCustomObject] @{ Base = $Base; Mhz = $Sum / $Base } }
        }
    })
    $Busiest = ($Worked | Measure-Object -Property Base -Maximum).Maximum
    foreach($Core in $Worked) {
        If($Core.Base -ge $Busiest / 4 -and $Core.Mhz -gt $Best) { $Best = $Core.Mhz }
    }
    return [Int32] $Best
}

Write-Reply 'READY'

$Quit = $False
while(-not $Quit) {
    $Line = [Console]::In.ReadLine()
    If($Line -eq $Null) { break }
    $Parts = @($Line.Trim() -split '\s+')
    If($Parts[0] -eq '') { continue }

    try {
        switch($Parts[0].ToUpperInvariant()) {
            'GET' {
                # 0x2D: Byte #0 CPU fan level, Byte #1 GPU fan level (RPM / 100)
                $Levels = Invoke-OmenBios -CommandType 0x2D -Data @(0x00, 0x00, 0x00, 0x00) -OutputSize '128'
                # 0x26: Byte #0 0x01 if the max fan speed switch is on
                $Max = Invoke-OmenBios -CommandType 0x26 -Data @(0x00, 0x00, 0x00, 0x00) -OutputSize '4'
                Write-Reply ('OK ' + $Levels[0] + ' ' + $Levels[1] + ' ' + $Max[0])
            }
            'SET' {
                If($Parts.Count -lt 3) { throw 'Usage: SET <cpuLevel> <gpuLevel>' }
                $Cpu = ConvertTo-Level $Parts[1]
                $Gpu = ConvertTo-Level $Parts[2]
                # 0x2E: Byte #0 CPU fan level, Byte #1 GPU fan level
                Invoke-OmenBios -CommandType 0x2E -Data @($Cpu, $Gpu, 0x00, 0x00) | Out-Null
                Write-Reply 'OK'
            }
            'MAX' {
                If($Parts.Count -lt 2) { throw 'Usage: MAX <0|1>' }
                $On = [Byte] $(If($Parts[1] -eq '1') { 1 } Else { 0 })
                Invoke-OmenBios -CommandType 0x27 -Data @($On, 0x00, 0x00, 0x00) | Out-Null
                Write-Reply 'OK'
            }
            'AUTO' {
                # Same sequence as Linux hp-wmi: max off, fan-count trigger,
                # then level 0 on both fans, which means "automatic".
                Invoke-OmenBios -CommandType 0x27 -Data @(0x00, 0x00, 0x00, 0x00) | Out-Null
                try { Invoke-OmenBios -CommandType 0x10 -Data @(0x00, 0x00, 0x00, 0x00) -OutputSize '4' | Out-Null } catch { }
                Invoke-OmenBios -CommandType 0x2E -Data @(0x00, 0x00, 0x00, 0x00) | Out-Null
                Write-Reply 'OK'
            }
            'POWER' {
                If($Parts.Count -lt 2) { throw 'Usage: POWER <0|1|3>' }
                $Mode = [Byte] [Int32]::Parse($Parts[1])
                If(@(0, 1, 3) -notcontains $Mode) { throw ('Unknown power mode: ' + $Mode) }
                # 0x1A: Byte #0 0xFF (constant), Byte #1 thermal profile
                Invoke-OmenBios -CommandType 0x1A -Data @(0xFF, $Mode) | Out-Null
                Write-Reply 'OK'
            }
            'TEMP' {
                # Hottest ACPI thermal zone (on the Victus 16 it follows the CPU)
                $Cpu = -1
                try {
                    $Zones = Get-CimInstance -ClassName 'Win32_PerfFormattedData_Counters_ThermalZoneInformation' -CimSession $Session
                    $Kelvin10 = ($Zones | Measure-Object -Property HighPrecisionTemperature -Maximum).Maximum
                    If($Kelvin10 -gt 0) { $Cpu = [Math]::Round($Kelvin10 / 10 - 273.15) }
                } catch { }
                # 0x23: Byte #0 temperature from the BIOS sensor
                $Bios = -1
                try {
                    $Data = Invoke-OmenBios -CommandType 0x23 -Data @(0x01, 0x00, 0x00, 0x00) -OutputSize '4'
                    $Bios = [Int32] $Data[0]
                } catch { }
                $Load = -1
                try {
                    $Total = Get-CimInstance -ClassName 'Win32_PerfFormattedData_PerfOS_Processor' -Filter "Name='_Total'" -CimSession $Session
                    $Load = [Int32] $Total.PercentProcessorTime
                } catch { }
                $Mhz = -1
                try { $Mhz = Get-CpuMhz } catch { }
                Write-Reply ('OK ' + $Cpu + ' ' + $Bios + ' ' + $Load + ' ' + $Mhz)
            }
            'GPUTEMP' {
                $Gpu = -1
                $Load = -1
                try {
                    $Text = & nvidia-smi.exe --query-gpu=temperature.gpu,utilization.gpu --format=csv,noheader,nounits 2>$Null
                    $Fields = ([String] ($Text | Select-Object -First 1)) -split ','
                    $Value = 0
                    If([Int32]::TryParse($Fields[0].Trim(), [ref] $Value)) { $Gpu = $Value }
                    If($Fields.Count -gt 1 -and [Int32]::TryParse($Fields[1].Trim(), [ref] $Value)) { $Load = $Value }
                } catch { }
                Write-Reply ('OK ' + $Gpu + ' ' + $Load)
            }
            'QUIT' { $Quit = $True }  # 'break' would only leave the switch
            default { throw ('Unknown command: ' + $Parts[0]) }
        }
    } catch {
        Write-Reply ('ERR ' + ($_.Exception.Message -replace '[\r\n]+', ' '))
    }
}

Remove-CimSession -CimSession $Session
