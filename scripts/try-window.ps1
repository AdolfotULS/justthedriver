# Opens the real window, installs the program and uninstalls it. It changes the computer, so it is only for
# the throwaway machines of GitHub Actions.
param(
    [Parameter(Mandatory)] [string] $Program,
    [Parameter(Mandatory)] [string] $Pictures
)
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'this script changes the computer: it only runs in GitHub Actions' }

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing, System.Windows.Forms
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class SmallScreen {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct DEVMODE {
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Name;
        public short SpecVersion, DriverVersion, Size, DriverExtra;
        public int Fields, X, Y, Orientation, FixedOutput;
        public short Color, Duplex, YResolution, TTOption, Collate;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string FormName;
        public short LogPixels;
        public int Bits, Width, Height, Flags, Frequency, M1, M2, M3, M4, M5, M6, M7, M8;
    }
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int ChangeDisplaySettingsW(ref DEVMODE mode, int flags);
    [DllImport("user32.dll")] static extern bool SystemParametersInfoW(uint action, int value, IntPtr data, uint flags);
    [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr window, uint message, IntPtr w, IntPtr l);
    [DllImport("kernel32.dll")] static extern IntPtr GlobalAlloc(uint flags, UIntPtr size);
    [DllImport("kernel32.dll")] static extern IntPtr GlobalLock(IntPtr memory);
    [DllImport("kernel32.dll")] static extern bool GlobalUnlock(IntPtr memory);

    [StructLayout(LayoutKind.Sequential)] struct RECT { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll", EntryPoint = "SystemParametersInfoW")] static extern bool GetWorkArea(uint action, int value, ref RECT area, uint flags);

    // Without the taskbar: left, top, right and bottom.
    public static int[] Free() {
        var area = new RECT();
        GetWorkArea(0x30, 0, ref area, 0);
        return new[] { area.Left, area.Top, area.Right, area.Bottom };
    }

    public static void SeePixels() { SetProcessDpiAwarenessContext(new IntPtr(-4)); }

    public static int Resize(int width, int height) {
        var mode = new DEVMODE { Width = width, Height = height, Fields = 0x180000 };
        mode.Size = (short)Marshal.SizeOf(mode);
        return ChangeDisplaySettingsW(ref mode, 0);
    }

    // The steps of the scale are relative to the recommended one: 100 %, 125 %, 150 %.
    public static bool Scale(int steps) { return SystemParametersInfoW(0x9F, steps, IntPtr.Zero, 1); }

    // The same message that Explorer sends.
    public static void Drop(IntPtr window, string file) {
        var text = Encoding.Unicode.GetBytes(file + "\0\0");
        var memory = GlobalAlloc(0x2042, new UIntPtr((uint)(20 + text.Length)));
        var data = GlobalLock(memory);
        Marshal.WriteInt32(data, 0, 20);
        Marshal.WriteInt32(data, 16, 1);
        Marshal.Copy(text, 0, data + 20, text.Length);
        GlobalUnlock(memory);
        PostMessageW(window, 0x233, memory, IntPtr.Zero);
    }
}
'@

function Assert($Condition, $Text) {
    if (-not $Condition) { throw "failed: $Text" }
    Write-Output "ok: $Text"
}

function Wait-Until([scriptblock] $Condition, $Text, $Seconds = 60) {
    $end = (Get-Date).AddSeconds($Seconds)
    do {
        $value = & $Condition
        if ($value) { return $value }
        Start-Sleep -Milliseconds 500
    } while ((Get-Date) -lt $end)
    throw "timeout: $Text"
}

function Save-Picture($Name) {
    $area = [Windows.Forms.SystemInformation]::VirtualScreen
    $picture = New-Object Drawing.Bitmap $area.Width, $area.Height
    $drawing = [Drawing.Graphics]::FromImage($picture)
    $drawing.CopyFromScreen($area.Location, [Drawing.Point]::Empty, $area.Size)
    $picture.Save((Join-Path $Pictures "$Name.png"))
    $drawing.Dispose()
    $picture.Dispose()
}

function Open-Window($File) {
    Start-Process $File
    # The program also has a hidden window without a title, and Windows can take it for the main one.
    $window = Wait-Until {
        [Windows.Automation.AutomationElement]::RootElement.FindAll([Windows.Automation.TreeScope]::Children, [Windows.Automation.Condition]::TrueCondition) |
            Where-Object { $_.Current.Name -like 'JustTheDriver v*' } | Select-Object -First 1
    } 'the window opens'
    try { $null = Wait-Until { Find-Control $window 'Next' } 'the window has its controls' 30 }
    catch {
        Show-Controls $window | Out-Host
        throw
    }
    [pscustomobject]@{
        Process = Get-Process -Id $window.Current.ProcessId
        Handle = [IntPtr] $window.Current.NativeWindowHandle
        Window = $window
    }
}

function Show-Controls($Window) {
    $Window.FindAll([Windows.Automation.TreeScope]::Subtree, [Windows.Automation.Condition]::TrueCondition) | ForEach-Object {
        "  $($_.Current.ControlType.ProgrammaticName) '$($_.Current.Name)' $($_.Current.ClassName) $($_.Current.FrameworkId)"
    }
}

function Find-Control($Window, $Name) {
    $condition = New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::NameProperty), $Name
    $Window.FindFirst([Windows.Automation.TreeScope]::Descendants, $condition)
}

