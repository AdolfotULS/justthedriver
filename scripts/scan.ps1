# Scans the built programs with Microsoft Defender, without sending them to Microsoft. It changes the settings
# of Defender, so it is only for the throwaway machines of GitHub Actions.
param([Parameter(Mandatory)] [string] $Folder)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'this script changes the settings of Defender: it only runs in GitHub Actions' }

Set-MpPreference -MAPSReporting Disabled -SubmitSamplesConsent NeverSend
$defender = Join-Path $env:ProgramFiles 'Windows Defender\MpCmdRun.exe'
& $defender -SignatureUpdate
if ($LASTEXITCODE -ne 0) { throw 'the signatures could not be updated' }
$status = Get-MpComputerStatus
Write-Output "Signatures $($status.AntivirusSignatureVersion) of $($status.AntivirusSignatureLastUpdated)"

# Without the remediation, the folders that the machine excludes are scanned too.
function Invoke-Scan($Path) {
    (& $defender -Scan -ScanType 3 -File $Path -DisableRemediation) -join "`n"
}

# The harmless file that every antivirus detects proves that the scan works. It is joined here so that
# nobody's antivirus complains about this script.
$sample = Join-Path $env:RUNNER_TEMP 'sample.com'
[IO.File]::WriteAllText($sample, 'X5O!P%@AP[4\PZX54(P^)7CC)7}$' + 'EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*')
$report = Invoke-Scan $sample
Write-Output $report
# The exit code is the same when something is detected and when the scan fails.
if ($report -notmatch 'EICAR') { throw 'the scan does not detect the test file' }
Remove-Item $sample

Write-Output (Invoke-Scan (Resolve-Path $Folder).Path)
if ($LASTEXITCODE -ne 0) { throw 'Defender detects something in the programs, or could not scan them' }
Write-Output 'Nothing was detected in the programs'
