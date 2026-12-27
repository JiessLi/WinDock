<#
Read-only WinDock diagnostics for taskbar and work-area issues.
Run in the same Windows session where WinDock is running:

  powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\diagnose-windock.ps1 > $env:TEMP\windock-diag.txt

Reproduce the issue first (for example: maximize SolidWorks, or attach the second display
while WinDock replaces the taskbar), then run the script and share the text file.
The report is saved automatically to the Desktop as windock-diag.txt (or pass -OutFile).
#>

param([string]$OutFile = '')

if ([string]::IsNullOrWhiteSpace($OutFile)) {
    $desktop = [Environment]::GetFolderPath('Desktop')
    $OutFile = if ($desktop) { Join-Path $desktop 'windock-diag.txt' } else { Join-Path $env:TEMP 'windock-diag.txt' }
}
$parent = Split-Path -Parent $OutFile
if ($parent -and -not (Test-Path -LiteralPath $parent)) {
    New-Item -ItemType Directory -Path $parent -Force | Out-Null
}
Start-Transcript -Path $OutFile -Force | Out-Null

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;

public static class WindockDiagnostics
{
    [StructLayout(LayoutKind.Sequential)] struct RECT { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct MONITORINFOEX { public int cbSize; public RECT rcMonitor; public RECT rcWork; public uint dwFlags; [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string szDevice; }
    [StructLayout(LayoutKind.Sequential)]
    struct APPBARDATA { public int cbSize; public IntPtr hWnd; public uint uCallbackMessage; public uint uEdge; public RECT rc; public IntPtr lParam; }

    delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
    delegate bool MonitorEnumProc(IntPtr hMonitor, IntPtr hdc, IntPtr rect, IntPtr data);

    [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr value);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumWindowsProc callback, IntPtr lParam);
    [DllImport("user32.dll")] static extern bool EnumDisplayMonitors(IntPtr hdc, IntPtr clip, MonitorEnumProc callback, IntPtr data);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool GetMonitorInfoW(IntPtr monitor, ref MONITORINFOEX info);
    [DllImport("user32.dll")] static extern IntPtr MonitorFromWindow(IntPtr window, uint flags);
    [DllImport("user32.dll")] static extern IntPtr MonitorFromPoint(POINT point, uint flags);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr window, StringBuilder text, int length);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr window, StringBuilder text, int length);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern bool IsZoomed(IntPtr window);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr window, out RECT rect);
    [DllImport("user32.dll")] static extern int GetWindowLongW(IntPtr window, int index);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] static extern IntPtr GetWindowLongPtrW(IntPtr window, int index);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr window, int attr, out RECT rect, int size);
    [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr window, int attr, out uint value, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool SystemParametersInfoW(uint action, uint param, out RECT rect, uint flags);
    [DllImport("shell32.dll")] static extern UIntPtr SHAppBarMessage(uint message, ref APPBARDATA data);
    [DllImport("dwmapi.dll")] static extern int DwmIsCompositionEnabled(out bool enabled);

    static WindockDiagnostics() { SetProcessDpiAwarenessContext(new IntPtr(-4)); }

    static string Rect(RECT r) { return r.Left + "," + r.Top + "," + r.Right + "," + r.Bottom; }
    static string ClassOf(IntPtr h) { var b = new StringBuilder(256); GetClassNameW(h, b, b.Capacity); return b.ToString(); }
    static string TitleOf(IntPtr h) { var b = new StringBuilder(512); GetWindowTextW(h, b, b.Capacity); return b.ToString(); }
    static string ProcOf(uint pid) { try { return Process.GetProcessById((int)pid).ProcessName; } catch { return "?"; } }
    static string MonitorName(IntPtr monitor)
    {
        var i = new MONITORINFOEX(); i.cbSize = Marshal.SizeOf(typeof(MONITORINFOEX));
        if (!GetMonitorInfoW(monitor, ref i)) return "?";
        return i.szDevice + " monitor=" + Rect(i.rcMonitor) + " work=" + Rect(i.rcWork) + (i.dwFlags != 0 ? " primary" : "");
    }
    static bool Cloaked(IntPtr h) { uint v; return DwmGetWindowAttribute(h, 14, out v, 4) == 0 && v != 0; }

    public static string System()
    {
        var sb = new StringBuilder();
        sb.AppendLine("OS: " + Environment.OSVersion.VersionString);
        sb.AppendLine("64-bit process: " + Environment.Is64BitProcess + "; 64-bit OS: " + Environment.Is64BitOperatingSystem);
        bool comp; DwmIsCompositionEnabled(out comp); sb.AppendLine("DWM composition: " + comp);
        RECT work; bool ok = SystemParametersInfoW(0x30, 0, out work, 0);
        sb.AppendLine("SPI_GETWORKAREA: ok=" + ok + " rect=" + Rect(work));
        APPBARDATA state = new APPBARDATA(); state.cbSize = Marshal.SizeOf(typeof(APPBARDATA));
        ulong s = SHAppBarMessage(4, ref state).ToUInt64();
        APPBARDATA pos = new APPBARDATA(); pos.cbSize = Marshal.SizeOf(typeof(APPBARDATA));
        UIntPtr p = SHAppBarMessage(5, ref pos);
        sb.AppendLine("ABM_GETSTATE: " + s + " autoHide=" + ((s & 1) != 0) + " alwaysOnTop=" + ((s & 2) != 0));
        sb.AppendLine("ABM_GETTASKBARPOS: ok=" + (p != UIntPtr.Zero) + " edge=" + pos.uEdge + " rect=" + Rect(pos.rc));
        return sb.ToString();
    }

    public static string Monitors()
    {
        var sb = new StringBuilder();
        EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, delegate(IntPtr h, IntPtr dc, IntPtr r, IntPtr d)
        {
            sb.AppendLine(MonitorName(h));
            return true;
        }, IntPtr.Zero);
        return sb.ToString();
    }

    public static string Taskbars()
    {
        var sb = new StringBuilder();
        EnumWindows(delegate(IntPtr h, IntPtr l)
        {
            string c = ClassOf(h);
            if (c.IndexOf("Tray", StringComparison.OrdinalIgnoreCase) < 0 && c.IndexOf("Taskbar", StringComparison.OrdinalIgnoreCase) < 0 && c.IndexOf("Shell", StringComparison.OrdinalIgnoreCase) < 0)
                return true;
            uint pid; GetWindowThreadProcessId(h, out pid);
            string proc = ProcOf(pid);
            if (proc.ToLowerInvariant() != "explorer" && proc.ToLowerInvariant() != "windock" && proc.ToLowerInvariant() != "smooth") return true;
            RECT r; GetWindowRect(h, out r);
            int style = GetWindowLongW(h, -16);
            int ex = GetWindowLongW(h, -20);
            sb.AppendLine("hwnd=0x" + h.ToInt64().ToString("X") + " pid=" + pid + " proc=" + proc + " class=" + c +
                " visible=" + IsWindowVisible(h) + " cloaked=" + Cloaked(h) + " rect=" + Rect(r) +
                " style=0x" + style.ToString("X8") + " ex=0x" + ex.ToString("X8"));
            sb.AppendLine("  monitor=" + MonitorName(MonitorFromWindow(h, 2)));
            return true;
        }, IntPtr.Zero);
        return sb.ToString();
    }

    public static string Foreground()
    {
        IntPtr h = GetForegroundWindow();
        if (h == IntPtr.Zero) return "(none)\n";
        uint pid; GetWindowThreadProcessId(h, out pid);
        string c = ClassOf(h);
        RECT r; GetWindowRect(h, out r);
        RECT frame = r; DwmGetWindowAttribute(h, 9, out frame, Marshal.SizeOf(typeof(RECT)));
        IntPtr mon = MonitorFromWindow(h, 2);
        var mi = new MONITORINFOEX(); mi.cbSize = Marshal.SizeOf(typeof(MONITORINFOEX)); GetMonitorInfoW(mon, ref mi);
        long style = GetWindowLongPtrW(h, -16).ToInt64();
        long ex = GetWindowLongPtrW(h, -20).ToInt64();
        bool popup = (style & 0x80000000L) != 0;
        bool thick = (style & 0x00040000L) != 0;
        bool caption = (style & 0x00C00000L) == 0x00C00000L;
        bool maximize = (style & 0x01000000L) != 0;
        bool zoomed = IsZoomed(h);
        bool covers = r.Left <= mi.rcMonitor.Left && r.Top <= mi.rcMonitor.Top && r.Right >= mi.rcMonitor.Right && r.Bottom >= mi.rcMonitor.Bottom;
        bool wdFullscreen = false;
        string[] excluded = { "Progman", "WorkerW", "Shell_TrayWnd", "XamlExplorerHostIslandWindow", "IslandWindow", "Windows.UI.Core.CoreWindow", "ForegroundStaging", "MultitaskingViewFrame" };
        if (Array.IndexOf(excluded, c) < 0)
        {
            bool resizable = thick;
            bool maximised = zoomed || maximize;
            if (maximised && (resizable || caption) || resizable && !popup) wdFullscreen = false;
            else wdFullscreen = covers;
        }
        var sb = new StringBuilder();
        sb.AppendLine("hwnd=0x" + h.ToInt64().ToString("X") + " pid=" + pid + " proc=" + ProcOf(pid));
        sb.AppendLine("class=" + c + " title=" + TitleOf(h));
        sb.AppendLine("zoomed=" + zoomed + " style=0x" + style.ToString("X8") + " ex=0x" + ex.ToString("X8") +
            " popup=" + popup + " thickFrame=" + thick + " caption=" + caption + " maximizeStyle=" + maximize);
        sb.AppendLine("windowRect=" + Rect(r) + " extendedFrame=" + Rect(frame));
        sb.AppendLine("monitor=" + MonitorName(mon) + " coversMonitor=" + covers + " windockHeuristicFullscreen=" + wdFullscreen);
        return sb.ToString();
    }

    public static string WindowsOf(string needle)
    {
        var sb = new StringBuilder();
        EnumWindows(delegate(IntPtr h, IntPtr l)
        {
            if (!IsWindowVisible(h)) return true;
            uint pid; GetWindowThreadProcessId(h, out pid);
            string proc = ProcOf(pid);
            if (proc.IndexOf(needle, StringComparison.OrdinalIgnoreCase) < 0) return true;
            string c = ClassOf(h);
            RECT r; GetWindowRect(h, out r);
            long style = GetWindowLongPtrW(h, -16).ToInt64();
            long ex = GetWindowLongPtrW(h, -20).ToInt64();
            RECT frame = r; DwmGetWindowAttribute(h, 9, out frame, Marshal.SizeOf(typeof(RECT)));
            IntPtr mon = MonitorFromWindow(h, 2);
            var mi = new MONITORINFOEX(); mi.cbSize = Marshal.SizeOf(typeof(MONITORINFOEX)); GetMonitorInfoW(mon, ref mi);
            bool popup = (style & 0x80000000L) != 0, thick = (style & 0x00040000L) != 0, caption = (style & 0x00C00000L) == 0x00C00000L, maximize = (style & 0x01000000L) != 0;
            bool zoomed = IsZoomed(h);
            bool covers = r.Left <= mi.rcMonitor.Left && r.Top <= mi.rcMonitor.Top && r.Right >= mi.rcMonitor.Right && r.Bottom >= mi.rcMonitor.Bottom;
            sb.AppendLine("hwnd=0x" + h.ToInt64().ToString("X") + " pid=" + pid + " proc=" + proc + " class=" + c + " title=" + TitleOf(h));
            sb.AppendLine("zoomed=" + zoomed + " style=0x" + style.ToString("X8") + " ex=0x" + ex.ToString("X8") + " popup=" + popup + " thickFrame=" + thick + " caption=" + caption + " maximizeStyle=" + maximize);
            sb.AppendLine("windowRect=" + Rect(r) + " extendedFrame=" + Rect(frame) + " coversMonitor=" + covers + " monitor=" + MonitorName(mon));
            return true;
        }, IntPtr.Zero);
        return sb.Length == 0 ? "(none)\n" : sb.ToString();
    }
}
'@