function Switch-Box($Window, $Name) {
    (Find-Control $Window $Name).GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Toggle()
}

function Close-Window($Opened) {
    $Opened.Window.GetCurrentPattern([Windows.Automation.WindowPattern]::Pattern).Close()
    Assert ($Opened.Process.WaitForExit(20000)) 'the window closes'
}

[SmallScreen]::SeePixels()
$Pictures = (New-Item -ItemType Directory -Force $Pictures).FullName
trap { Save-Picture 'failure'; break }

# Windows decides the largest scale of each resolution: 1366x768 does not reach 150 % here. The others leave
# even less room than that.
$smallest = [double]::MaxValue
foreach ($size in @(1366, 768), @(800, 600), @(640, 480)) {
    $width, $height = $size
    if ([SmallScreen]::Resize($width, $height) -ne 0) {
        Write-Output "no mode of ${width}x$height"
        continue
    }
    $null = [SmallScreen]::Scale(2)
    Start-Sleep 3
    $opened = Open-Window $Program
    $free = [SmallScreen]::Free()
    $place = $opened.Window.Current.BoundingRectangle
    $scale = [SmallScreen]::GetDpiForWindow($opened.Handle) / 96
    Write-Output "${width}x$height at $($scale * 100) %: free $($free -join ','), window $place"
    Save-Picture "screen-${width}x$height"
    Assert ($place.Left -ge $free[0] -and $place.Top -ge $free[1] -and $place.Right -le $free[2] -and $place.Bottom -le $free[3]) 'the window fits above the taskbar'
    $next = (Find-Control $opened.Window 'Next').Current.BoundingRectangle
    Assert ($next.Bottom -le $place.Bottom -and $next.Right -le $place.Right) 'the Next button is inside the window'
    $smallest = [Math]::Min($smallest, ($free[3] - $free[1]) / $scale)
    Close-Window $opened
}
# 768 pixels without a taskbar of 48 points.
Assert ($smallest -le 768 / 1.5 - 48) 'there was no more room than with 1366x768 at 150 %'

$null = [SmallScreen]::Resize(1366, 768)
Start-Sleep 3
$opened = Open-Window $Program
$reached = $opened.Window.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
$controls = $reached | Where-Object { $_.Current.IsKeyboardFocusable }
$controls | ForEach-Object { Write-Output "  $($_.Current.ControlType.ProgrammaticName): $($_.Current.Name)" }
Assert ($controls.Count -gt 5 -and -not ($controls | Where-Object { -not $_.Current.Name.Trim() })) 'a screen reader gets a name for every control'

$package = Join-Path $env:TEMP 'dropped package.exe'
Set-Content $package 'not a package'
[SmallScreen]::Drop($opened.Handle, $package)
$null = Wait-Until {
    $opened.Window.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition) | Where-Object {
        $pattern = $null
        $_.TryGetCurrentPattern([Windows.Automation.ValuePattern]::Pattern, [ref] $pattern) -and $pattern.Current.Value -eq $package
    }
} 'a dropped file is selected' 20
Assert $true 'a dropped file is selected'
Save-Picture 'dropped-file'
Close-Window $opened

$folder = Join-Path $env:ProgramFiles 'JustTheDriver'
$installed = Join-Path $folder 'JustTheDriver.exe'
$link = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\JustTheDriver.lnk'
$key = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\JustTheDriver'
$setup = Start-Process $Program -ArgumentList '/install' -Wait -PassThru
Assert ($setup.ExitCode -eq 0 -and (Test-Path $installed) -and (Test-Path $link)) 'the program is installed without questions'

$opened = Open-Window $link
$notify = 'Notify me about new drivers'
Switch-Box $opened.Window $notify
$null = Wait-Until { Get-ScheduledTask -TaskName JustTheDriver -ErrorAction SilentlyContinue } 'the daily check is created'
Save-Picture 'installed'
Start-ScheduledTask -TaskName JustTheDriver
$neverRun = 267011
$null = Wait-Until {
    (Get-ScheduledTaskInfo -TaskName JustTheDriver).LastTaskResult -ne $neverRun -and
        (Get-ScheduledTask -TaskName JustTheDriver).State -eq 'Ready'
} 'the daily check ends'
Assert ((Get-ScheduledTaskInfo -TaskName JustTheDriver).LastTaskResult -eq 0) 'the daily check runs'
Close-Window $opened

$quiet = (Get-ItemProperty $key).QuietUninstallString
Assert ($quiet -eq "`"$installed`" --uninstall --quiet") 'Windows knows how to uninstall it'
$removed = Start-Process $installed -ArgumentList '--uninstall', '--quiet' -Wait -PassThru
Assert ($removed.ExitCode -eq 0) 'the program is uninstalled without questions'
Assert (-not ((Test-Path $installed) -or (Test-Path $link) -or (Test-Path $key) -or (Test-Path 'HKLM:\SOFTWARE\JustTheDriver'))) 'its files and keys are gone'
Assert (-not (Get-ScheduledTask -TaskName JustTheDriver -ErrorAction SilentlyContinue)) 'the daily check is gone'
