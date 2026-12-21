using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
public static class TerminalMenu {
    delegate bool NameCallback(IntPtr module, IntPtr type, IntPtr name, IntPtr data);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode)] static extern IntPtr LoadLibraryEx(string name, IntPtr file, uint flags);
    [DllImport("kernel32.dll")] static extern bool FreeLibrary(IntPtr module);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode)] static extern bool EnumResourceNames(IntPtr module,IntPtr type,NameCallback callback,IntPtr data);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr LoadMenu(IntPtr module, IntPtr name);
    [DllImport("user32.dll")] static extern bool DestroyMenu(IntPtr menu);
    [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr menu);
    [DllImport("user32.dll")] static extern IntPtr GetSubMenu(IntPtr menu, int index);
    [DllImport("user32.dll")] static extern uint GetMenuItemID(IntPtr menu, int index);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetMenuString(IntPtr menu,int index,StringBuilder text,int max,uint flags);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint pid);
    [DllImport("user32.dll")] static extern bool IsWindowEnabled(IntPtr hwnd);
    [DllImport("user32.dll")] static extern IntPtr GetWindow(IntPtr hwnd,uint cmd);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern bool PostMessage(IntPtr hwnd,uint msg,IntPtr id,IntPtr data);
    public static bool OwnedBy(IntPtr dialog,IntPtr owner) {
        var parent=GetWindow(dialog,4);
        if(parent==owner)return true;
        // An MFC application can own the picker through a temporary Afx proxy.
        uint parentPid,ownerPid;
        var name=new StringBuilder(128);
        return parent!=IntPtr.Zero && GetWindow(parent,4)==owner &&
            GetWindowThreadProcessId(parent,out parentPid)!=0 &&
            GetWindowThreadProcessId(owner,out ownerPid)!=0 && parentPid==ownerPid &&
            GetClassName(parent,name,name.Capacity)>0 && name.ToString().StartsWith("Afx:",StringComparison.Ordinal);
    }
    [DllImport("user32.dll")] static extern bool IsChild(IntPtr parent,IntPtr child);
    [DllImport("user32.dll")] static extern int GetDlgCtrlID(IntPtr control);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr window,StringBuilder text,int size);
    static bool IsClass(IntPtr window,string expected){
        var name=new StringBuilder(64);
        return GetClassName(window,name,name.Capacity)>0 && name.ToString()==expected;
    }
    // The custom-drawn Script popup can survive UIA Invoke. Its own close
    // message is allowed only for this exact popup and toolbar hierarchy.
    // Never direct a close at the terminal, a tab, a dialog or a menu item.
    public static bool CollapseScriptPopup(IntPtr main,IntPtr menu,IntPtr bar,uint expected) {
        uint mainPid,menuPid,barPid;
        if(main==menu || main==bar || menu==bar || main==IntPtr.Zero || menu==IntPtr.Zero ||
           bar==IntPtr.Zero || !IsClass(main,"VanDyke Software - SecureCRT") ||
           !IsWindowEnabled(main) || !IsWindowEnabled(menu) || !IsChild(menu,bar) ||
           GetWindowThreadProcessId(main,out mainPid)==0 || mainPid!=expected ||
           GetWindowThreadProcessId(menu,out menuPid)==0 || menuPid!=expected ||
           GetWindowThreadProcessId(bar,out barPid)==0 || barPid!=expected)return false;
        var name=new StringBuilder(192);
        if(GetClassName(bar,name,name.Capacity)==0 || !name.ToString().StartsWith("BCGPToolBar:"))return false;
        name.Length=0;
        if(GetClassName(menu,name,name.Capacity)==0 || !name.ToString().StartsWith("Afx:"))return false;
        return PostMessage(menu,0x0010,IntPtr.Zero,IntPtr.Zero);
    }
    // Classic file pickers sometimes lack an InvokePattern. Only the IDOK
    // button of the new, owned picker is eligible. No global input.
    public static bool AcceptPicker(IntPtr owner,IntPtr dialog,IntPtr button,uint expected){
        uint ownerPid,dialogPid,buttonPid;
        if(!OwnedBy(dialog,owner) || !IsChild(dialog,button) || !IsWindowEnabled(dialog)
          || !IsWindowEnabled(button) || !IsClass(dialog,"#32770") || !IsClass(button,"Button")
          || GetDlgCtrlID(button)!=1 || GetWindowThreadProcessId(owner,out ownerPid)==0
          || GetWindowThreadProcessId(dialog,out dialogPid)==0 || GetWindowThreadProcessId(button,out buttonPid)==0
          || ownerPid!=expected || dialogPid!=expected || buttonPid!=expected)return false;
        return PostMessage(button,0x00F5,IntPtr.Zero,IntPtr.Zero);
    }
    // Only allow the complete vendor menu path. Never pass a guessed ID,
    // a keystroke, a script path or a connection name through window messages.
    public static int FindPicker(string backend,string file){
        string script=@"(script|scripts|\u811a\u672c|\u8173\u672c)";
        string run=@"(run|run script|\u8fd0\u884c(\u811a\u672c)?|\u57f7\u884c(\u8173\u672c)?)";
        string prefix=backend=="xshell"?@"/(tools|\u5de5\u5177)":backend=="securecrt"?"":null;
        if(prefix==null || !String.Equals(System.IO.Path.GetFileName(file),backend+".exe",StringComparison.OrdinalIgnoreCase)) return 0;
        int result=0;
        foreach(var entry in Names(file)){
            int pos=entry.LastIndexOf('|');
            string path=Regex.Replace(entry.Substring(0,pos).Replace("&",""),@"\([A-Za-z]\)|[.\u2026]+$","").Trim();
            if(!Regex.IsMatch(path,"^"+prefix+"/"+script+"/"+run+"$",RegexOptions.IgnoreCase|RegexOptions.CultureInvariant))continue;
            int id;
            if(!Int32.TryParse(entry.Substring(pos+1),out id) || id<=0 || id>65535 || (result!=0 && result!=id))return 0;
            result=id;
        }
        return result;
    }
    public static bool OpenPicker(string backend,string file,IntPtr window,uint expected){
        int picker=FindPicker(backend,file);
        uint pid;
        if(picker==0 || window==IntPtr.Zero || !IsWindowEnabled(window) ||
           GetWindowThreadProcessId(window,out pid)==0 || pid!=expected)return false;
        return PostMessage(window,0x0111,(IntPtr)picker,IntPtr.Zero);
    }
    static List<string> Names(string file) {
        var names=new List<string>();

        // Only map the application as a read-only resource. Never initialize its code.
        IntPtr module=LoadLibraryEx(file,IntPtr.Zero,0x60);
        if (module==IntPtr.Zero) return names;
        try {
            EnumResourceNames(module,(IntPtr)4,delegate(IntPtr h, IntPtr t, IntPtr name, IntPtr data){
                var menu=LoadMenu(h,name);
                if (menu!=IntPtr.Zero) {try {Walk(menu,"",names,0);} finally {DestroyMenu(menu);}}
                return true;
            },IntPtr.Zero);
        } finally {FreeLibrary(module);}
        return names;
    }
    static void Walk(IntPtr menu,string parent,List<string> names,int depth){
        if(depth>6)return;
        for(int i=0;i<GetMenuItemCount(menu);i++){
            var s=new StringBuilder(512);
            if(GetMenuString(menu,i,s,s.Capacity,0x400)==0)continue;
            string label=parent+"/"+s.ToString().Split('\t')[0];
            IntPtr sub=GetSubMenu(menu,i);
            if(sub!=IntPtr.Zero){Walk(sub,label,names,depth+1);}
            else {names.Add(label+"|"+GetMenuItemID(menu,i));}
        }
    }
}