try {
Write-Output '=== WinDock diagnostics ==='
Write-Output ("Time: " + (Get-Date).ToString('o'))
Write-Output ("Computer: " + $env:COMPUTERNAME + " User: " + $env:USERNAME)
$cv = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -ErrorAction SilentlyContinue
if ($cv) { Write-Output ("Windows: " + $cv.ProductName + " Build " + $cv.CurrentBuild + "." + $cv.UBR + " " + $cv.DisplayVersion) }

Write-Output '=== WinDock process ==='
$procs = Get-CimInstance Win32_Process -Filter "name='WinDock.exe' OR name='smooth.exe'" -ErrorAction SilentlyContinue
if ($procs) { $procs | ForEach-Object { Write-Output ("pid=" + $_.ProcessId + " path=" + $_.ExecutablePath + " cmd=" + $_.CommandLine) } } else { Write-Output '(not running)' }

Write-Output '=== WinDock data ==='
$dir = Join-Path $env:LOCALAPPDATA 'WinDock'
Write-Output ("DataDir=" + $dir + " exists=" + (Test-Path $dir))
foreach ($f in 'config.toml','taskbar.txt','workarea.txt') {
  $p = Join-Path $dir $f
  if (Test-Path $p) {
    Write-Output ("--- " + $f + " ---")
    Get-Content $p -ErrorAction SilentlyContinue | Select-String -Pattern '^edge =|^hide =|^replace_taskbar =|^rail_margin =|^\[bar\]|^[0-9 -]+$' | ForEach-Object { Write-Output $_.Line }
  } else { Write-Output ("--- " + $f + " (missing) ---") }
}

Write-Output '=== System / work area ==='
[WindockDiagnostics]::System()
Write-Output '=== Monitors (DPI-aware physical coordinates) ==='
[WindockDiagnostics]::Monitors()
Write-Output '=== Explorer/other taskbar-related windows ==='
[WindockDiagnostics]::Taskbars()
Write-Output '=== Foreground window (maximize the problematic app before running) ==='
[WindockDiagnostics]::Foreground()
Write-Output '=== SolidWorks windows (if present) ==='
[WindockDiagnostics]::WindowsOf('SLDWORKS')
Write-Output '=== End ==='
} finally {
    Stop-Transcript | Out-Null
}
Write-Output ("Diagnostics saved to: " + $OutFile)
