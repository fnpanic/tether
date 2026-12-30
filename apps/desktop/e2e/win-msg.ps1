# Close the windows of a process on this desktop, tell them that Windows signs out, or choose Quit in its tray menu.
#   win-msg.ps1 -Id <pid> -What close|signout|quit      (start it with hidden-run.ps1 for a hidden desktop)
param([Parameter(Mandatory)][int]$Id, [Parameter(Mandatory)][ValidateSet('close', 'signout', 'quit')][string]$What)
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
public static class WinMsg {
  delegate bool Each(IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(Each f, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr w, out uint pid);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr w, System.Text.StringBuilder s, int n);
  [DllImport("user32.dll")] static extern bool PostMessage(IntPtr w, uint m, IntPtr a, IntPtr b);
  [DllImport("user32.dll")] static extern IntPtr SendMessageTimeout(IntPtr w, uint m, IntPtr a, IntPtr b, uint flags, uint ms, out IntPtr r);
  static List<IntPtr> Of(uint id, string cls) {
    var all = new List<IntPtr>();
    EnumWindows((w, l) => {
      uint p; GetWindowThreadProcessId(w, out p);
      var c = new System.Text.StringBuilder(64);
      GetClassName(w, c, 64);
      if (p == id && c.ToString() == cls) all.Add(w);
      return true;
    }, IntPtr.Zero);
    return all;
  }
  // The menu numbers its entries from 1000 on: the menu, Open (which only shows the main window), Quit.
  public static void Quit(uint id) {
    foreach (var w in Of(id, "tray_icon_app")) for (int i = 1000; i < 1003; i++) PostMessage(w, 0x111, new IntPtr(i), IntPtr.Zero);
  }
  public static void Go(uint id, bool signout) {
    var all = new List<IntPtr>();
    EnumWindows((w, l) => { uint p; GetWindowThreadProcessId(w, out p); if (p == id) all.Add(w); return true; }, IntPtr.Zero);
    IntPtr r;
    // WM_CLOSE to the app's window only (its helper windows count as visible and must not get it), or
    // WM_QUERYENDSESSION and WM_ENDSESSION to every window, as Windows does.
    if (!signout) {
      foreach (var w in all) {
        var c = new System.Text.StringBuilder(64);
        GetClassName(w, c, 64);
        if (c.ToString() == "Tauri Window") PostMessage(w, 0x10, IntPtr.Zero, IntPtr.Zero);
      }
      return;
    }
    var logoff = new IntPtr(unchecked((int)0x80000000));
    foreach (var w in all) SendMessageTimeout(w, 0x11, IntPtr.Zero, logoff, 2, 5000, out r);
    foreach (var w in all) SendMessageTimeout(w, 0x16, new IntPtr(1), logoff, 2, 5000, out r);
  }
}
'@
if ($What -eq 'quit') { [WinMsg]::Quit($Id) } else { [WinMsg]::Go($Id, $What -eq 'signout') }
