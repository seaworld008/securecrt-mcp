# This is a post-install convenience. Managed files stay usable without links.
$ErrorActionPreference='Stop'
$directory=$env:MCP_SHORTCUT_ROOT
$base=$env:MCP_SHORTCUT_APP
if (!$directory) {
    $homePath=[Environment]::GetFolderPath('UserProfile')
    if (!$homePath -or $env:USERPROFILE -ine $homePath -or $base -ine (Join-Path $homePath '.securecrt-mcp')) {return}
    $programs=[Environment]::GetFolderPath('Programs')
    if (!$programs -or !$programs.StartsWith($homePath+'\',[StringComparison]::OrdinalIgnoreCase)) {return}
    $directory=Join-Path $programs 'SecureCRT MCP'
}
if ($directory -notmatch '^[A-Za-z]:\\') {throw 'Choose a local shortcuts directory'}
[IO.Directory]::CreateDirectory($directory) | Out-Null
if ((Get-Item -LiteralPath $directory).Attributes -band [IO.FileAttributes]::ReparsePoint) {throw 'Linked shortcut directory refused'}
# The WScript.Shell TargetPath property uses the active Windows ANSI code
# page. Use the Unicode shell link interface for both saving and read-back.
Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Text;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;
public static class McpShortcut {
    [ComImport, Guid("00021401-0000-0000-C000-000000000046")]
    class ShellLink {}
    [ComImport, Guid("000214F9-0000-0000-C000-000000000046"),
        InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IShellLinkW {
        void GetPath([Out,MarshalAs(UnmanagedType.LPWStr)] StringBuilder file,int count,IntPtr data,uint flags);
        void GetIDList(out IntPtr list);
        void SetIDList(IntPtr list);
        void GetDescription([Out,MarshalAs(UnmanagedType.LPWStr)] StringBuilder description,int count);
        void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string description);
        void GetWorkingDirectory([Out,MarshalAs(UnmanagedType.LPWStr)] StringBuilder dir,int count);
        void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string dir);
        void GetArguments([Out,MarshalAs(UnmanagedType.LPWStr)] StringBuilder args,int count);
        void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string args);
        void GetHotkey(out short key);
        void SetHotkey(short key);
        void GetShowCmd(out int cmd);
        void SetShowCmd(int cmd);
        void GetIconLocation([Out,MarshalAs(UnmanagedType.LPWStr)] StringBuilder icon,int count,out int index);
        void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string icon,int index);
        void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string file,uint reserved);
        void Resolve(IntPtr window,uint flags);
        void SetPath([MarshalAs(UnmanagedType.LPWStr)] string file);
    }
    [DllImport("kernel32.dll",CharSet=CharSet.Unicode)]
    static extern uint GetLongPathName(string path,StringBuilder result,int size);
    static string Full(string path){
        if(path.Length<3 || path[1]!=':' || path[2]!='\\')throw new IOException("Unexpected shortcut location");
        var result=new StringBuilder(32768);
        var n=GetLongPathName(path,result,result.Capacity);
        if(n==0 || n>=result.Capacity)throw new IOException("Cannot verify shortcut location");
        return result.ToString();
    }
    static void Verify(string file,string target){
        if((File.GetAttributes(file)&FileAttributes.ReparsePoint)!=0)throw new IOException("Linked shortcut refused");
        var link=(IShellLinkW)new ShellLink();
        try {
            ((IPersistFile)link).Load(file,0);
            var stored=new StringBuilder(32768);
            var args=new StringBuilder(32768);
            link.GetPath(stored,stored.Capacity,IntPtr.Zero,4);
            link.GetArguments(args,args.Capacity);
            if(args.Length!=0 || !String.Equals(Full(stored.ToString()),Full(target),StringComparison.OrdinalIgnoreCase))
                throw new IOException("Unrelated existing shortcut preserved");
        } finally {Marshal.FinalReleaseComObject(link);}
    }
    public static void Ensure(string file,string target,string label){
        if(File.Exists(file)){Verify(file,target);return;}
        string stage=Path.Combine(Path.GetDirectoryName(file),Guid.NewGuid().ToString("N")+".lnk");
        try {
            var link=(IShellLinkW)new ShellLink();
            try {
                link.SetPath(target);
                link.SetDescription(label);
                link.SetWorkingDirectory(Path.GetDirectoryName(target));
                ((IPersistFile)link).Save(stage,true);
            } finally {Marshal.FinalReleaseComObject(link);}
            Verify(stage,target);
            try {File.Move(stage,file);}
            catch(IOException) {if(!File.Exists(file))throw;Verify(file,target);}
        } finally {if(File.Exists(stage))File.Delete(stage);}
    }
}
'@
$items=@{
    'Start SecureCRT MCP'='start-securecrt.cmd'
    'Start Xshell MCP'='start-xshell.cmd'
    'MCP Terminal Status'='terminal-status.cmd'
    'Check MCP Updates'='check-update.cmd'
    'Update SecureCRT MCP'='update.cmd'
}
foreach ($label in $items.Keys) {
    $destination=Join-Path $directory ($label+'.lnk')
    $target=Join-Path $base $items[$label]
    if (!(Test-Path -LiteralPath $target -PathType Leaf)) {throw 'Managed launcher missing'}
    [McpShortcut]::Ensure($destination,$target,$label)
}
[Console]::Write('shortcuts=ready')
