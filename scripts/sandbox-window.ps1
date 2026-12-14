# Shared message helpers for the disposable Windows Sandbox tests.
Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class LiveKeys {
 [DllImport("user32.dll",CharSet=CharSet.Unicode)]
 static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
 [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h,out int pid);
 [DllImport("user32.dll",CharSet=CharSet.Unicode)]
 static extern int GetWindowText(IntPtr h,System.Text.StringBuilder text,int length);
 public static IntPtr Window(int id,int index){
    IntPtr h=IntPtr.Zero;
    while((h=FindWindowEx(IntPtr.Zero,h,"WtRsWindow",null))!=IntPtr.Zero){
        int pid;GetWindowThreadProcessId(h,out pid);
        if(pid==id && index--==0)return h;
    }
    return IntPtr.Zero;
 }
 public static string Title(IntPtr h){
    var text=new System.Text.StringBuilder(512);
    GetWindowText(h,text,512);
    return text.ToString();
 }
 [DllImport("user32.dll",CharSet=CharSet.Unicode)]
 public static extern IntPtr SendMessage(IntPtr h,uint m,int w,int l);
}
"@
function Send-Line($handle,$line){
    if(!$handle.ToInt64()){throw "Missing window"}
    foreach($ch in $line.ToCharArray()){[void][LiveKeys]::SendMessage($handle,258,[int]$ch,1)}
    [void][LiveKeys]::SendMessage($handle,256,13,1)
    [void][LiveKeys]::SendMessage($handle,258,13,1)
    [void][LiveKeys]::SendMessage($handle,257,13,1)
}
