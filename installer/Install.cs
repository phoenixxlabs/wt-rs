using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using Microsoft.Win32;
using Folder = System.Environment.SpecialFolder;

[assembly: AssemblyTitle("wt-rs Setup")]
[assembly: AssemblyCompany("PhoenixxLabs")]
[assembly: AssemblyProduct("wt-rs")]

internal static class Install
{
    public static readonly Assembly App = Assembly.GetExecutingAssembly();
    public static readonly string Version = App.GetName().Version.ToString(3);
    public static readonly string Root = Path.Combine(Environment.GetFolderPath(Folder.LocalApplicationData), @"Programs\wt-rs");
    public static readonly string Terminal = Path.Combine(Root, "wt.exe");
    public static readonly string Setup = Path.Combine(Root, "wt-rs-setup.exe");
    public static readonly string Azure = Path.Combine(Root, "wt-azure.exe");
    const string Key = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\PhoenixxLabs.wt-rs";
    static readonly string[] Files = {"wt.exe","wt-azure.exe","wt-rs-setup.exe","LICENSE","COMMERCIAL-LICENSE.md",
        "README.md","CONTRIBUTING.md","SECURITY.md","CHANGELOG.md",@"docs\GUIDE.md",@"docs\AZURE.md",
        @"docs\RELEASE.md",@"docs\ARCHITECTURE.md",@"docs\dependency-notices.txt",@"docs\MEMORY.md",@"docs\images\phoenixxlabs.png"};
    public static bool Installed {
        get { return String.Equals((string)Registry.GetValue(@"HKEY_CURRENT_USER\" + Key, "InstallLocation", null),Root,StringComparison.OrdinalIgnoreCase); }
    }
    public static string Link(Folder f)
    {
        string dir = Environment.GetFolderPath(f, Environment.SpecialFolderOption.DoNotVerify);
        if (String.IsNullOrEmpty(dir)) throw new IOException("Windows could not locate the shortcuts folder.");
        return Path.Combine(dir, "wt-rs.lnk");
    }
    public static Stream Resource(string name)
    {
        Stream stream = App.GetManifestResourceStream(name);
        if (stream == null) throw new IOException("Missing setup file " + name);
        return stream;
    }

    // Backups stay on the destination volume so even a redirected desktop can be restored.
    static void Swap(string target, Action<string> create, Stack<Action> undo, List<string> backups)
    {
        string suffix = "." + Guid.NewGuid().ToString("N");
        if (File.Exists(target)) {
            string backup = target + suffix + ".old";
            File.Move(target, backup);
            undo.Push(delegate { File.Move(backup, target); });
            backups.Add(backup);
        }
        if (create == null) return;
        string temp = target + suffix + Path.GetExtension(target);
        try {
            create(temp);
            File.Move(temp, target);
            undo.Push(delegate { File.Delete(target); });
        } finally { if (File.Exists(temp)) File.Delete(temp); }
    }

    static void Shortcut(Folder folder, bool want, Stack<Action> undo, List<string> backups, bool resume=false)
    {
        string link = Link(folder);
        if (resume) link=Path.Combine(Path.GetDirectoryName(link),"Resume wt-rs.lnk");
        if (!want && !File.Exists(link)) return;
        dynamic shell = Activator.CreateInstance(Type.GetTypeFromProgID("WScript.Shell", true));
        if (File.Exists(link)) {
            dynamic old = shell.CreateShortcut(link);
            if (!String.Equals(old.TargetPath, Terminal, StringComparison.OrdinalIgnoreCase)) {
                if (!want) return;
                throw new IOException("Another shortcut already uses " + link);
            }
        }
        Directory.CreateDirectory(Path.GetDirectoryName(link));
        Action<string> save = delegate(string path) {
            dynamic lnk = shell.CreateShortcut(path);
            lnk.TargetPath = Terminal;
            lnk.WorkingDirectory = Environment.GetFolderPath(Folder.UserProfile);
            lnk.IconLocation = Terminal + ",0";
            lnk.Description = resume ? "Resume the last closed wt-rs window" : "wt-rs terminal";
            if (resume) lnk.Arguments="--restore";
            lnk.Save();
        };
        Swap(link, want ? save : null, undo, backups);
    }

    static readonly string Commands = Path.Combine(Root,"bin");
    const string PathFlag = "AzurePathAdded";
    [System.Runtime.InteropServices.DllImport("user32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode)]
    static extern bool PostMessage(IntPtr hwnd, uint msg, IntPtr wparam, IntPtr lparam);

    delegate bool WindowCallback(IntPtr hwnd, IntPtr param);
    [System.Runtime.InteropServices.DllImport("user32.dll")]
    static extern bool EnumWindows(WindowCallback callback, IntPtr param);
    [System.Runtime.InteropServices.DllImport("user32.dll")]
    static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int pid);
    [System.Runtime.InteropServices.DllImport("user32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode)]
    static extern int GetClassName(IntPtr hwnd, System.Text.StringBuilder name, int length);

    // Notify after committing the version marker. Include windows hidden in the tray.
    static void NotifyInstalledProcesses()
    {
        const uint Installed = 0x8000 + 144;
        var targets = new System.Collections.Generic.HashSet<int>();
        foreach (Process process in Process.GetProcessesByName("wt")) using (process) {
            try {
                if (String.Equals(process.MainModule.FileName,Terminal,StringComparison.OrdinalIgnoreCase))
                    targets.Add(process.Id);
            } catch (InvalidOperationException) {} catch (System.ComponentModel.Win32Exception) {}
        }
        if (targets.Count == 0) return;
        var name = new System.Text.StringBuilder(64);
        EnumWindows(delegate(IntPtr hwnd, IntPtr param) {
            int pid;
            GetWindowThreadProcessId(hwnd, out pid);
            if (targets.Contains(pid) && GetClassName(hwnd,name,name.Capacity) > 0 && name.ToString() == "WtRsWindow")
                PostMessage(hwnd,Installed,IntPtr.Zero,IntPtr.Zero);
            return true;
        },IntPtr.Zero);
    }

    [System.Runtime.InteropServices.DllImport("user32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode)]
    static extern IntPtr SendMessageTimeout(IntPtr hwnd, uint msg, IntPtr wparam, string lparam, uint flags, uint timeout, out IntPtr result);

    // Leave the terminal itself out of PATH so that Windows Terminal keeps its wt alias.
    static void AzureCommands(bool enable, Stack<Action> undo, List<string> backups)
    {
        bool managed = Registry.GetValue(@"HKEY_CURRENT_USER\"+Key,PathFlag,null)!=null;
        if (!enable && !managed) return;
        if (enable) Directory.CreateDirectory(Commands);
        foreach (string name in new[]{"azure.exe","azure-rs.exe","wt-azure.exe"}) {
            string path = Path.Combine(Commands,name);
            if (!managed && File.Exists(path)) throw new IOException("Command already exists: "+path);
            Action<string> copy = delegate(string temp) { File.Copy(Azure,temp); };
            Swap(path,enable ? copy : null,undo,backups);
        }
        using (var env = Registry.CurrentUser.CreateSubKey("Environment")) {
            string raw = (string)env.GetValue("Path",null,RegistryValueOptions.DoNotExpandEnvironmentNames);
            var kind = raw==null ? RegistryValueKind.ExpandString : env.GetValueKind("Path");
            var parts = new List<string>((raw??"").Split(';'));
            int i = parts.FindLastIndex(p => String.Equals(Environment.ExpandEnvironmentVariables(p).Trim('"').TrimEnd('\\'),Commands,StringComparison.OrdinalIgnoreCase));
            bool added = Object.Equals(Registry.GetValue(@"HKEY_CURRENT_USER\"+Key,PathFlag,null),1);
            string next = raw;
            if (enable && i<0) {
                next = String.IsNullOrEmpty(raw) ? Commands : raw+";"+Commands;
                added = true;
            } else if (!enable && added && i>=0) {
                parts.RemoveAt(i);
                next = String.Join(";",parts);
            }
            if (next!=raw) {
                undo.Push(delegate {
                    using (var rollback=Registry.CurrentUser.CreateSubKey("Environment")) {
                        if (raw==null) rollback.DeleteValue("Path",false);
                        else rollback.SetValue("Path",raw,kind);
                    }
                });
                if (String.IsNullOrEmpty(next)) env.DeleteValue("Path",false);
                else env.SetValue("Path",next,kind);
            }
            if (enable) using (var key=Registry.CurrentUser.CreateSubKey(Key)) key.SetValue(PathFlag,added ? 1 : 0);
            else using (var key=Registry.CurrentUser.CreateSubKey(Key)) key.DeleteValue(PathFlag,false);
        }
    }

    static void Register(bool remove, bool cloud, Stack<Action> undo, List<string> backups)
    {
        var original = new Dictionary<string,object>();
        using (var old = Registry.CurrentUser.OpenSubKey(Key)) {
            if (old != null) foreach (string k in old.GetValueNames()) original[k] = old.GetValue(k);
        }
        undo.Push(delegate {
            Registry.CurrentUser.DeleteSubKey(Key,false);
            if (original.Count > 0) using (var key = Registry.CurrentUser.CreateSubKey(Key))
                foreach (var item in original) key.SetValue(item.Key,item.Value);
        });
        AzureCommands(cloud && !remove,undo,backups);
        if (remove) { Registry.CurrentUser.DeleteSubKey(Key,false); return; }
        using (var key = Registry.CurrentUser.CreateSubKey(Key)) {
            key.SetValue("DisplayName","wt-rs");
            key.SetValue("DisplayVersion",Version);
            key.SetValue("Publisher","PhoenixxLabs");
            key.SetValue("InstallLocation",Root);
            key.SetValue("DisplayIcon","\"" + Terminal + "\",0");
            key.SetValue("UninstallString","\"" + Setup + "\" --uninstall");
            key.SetValue("ModifyPath","\"" + Setup + "\"");
            key.SetValue("NoRepair",1);
        }
    }

    public static void Apply(bool remove, bool azure, bool desktop)
    {
        bool owned = Installed;
        if (remove && !owned) throw new IOException("wt-rs is not installed for this Windows account.");
        if (!owned && Directory.Exists(Root) && Directory.GetFileSystemEntries(Root).Length != 0)
            throw new IOException("The destination already contains files. Move that folder first to keep your existing copy.");
        if (remove) {
            string command = Registry.GetValue(@"HKEY_CURRENT_USER\Software\Classes\CLSID\{7C1E4B92-3A5D-4F08-B6E1-9D2A8C5F3E17}\LocalServer32","","") as string;
            if (command != null && command.IndexOf(Terminal,StringComparison.OrdinalIgnoreCase)>=0)
                throw new IOException("Restore your previous default terminal in wt-rs settings first.");
        }
        string docs = Path.Combine(Root,"docs");
        string images = Path.Combine(docs,"images");
        foreach (string dir in new[]{Root,docs,images,Commands}) {
            if (Directory.Exists(dir) && (File.GetAttributes(dir)&FileAttributes.ReparsePoint)!=0)
                throw new IOException("Choose a regular installation folder. Setup will not follow a folder link.");
        }
        if (remove) foreach (string path in new[]{Terminal,Azure}) {
            if (File.Exists(path)) {
                try { using (File.Open(path,FileMode.Open,FileAccess.ReadWrite,FileShare.None)) {} }
                catch (IOException) { throw new IOException("Close wt-rs and Azure Cloud Shell normally, then try again. Setup will not close your sessions."); }
            }
        }
        var undo = new Stack<Action>();
        var backups = new List<string>();
        try {
            if (!remove) Directory.CreateDirectory(images);
            foreach (string file in Files) {
                bool include = !remove && (azure || file != "wt-azure.exe");
                Action<string> extract = delegate(string path) {
                    if (file=="wt-rs-setup.exe") File.Copy(App.Location,path);
                    else using (var input = Resource(Path.GetFileName(file)))
                    using (var output = new FileStream(path,FileMode.CreateNew,FileAccess.Write)) input.CopyTo(output);
                };
                Swap(Path.Combine(Root,file),include ? extract : null,undo,backups);
            }
            Shortcut(Folder.Programs,!remove,undo,backups);
            Shortcut(Folder.Programs,!remove,undo,backups,true);
            Shortcut(Folder.DesktopDirectory,!remove && desktop,undo,backups);
            Register(remove,azure,undo,backups);
            // Commit signal for running windows, only after the installation is complete.
            Action<string> stamp = delegate(string path) { File.WriteAllText(path,Version); };
            Swap(Path.Combine(Root,"wt-live.version"),remove ? null : stamp,undo,backups);
        } catch {
            bool failed = false;
            while (undo.Count>0) try { undo.Pop()(); } catch { failed=true; }
            if (failed) throw new IOException("Rollback was incomplete. Keep the .old files in the installation folder for recovery.");
            throw;
        }
        if (!remove) NotifyInstalledProcesses();
        IntPtr result;
        SendMessageTimeout(new IntPtr(0xffff),0x1a,IntPtr.Zero,"Environment",2,100,out result);
        foreach (string image in new[]{Terminal,Azure}) {
            if (!Directory.Exists(Root)) continue;
            foreach (string path in Directory.GetFiles(Root,Path.GetFileName(image)+".*.old")) {
                Guid id;
                if (Guid.TryParseExact(Path.GetExtension(Path.GetFileNameWithoutExtension(path)).TrimStart('.'),"N",out id))
                    backups.Add(path);
            }
        }
        foreach (string path in backups) try { File.Delete(path); } catch (IOException) {} catch (UnauthorizedAccessException) {}
        foreach (string dir in remove ? new[]{Commands,images,docs,Root} : new[]{Commands}) {
            try { if (Directory.Exists(dir) && Directory.GetFileSystemEntries(dir).Length==0) Directory.Delete(dir); }
            catch (IOException) {}
        }
    }
}
