// Windows Active Scripting bridge. ES3 only; native APIs stay on the host thread.
// This module is also exercised with deterministic native API fixtures.
var MCP_WINDOWS_VERSION = "0.7.0";
function mcpFail(message) { throw String(message); }
function mcpError(e) { return String(e.description || e.message || e) + (e.number ? " ("+e.number+")" : ""); }
function mcpNow() { return new Date().getTime(); }
function mcpIpcYieldMs(lastResponse,now) {
    // Rust normally submits the next exchange just after this response. Keep
    // that short burst responsive without removing the native message pump or
    // turning an idle terminal into a permanent fast polling loop.
    var elapsed=now-lastResponse;
    return lastResponse>0 && elapsed>=0 && elapsed<25?1:15;
}
function mcpOwn(o, k) { return Object.prototype.hasOwnProperty.call(o, k); }
function mcpCount(o) { var n=0;for(var k in o) if(mcpOwn(o,k)) n++;return n; }
function mcpTrim(s) { return String(s).replace(/\s+$/, ""); }
function mcpUtf8(s) { return unescape(encodeURIComponent(String(s))); }
function mcpSize(s) { return mcpUtf8(s).length; }
function mcpString(s, name, limit) {
    if (typeof s != "string" || s.length > (limit || 65536)) mcpFail("invalid " + name);
    return s;
}
function mcpJson(value) {
    function quote(s) {
        return '"' + String(s).replace(/["\\\u0000-\u001f\u007f-\uffff]/g, function(c) {
            if (c == '"' || c == "\\") return "\\" + c;
            return "\\u" + ("0000" + c.charCodeAt(0).toString(16)).slice(-4);
        }) + '"';
    }
    if (value === null || typeof value == "undefined") return "null";
    if (typeof value == "string") return quote(value);
    if (typeof value == "boolean") return value ? "true" : "false";
    if (typeof value == "number") { if (!isFinite(value)) mcpFail("invalid JSON number"); return String(value); }
    var out = [], k;
    if (value instanceof Array) {
        for (k = 0; k < value.length; k++) out.push(mcpJson(value[k]));
        return "[" + out.join(",") + "]";
    }
    for (k in value) if (mcpOwn(value, k)) out.push(quote(k) + ":" + mcpJson(value[k]));
    return "{" + out.join(",") + "}";
}
function mcpParse(source) {
    // Never eval IPC JSON. Bound recursive descent and reject duplicate/prototype keys.
    source = String(source).replace(/^\ufeff/, "");
    var i = 0, depth = 0;
    function ws() { while (/\s/.test(source.charAt(i)) && i < source.length) i++; }
    function str() {
        var out = "", c, h;
        i++;
        while (i < source.length) {
            c = source.charAt(i++);
            if (c == '"') return out;
            if (c == "\\") {
                c = source.charAt(i++);
                if (c == "u") {
                    h = source.substr(i, 4);
                    if (!/^[0-9a-fA-F]{4}$/.test(h)) mcpFail("invalid JSON escape");
                    out += String.fromCharCode(parseInt(h, 16)); i += 4;
                } else {
                    var escapes = {'"':'"', '\\':'\\', '/':'/', b:'\b', f:'\f', n:'\n', r:'\r', t:'\t'};
                    if (!mcpOwn(escapes, c)) mcpFail("invalid JSON escape");
                    out += escapes[c];
                }
            } else { if (c.charCodeAt(0) < 32) mcpFail("invalid JSON string"); out += c; }
        }
        mcpFail("unterminated JSON string");
    }
    function value() {
        if (++depth > 32) mcpFail("JSON nesting limit");
        ws(); var c = source.charAt(i), result, key, match;
        if (c == '"') result = str();
        else if (c == "{" || c == "[") {
            var object = c == "{"; result = object ? {} : []; i++; ws();
            if (source.charAt(i) != (object ? "}" : "]")) while (true) {
                if (object) {
                    if (source.charAt(i) != '"') mcpFail("invalid JSON key");
                    key = str(); ws();
                    if (key == "__proto__" || key == "constructor" || key == "prototype" || mcpOwn(result, key)) mcpFail("invalid JSON key");
                    if (source.charAt(i++) != ":") mcpFail("invalid JSON colon");
                    result[key] = value();
                } else result.push(value());
                ws(); c = source.charAt(i);
                if (c != ",") break;
                i++; ws();
            }
            if (source.charAt(i++) != (object ? "}" : "]")) mcpFail("invalid JSON end");
        } else {
            match = /^(true|false|null|-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?)/.exec(source.substr(i));
            if (!match) mcpFail("invalid JSON value");
            i += match[0].length;
            result = match[0] == "true" ? true : match[0] == "false" ? false : match[0] == "null" ? null : Number(match[0]);
            if (typeof result == "number" && !isFinite(result)) mcpFail("invalid JSON number");
        }
        depth--; return result;
    }
    var result = value(); ws(); if (i != source.length) mcpFail("trailing JSON data"); return result;
}
function mcpSha256(text) {
    var bytes = mcpUtf8(text), words = [], i, j, a, b, c, d, e, f, g, h, t1, t2;
    var H = [0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19];
    var K = [0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2];
    function ro(x,n) { return (x >>> n) | (x << (32-n)); }
    for (i=0;i<bytes.length;i++) words[i>>2] = (words[i>>2] || 0) | bytes.charCodeAt(i) << (24-(i%4)*8);
    words[bytes.length>>2] = (words[bytes.length>>2] || 0) | 0x80 << (24-(bytes.length%4)*8);
    var total = ((bytes.length+9+63)>>6)<<4;
    for (i=0;i<total;i++) words[i] = words[i] || 0;
    words[total-1] = bytes.length*8;
    for (i=0;i<total;i+=16) {
        var w = words.slice(i,i+16);
        for (j=16;j<64;j++) w[j] = ((ro(w[j-2],17)^ro(w[j-2],19)^(w[j-2]>>>10))+w[j-7]+(ro(w[j-15],7)^ro(w[j-15],18)^(w[j-15]>>>3))+w[j-16])|0;
        a=H[0];b=H[1];c=H[2];d=H[3];e=H[4];f=H[5];g=H[6];h=H[7];
        for(j=0;j<64;j++) {
            t1=(h+(ro(e,6)^ro(e,11)^ro(e,25))+((e&f)^(~e&g))+K[j]+w[j])|0;
            t2=((ro(a,2)^ro(a,13)^ro(a,22))+((a&b)^(a&c)^(b&c)))|0;
            h=g;g=f;f=e;e=(d+t1)|0;d=c;c=b;b=a;a=(t1+t2)|0;
        }
        var v=[a,b,c,d,e,f,g,h]; for(j=0;j<8;j++) H[j]=(H[j]+v[j])|0;
    }
    var hex="";for(i=0;i<8;i++) hex+=("00000000"+(H[i]>>>0).toString(16)).slice(-8);return hex;
}
function McpWindowsAdapter(host, backend, instance, runtime, sourceHash) {
    this.host=host;this.backend=backend;this.instance=instance;this.runtime=runtime || {};
    this.sourceHash=sourceHash;this.sessions={};this.attachments={};this.tokens={};this.captures={};this.unresolved={};
    this.owner="legacy";this.deadline=0;this.sent=false;this.counter=0;
    this.events=[];this.stage="created";this.observedApis={};this.lastClock=mcpNow();
    this.metrics={requests:0,native_reads:0,context_rejections:0,expired_probes:0};
}
McpWindowsAdapter.prototype.unique=function(kind) { return this.instance+"/"+kind+"/"+(++this.counter); };
McpWindowsAdapter.prototype.record=function(event,capture,detail) {
    this.events.push({time_ms:mcpNow(),event:event,capture_id:capture || null,detail:detail || null});
    if(this.events.length>32) this.events.shift();
};
McpWindowsAdapter.prototype.metadata=function(tab) {
    if(this.backend=="xshell") {
        var s=this.host.Session;
        return {session_name:String(s.SessionName),tab_text:String(s.TabText),remote_address:String(s.RemoteAddress),remote_port:Number(s.RemotePort),user:String(s.UserName)};
    }
    this.stage="read tab.Session.Config";
    var cfg=tab.Session.Config;
    function option(name) { try { var value=cfg.GetOption(name);return value==null?null:String(value); } catch(e) { return null; } }
    return {configured_host:option("Hostname"),configured_user:option("Username"),protocol:option("Protocol Name"),port:option("Port")};
};
McpWindowsAdapter.prototype.screenObject=function(entry) { return this.backend=="xshell" ? this.host.Screen : entry.tab.Screen; };
McpWindowsAdapter.prototype.get=function(s,r,c,r2,c2) { this.metrics.native_reads++;var value=String(this.backend=="xshell"?s.Get(r,c,r2,c2):s.Get2(r,c,r2,c2));this.observedApis[this.backend=="xshell"?"xsh.Screen.Get":"tab.Screen.Get2"]=true;return value; };
McpWindowsAdapter.prototype.completedRows=function(s,r,c,r2,c2) {
    // Get can expose a transient layout while the native renderer finishes a
    // burst. Compare the same completed range across bounded receive pumps;
    // never remove blank lines or treat a changing layout as captured bytes.
    var previous=this.get(s,r,c,r2,c2);
    for(var attempt=0;attempt<3;attempt++) {
        this.yieldHost(20);
        var current=this.get(s,r,c,r2,c2);
        if(current==previous) return current;
        previous=current;
    }
    mcpFail("unstable_capture: completed rows changed; inspect without replay");
};
McpWindowsAdapter.prototype.rollingFrame=function(c,s,row) {
    // CurrentRow is relative to retained scrollback, not a monotonic stream
    // cursor. At its limit, a short command can leave it unchanged. Recover
    // only this operation's exact BEGIN within the current visible frame.
    // Never search older history or infer overlap from repeated output lines.
    var marker=/^MCP_END_([a-f0-9]{32})$/.exec(c.marker || "");
    if(!marker || (!c.frameMode && c.delivered)) return {handled:false};
    // Xshell Rows includes retained scrollback on older builds. Use the same
    // bounded 50-row context window as readScreen, never the whole buffer.
    var first=Math.max(1,row-49),last=row-1;
    if(last<first) return {handled:false};
    var frame=this.get(s,first,1,last,Number(s.Columns)).replace(/\r\n/g,"\n"),again=this.get(s,first,1,last,Number(s.Columns)).replace(/\r\n/g,"\n");
    if(frame!=again || row!=Number(s.CurrentRow)) return {handled:true,text:"",overflow:false};
    var begin="MCP_BEGIN_"+marker[1]+"\n",at=frame.lastIndexOf(begin);
    this.record("screen_anchor",c.id,{row:row,start_row:c.row,first_row:first,last_row:last,frame_characters:frame.length,begin_found:at>=0,frame_mode:!!c.frameMode});
    // At a clamped cursor, the command echo may replace the old prompt before
    // BEGIN has arrived. Await that exact line instead of declaring overflow
    // or consuming unowned bytes. A frame that already delivered BEGIN must
    // retain it and the entire delivered prefix.
    if(at<0 || (at>0 && frame.charAt(at-1)!="\n")) return {handled:true,overflow:!!c.frameMode,text:""};
    var owned=frame.substr(at);if(!/\n$/.test(owned)) owned+="\n";
    if(c.frameMode && owned.indexOf(c.frameText)!=0) return {handled:true,overflow:true,text:""};
    var text=c.frameMode?owned.substr(c.frameText.length):owned;
    c.frameMode=true;c.frameText=owned;
    return {handled:true,overflow:false,text:text};
};
McpWindowsAdapter.prototype.input=function(entry,sample) {
    var s=this.screenObject(entry);
    for(var attempt=0;attempt<4;attempt++) {
        var r=Number(s.CurrentRow),cols=Number(s.Columns),raw=this.get(s,r,1,r,cols),c=Number(s.CurrentColumn);
        if(r==Number(s.CurrentRow) && cols==Number(s.Columns)) {
            // Only a complete single-width prefix has a safe byte-for-cell
            // mapping. Never synthesize spaces or slice a wide prompt.
            if(sample && this.backend=="securecrt") {
                sample.row=r;sample.column=c;
                sample.anchor=c>1 && raw.length>=c-1 && /^[\x20-\x7e]+$/.test(raw)?raw.substring(0,c-1):null;
            }
            return {current_line:mcpTrim(raw),cursor_row:r,cursor_column:c,columns:cols};
        }
    }
    mcpFail("unstable_screen: rendering changed during input snapshot; nothing sent");
};
McpWindowsAdapter.prototype.sameInput=function(a,b) { return mcpJson(a)==mcpJson(b); };
// SecureCRT renumbers live Tab objects when a sibling is moved or closed.
// Keep the native reference, never reacquire an attachment by slot or caption.
McpWindowsAdapter.prototype.refreshTab=function(entry,checkEndpoint,count) {
    if(entry.invalid) return false;
    try {
        var index=Number(entry.tab.Index);
        if(!entry.tab.Session.Connected || index<1 || index%1!==0 || index>(count==null?Number(this.host.GetTabCount()):count) ||
           String(entry.tab.Caption)!=entry.caption ||
           (checkEndpoint && mcpJson(this.metadata(entry.tab))!=mcpJson(entry.metadata))) entry.invalid=true;
        if(!entry.invalid) {entry.index=index;entry.lastObserved=mcpNow();}
    } catch(error) { entry.invalid=true; }
    return !entry.invalid;
};
McpWindowsAdapter.prototype.session=function(id,retained) {
    mcpString(id,"session",512);var e=this.sessions[id];
    if(e && !retained) for(var aid in this.attachments) if(mcpOwn(this.attachments,aid)) {
        var held=this.attachments[aid];
        if(held.session==id && held.owner==this.owner && mcpNow()<=held.expires) { retained=true;break; }
    }
    if(!e || e.invalid || (mcpNow()>e.expires && !retained && !this.unresolved[id])) mcpFail("stale_session: list and inspect again");
    if(this.backend=="xshell") {
        try {
            var current=this.metadata();
            if(current.session_name!=e.metadata.session_name || current.tab_text!=e.metadata.tab_text) {
                if(!this.host.Session.SelectTabName(e.metadata.session_name || e.metadata.tab_text)) {
                    e.invalid=true;mcpFail("stale_session: named session closed");
                }
                this.observedApis["xsh.Session.SelectTabName"]=true;
            }
            if(!this.host.Session.Connected || mcpJson(this.metadata())!=mcpJson(e.metadata)) { e.invalid=true;mcpFail("stale_session: endpoint changed"); }
        } catch(selectionError) {
            if(e.invalid) throw selectionError;
            e.invalid=true;mcpFail("stale_session: cannot verify named session");
        }
    } else {
        if(!this.refreshTab(e,true)) mcpFail("stale_session: endpoint changed");
    }
    e.expires=mcpNow()+120000;return e;
};
McpWindowsAdapter.prototype.capabilities=function() {
    var c=["session_leases","screen_tokens","attachments","prepare_and_begin","per_session_capture",
        "interrupt","ack_fresh_view","poll_bulk","file_ipc","restore_prompt","graceful_stop","initial_poll"];
    if(this.captureFiles)c.push("native_log_capture");
    if(this.backend=="securecrt")c.push("checked_begin");
    return c;
};
McpWindowsAdapter.prototype.ping=function() {
    var apis={},apiErrors={},names=this.backend=="xshell"?
        ["xsh.Session.Connected","xsh.Session.SelectTabName","xsh.Session.SessionName","xsh.Session.TabText","xsh.Session.Sleep","xsh.Screen.Get","xsh.Screen.CurrentRow","xsh.Screen.CurrentColumn","xsh.Screen.Rows","xsh.Screen.Columns","xsh.Screen.Synchronous","xsh.Screen.Send","xsh.Screen.WaitForStrings"]:
        ["crt.GetTabCount","crt.GetTab","crt.Sleep","tab.Caption","tab.Index","tab.Session.Connected","tab.Screen.Get2","tab.Screen.CurrentRow","tab.Screen.CurrentColumn","tab.Screen.Rows","tab.Screen.Columns","tab.Screen.ReadString","tab.Screen.MatchIndex","tab.Screen.Synchronous","tab.Screen.IgnoreEscape","tab.Screen.Send"];
    // COM method property reads can invoke the method, even under typeof.
    // Only inspect scalar properties. Methods are confirmed by successful real
    // calls; ping must never wait for input or send anything to the terminal.
    var methods=/\.(GetTabCount|GetTab|Sleep|SelectTabName|Get|Get2|ReadString|Send|WaitForStrings)$/;
    for(var i=0;i<names.length;i++) {
        if(methods.test(names[i])) { apis[names[i]]=this.observedApis[names[i]] || null;continue; }
        try {
            var parts=names[i].split("."),value;
            if(parts[0]=="tab") { if(this.host.GetTabCount()<1) { apis[names[i]]=null;continue; } value=this.host.GetTab(1); }
            else value=this.host;
            for(var j=1;j<parts.length;j++) value=value[parts[j]];
            apis[names[i]]=value!=null;
        } catch(e) { apis[names[i]]=false;apiErrors[names[i]]=mcpError(e); }
    }
    if(this.backend=="xshell") apis["xsh.binding_reference_safe"]=true;
    var result={bridge_version:MCP_WINDOWS_VERSION,host_pid:this.runtime.host_pid || null,active_captures:mcpCount(this.captures),protocol_version:2,script_engine:"JScript",python:null,platform:"Windows",architecture:this.runtime.architecture || "unknown",os_version:this.runtime.os_version || "unknown",adapter_sha256:this.sourceHash,api_capabilities:apis,api_errors:apiErrors,capabilities:this.capabilities(),metrics:this.metrics,unresolved_sessions:[]};
    result.recent_events=this.events;
    result[this.backend+"_version"]=this.runtime.terminal_version || "unknown";
    if(this.backend=="securecrt") result.securecrt_version=String(this.host.Version);
    for(var key in this.unresolved) if(mcpOwn(this.unresolved,key)) result.unresolved_sessions.push(this.unresolved[key]);
    result.unresolved=result.unresolved_sessions.length?result.unresolved_sessions[0]:null;
    return result;
};
McpWindowsAdapter.prototype.retireName=function(name,metadata) {
    for(var k in this.sessions) if(mcpOwn(this.sessions,k)) {
        var e=this.sessions[k];
        if(!e.invalid && e.metadata.session_name==name &&
           (!metadata || mcpJson(metadata)!=mcpJson(e.metadata))) e.invalid=true;
    }
};
McpWindowsAdapter.prototype.list=function() {
    var out=[],errors=[],self=this;
    function add(tab,index) {
        var metadata=self.metadata(tab),id=null,key;
        if(self.backend=="securecrt") {
            var held=liveByIndex[index],old=held && self.sessions[held];
            if(old && old.caption==String(tab.Caption) && mcpJson(old.metadata)==mcpJson(metadata)) id=held;
        }
        else { for(key in self.sessions) if(mcpOwn(self.sessions,key) && !self.sessions[key].invalid && mcpJson(self.sessions[key].metadata)==mcpJson(metadata)) { id=key;break; } }
        if(!id) id=self.unique("session");
        if(!mcpOwn(self.sessions,id) && mcpCount(self.sessions)>=128) mcpFail("session_limit");
        var e={metadata:metadata,expires:mcpNow()+120000,tab:tab,index:index,caption:tab?String(tab.Caption):null};
        if(self.sessions[id]) { e=self.sessions[id];e.expires=mcpNow()+120000; }
        self.sessions[id]=e;
        var value={id:id,session_id:id,connected:true,lease_expires_ms:e.expires,capabilities:self.capabilities()};
        for(var key in metadata) if(mcpOwn(metadata,key)) value[key]=metadata[key];
        if(tab) { value.caption=e.caption;value.index=index;value.unresolved=self.unresolved[id] || null; }
        out.push(value);
    }
    if(this.backend=="securecrt") {
        var liveByIndex={};
        this.stage="read crt.GetTabCount";var count=Number(this.host.GetTabCount());this.observedApis["crt.GetTabCount"]=true;
        for(var sid in this.sessions) if(mcpOwn(this.sessions,sid)) {
            var heldEntry=this.sessions[sid];
            if(!this.refreshTab(heldEntry,true,count)) continue;
            if(mcpOwn(liveByIndex,heldEntry.index)) mcpFail("unstable_screen: tab identities changed during enumeration");
            liveByIndex[heldEntry.index]=sid;
        }
        for(var i=1;i<=count;i++) {
            this.stage="read crt.GetTab("+i+")";var tab=this.host.GetTab(i);this.observedApis["crt.GetTab"]=true;
            this.stage="read tab.Session.Connected (tab "+i+")";
            if(tab.Session.Connected) { this.stage="register tab "+i;add(tab,i); }
        }
    } else if(this.host.Session.Connected) {
        var original=this.metadata(),names=[original.session_name],seen={};
        // Re-check previously observed names even when the original saved
        // profile disappeared from the directory during the current run.
        for(var previous in this.sessions) if(mcpOwn(this.sessions,previous) && !this.sessions[previous].invalid)
            names.push(this.sessions[previous].metadata.session_name);
        if(this.discoverNames) names=names.concat(this.discoverNames());
        try {
            var checked=0;
            for(var n=0;n<names.length && checked<128;n++) {
                var name=names[n];if(!name || seen["$"+name]) continue;seen["$"+name]=true;
                checked++;
                try {
                    if(name!=original.session_name) {
                        var selected=this.host.Session.SelectTabName(name);this.observedApis["xsh.Session.SelectTabName"]=true;
                        if(!selected) { this.retireName(name,null);continue; }
                    }
                    if(!this.host.Session.Connected) {this.retireName(name,null);continue;}
                    var observed=this.metadata();
                    if(observed.session_name!=name) {this.retireName(name,null);continue;}
                    this.retireName(name,observed);
                    add(null,0);
                } catch(e) {
                    this.retireName(name,null);
                    errors.push({name:name,error:"session_select_failed"});
                }
            }
        } finally { if(this.metadata().session_name!=original.session_name) this.host.Session.SelectTabName(original.session_name); }
    }
    return {bridge_instance:this.instance,enumeration:this.backend=="xshell"?"named_files":"tabs",sessions:out,capabilities:this.capabilities(),discovery:{errors:errors}};
};
McpWindowsAdapter.prototype.frame=function(id) {
    var e=this.session(id),s=this.screenObject(e),previous=null,value,text,first,last;
    for(var attempt=0;attempt<4;attempt++) {
        var r=Number(s.CurrentRow),cols=Number(s.Columns);
        first=this.backend=="xshell"?Math.max(0,r-49):1;last=this.backend=="xshell"?r:Number(s.Rows);
        text=this.get(s,first,1,last,cols);if(mcpSize(text)>65536) mcpFail("screen_too_large");
        value=this.input(e);var frame=text+"\x00"+mcpJson(value);
        if(frame==previous) break;
        previous=frame;this.yieldHost(10);this.session(id);
    }
    if(attempt==4) mcpFail("unstable_screen: wait for a stable frame; nothing sent");
    this.session(id);
    value.text=text;value.rows=last-first+1;value.session=id;
    return value;
};
McpWindowsAdapter.prototype.digestFrame=function(view) {
    return mcpSha256(view.text+"\x00"+mcpJson([view.current_line,view.cursor_row,view.cursor_column,view.rows,view.columns]));
};
McpWindowsAdapter.prototype.readScreen=function(id) {
    var value=this.frame(id),e=this.sessions[id],token=this.unique("screen");
    var digest=this.digestFrame(value);
    if(e.proof && (e.proof.expires<=mcpNow() || e.proof.digest!=digest)) e.proof=null;
    value.probe_frame_unchanged=!!(e.proof && e.proof.owner==this.owner);
    for(var tk in this.tokens) if(mcpOwn(this.tokens,tk) && (this.tokens[tk].session==id || mcpNow()>this.tokens[tk].expires)) delete this.tokens[tk];
    this.tokens[token]={session:id,owner:this.owner,digest:digest,expires:mcpNow()+30000};
    value.screen_token=token;
    value.context_warning="Sampled input and configured endpoint cannot authenticate a nested shell.";
    value.token_expires_ms=mcpNow()+30000;value.session_lease_expires_ms=e.expires;value.configured_endpoint=e.metadata;value.unresolved=this.unresolved[id] || null;
    value.active_capture=null;value.restore_prompt_available=false;
    for(var cid in this.captures) if(mcpOwn(this.captures,cid) && this.captures[cid].session==id) value.active_capture={capture_id:cid,completion_marker_observed:!!this.captures[cid].completionObserved};
    for(var aid in this.attachments) if(mcpOwn(this.attachments,aid)) {
        var attached=this.attachments[aid];
        if(attached.session==id && attached.owner==this.owner && attached.lastComplete && !value.unresolved &&
           !value.active_capture && value.columns==attached.context.columns) {
            if(value.current_line=="" && value.cursor_column==1) value.restore_prompt_available=true;
            // frame() has already compared two full frames across a host
            // pump. Reuse that settled boundary only for the completed owner.
            // begin still samples it twice and rejects any intervening input.
            if(this.backend=="securecrt" && attached.awaiting && !attached.completedWithLog &&
               value.current_line==attached.context.current_line && value.cursor_column==attached.context.cursor_column) {
                attached.context={current_line:value.current_line,cursor_row:value.cursor_row,
                    cursor_column:value.cursor_column,columns:value.columns};
                attached.awaiting=false;
            }
        }
    }
    return value;
};
McpWindowsAdapter.prototype.attachment=function(id,write) {
    var a=this.attachments[id];if(!a || mcpNow()>a.expires) mcpFail("stale_attachment");
    if(a.owner!=this.owner) mcpFail("ownership_conflict");if(write && a.mode=="observe") mcpFail("observe attachment does not permit writes");
    this.session(a.session,true);a.expires=mcpNow()+600000;return a;
};
McpWindowsAdapter.prototype.attach=function(p) {
    if(mcpCount(this.attachments)>=128) mcpFail("attachment_limit");
    var e=this.session(p.session),input=this.input(e),mode=p.mode || "shared";
    if(mode!="shared" && mode!="exclusive" && mode!="observe") mcpFail("invalid ownership mode");
    if(mode!="observe") {
        for(var cid in this.captures) if(mcpOwn(this.captures,cid) && this.captures[cid].session==p.session) mcpFail("busy: cannot attach during capture");
        var stable=0,until=mcpNow()+500;
        while(mcpNow()<until && stable<2) {
            this.yieldHost(10);this.session(p.session);var sampled=this.input(e);
            stable=this.sameInput(input,sampled)?stable+1:0;input=sampled;
        }
        if(stable<2) mcpFail("unstable_screen: initial input boundary did not settle; nothing sent");
    }
    this.ownership(p.session);
    if(mode=="exclusive") for(var other in this.attachments) if(mcpOwn(this.attachments,other)) {
        var existing=this.attachments[other];
        if(existing.session==p.session && existing.owner!=this.owner && mcpNow()<existing.expires) mcpFail("ownership_conflict");
    }
    if(p.expected_prompt!=null && input.current_line!=mcpTrim(p.expected_prompt)) mcpFail("prompt_mismatch");
    if(mode!="observe" && p.expected_prompt==null && (!/[#$%]$/.test(input.current_line) || /password|passphrase|--more--/i.test(input.current_line))) mcpFail("input_context_required");
    var id=this.unique("attachment");
    this.attachments[id]={session:p.session,entry:e,context:input,mode:mode,owner:this.owner,expires:mcpNow()+600000,awaiting:false,marker:null};
    return {attachment_id:id,session:p.session,current_line:input.current_line,mode:mode,attachment_expires_ms:this.attachments[id].expires,session_lease_expires_ms:e.expires,configured_endpoint:e.metadata,unresolved:this.unresolved[p.session] || null};
};
McpWindowsAdapter.prototype.ownership=function(sid) {
    for(var id in this.attachments) if(mcpOwn(this.attachments,id)) {
        var a=this.attachments[id];if(a.session==sid && a.owner!=this.owner && a.mode=="exclusive" && mcpNow()<a.expires) mcpFail("ownership_conflict");
    }
};
McpWindowsAdapter.prototype.beforeSend=function() {
    if(this.hostRecord) this.hostRecord();
    this.checkDeadline();
};
McpWindowsAdapter.prototype.checkDeadline=function() {
    if(mcpNow()<this.lastClock) mcpFail("clock_changed: inspect original tab before sending");
    if(this.deadline && mcpNow()>=this.deadline) mcpFail("expired request immediately before native send; nothing sent");
};
McpWindowsAdapter.prototype.probeXshellWait=function(screen) {
    if(typeof this.xshellShortWait!="undefined") return;
    // Probe only inside the owner's capture. Older JScript/OS combinations
    // return immediately for a positive timeout instead of pumping reception.
    // Never infer short-wait support from a version string or a successful call.
    var samples=[],supported=true;
    for(var i=0;i<3;i++) {
        var started=mcpNow(),matched=this.waitXshell(screen,"__MCP_WAIT_PROBE_"+this.instance+"__",50),elapsed=mcpNow()-started;
        samples.push(elapsed);
        if(matched!==0 || elapsed<45 || elapsed>=250) { supported=false;break; }
    }
    this.xshellShortWait=supported;
    this.metrics.xshell_wait_probe={requested_ms:50,samples_ms:samples,short_wait_supported:supported};
};
McpWindowsAdapter.prototype.waitXshell=function(screen,pattern,ms) {
    // JScript Array index dispatch is broken on some older Xshell/Windows
    // combinations. The native SDK reads length and numeric properties from
    // IDispatch; a plain object supplies that contract without a SAFEARRAY.
    var patterns={length:1};patterns["0"]=pattern;
    this.observedApis["xsh.Screen.WaitForStrings"]=true;
    return Number(screen.WaitForStrings(patterns,ms));
};
McpWindowsAdapter.prototype.yieldHost=function(ms) {
    var started=mcpNow(),path="sleep";
    if(this.backend=="xshell" && mcpCount(this.captures)>0) {
        var asynchronous=true;
        for(var key in this.captures) if(mcpOwn(this.captures,key) && !this.captures[key].logFile) asynchronous=false;
        if(asynchronous) {
            this.host.Session.Sleep(Math.max(1,Math.min(20,ms)));path="owned_log_sleep";
            this.observedApis["xsh.Session.Sleep"]=true;
        } else {
        // Synchronous capture requires a native wait to pump incoming output.
        // A never-sent instance-specific sentinel permits a bounded bulk pump;
        // waiting for each newline would turn long output into one RPC per row.
        this.waitXshell(this.host.Screen,"__MCP_HOST_YIELD_"+this.instance+"__",Math.max(1,Math.min(20,ms)));
        path="owned_screen_wait";
        this.observedApis["xsh.Screen.WaitForStrings"]=true;
        }
    } else if(this.backend=="xshell") {
        this.host.Session.Sleep(ms);this.observedApis["xsh.Session.Sleep"]=true;
    } else {
        // Millisecond waits may consume input. Use them only on this capture's
        // explicit raw logger (or its already observed completion), never on an
        // idle/business tab or a synchronous ReadString capture.
        var logged=null;
        for(var key in this.captures) if(mcpOwn(this.captures,key)) {
            var candidate=this.captures[key];
            if(candidate.logFile && (!candidate.logStopped || candidate.logScreenEnd)) { logged=candidate;break; }
        }
        if(logged && this.millisecondWait!==false) try {
            var screen=this.screenObject(logged.entry),sentinel="__MCP_LOG_YIELD_"+this.instance+"__";
            if(typeof this.millisecondWait=="undefined") {
                screen.WaitForString(sentinel,1,false,true);this.millisecondWait=mcpNow()-started<250;
            } else screen.WaitForString(sentinel,Math.max(1,Math.min(20,ms)),false,true);
            this.observedApis["tab.Screen.WaitForString"]=true;this.metrics.native_reads++;
            this.metrics.last_host_yield={requested_ms:ms,elapsed_ms:mcpNow()-started,transport:"owned_log_wait"};return;
        } catch(unsupported) { this.millisecondWait=false; }
        this.host.Sleep(ms);this.observedApis["crt.Sleep"]=true;
    }
    this.metrics.last_host_yield={requested_ms:ms,elapsed_ms:mcpNow()-started,transport:path};
};
McpWindowsAdapter.prototype.pumpPrompt=function(screen,prompt,brief) {
    // WaitForString's fourth argument selects milliseconds on supported SDKs.
    // This is a receive-only pump AFTER owned completion, never a probe send.
    // Legacy engines keep the bounded one-second fallback.
    if(this.millisecondWait!==false) try {
        if(typeof this.millisecondWait=="undefined") {
            var start=mcpNow();
            screen.WaitForString("__MCP_WAIT_UNIT_"+this.instance+"__",1,false,true);
            this.millisecondWait=mcpNow()-start<250;
            this.observedApis["tab.Screen.WaitForString"]=true;this.metrics.native_reads++;return;
        }
        screen.WaitForString(prompt,brief?1:20,false,true);
        this.millisecondWait=true;this.observedApis["tab.Screen.WaitForString"]=true;
        this.metrics.native_reads++;return;
    } catch(error) { this.millisecondWait=false; }
    screen.ReadString(prompt,1);this.observedApis["tab.Screen.ReadString"]=true;this.metrics.native_reads++;
};

McpWindowsAdapter.prototype.context=function(a,sample) {
    var expected=a.context,until=mcpNow()+1500,stable=0;
    if(!a.awaiting) { if(this.sameInput(expected,this.input(a.entry,sample))) return; }
    else while(mcpNow()<until) {
        this.checkDeadline();var current=this.input(a.entry,sample);
        if(current.columns!=expected.columns) break;
        if(current.current_line==expected.current_line && current.cursor_column==expected.cursor_column) {
            stable++;if(stable==2) { a.context=current;a.awaiting=false;return; }
        } else {
            stable=0;var line=current.current_line;
            var owned=a.marker && line.indexOf(a.marker+" ")==0 && /^\d{1,3}$/.test(line.substr(a.marker.length+1)) && Number(line.substr(a.marker.length+1))<=255;
            var pending=line==expected.current_line && current.cursor_column<expected.cursor_column;
            if(line && !owned && !pending) break;
            if(this.backend=="securecrt") {
                // A completed command can leave its prompt in the native
                // pre-display buffer. Sleep does not consume that buffer.
                // Pump only a verified blank/owned transition, never new input.
                var screen=this.screenObject(a.entry);
                this.pumpPrompt(screen,a.promptPrefix || "__MCP_IDLE_PUMP_"+this.instance+"__");
            }
        }
        if(a.completedWithLog && this.backend=="securecrt" && this.millisecondWait!==false)
            this.pumpPrompt(this.screenObject(a.entry),"__MCP_COMPLETED_CONTEXT_"+this.instance+"__");
        else this.yieldHost(10);
    }
    this.metrics.context_rejections++;mcpFail("context_changed: inspect original input boundary; nothing sent");
};
// Checked dispatch is a separate wire method: an old bridge must never ignore
// an optional guard and proceed with a less constrained prepare_and_begin.
McpWindowsAdapter.prototype.checkedBegin=function(p) {
    if(this.backend!="securecrt" || !p.guard || !p.completion_marker || p.prefer_native_log) mcpFail("unsupported_capability");
    var a=this.attachment(p.attachment_id,true),proof,probe=typeof p.guard.screen_token=="string";
    if(probe) {
        proof=this.tokens[p.guard.screen_token];
        if(!proof || proof.owner!=this.owner || proof.session!=a.session) mcpFail("stale_screen");
        delete this.tokens[p.guard.screen_token];
    } else {
        proof=a.entry.proof;
        if(!proof || proof.id!=p.guard.verification_id || proof.owner!=this.owner || proof.aid!=p.attachment_id)
            mcpFail("target_unverified: current attachment has no matching identity check");
        a.entry.proof=null;
    }
    return this.begin(p,{probe:probe,digest:proof.digest,expires:proof.expires});
};
McpWindowsAdapter.prototype.requireSelected=function(entry) {
    if(this.backend=="xshell" && (!entry || entry.invalid || !this.host.Session.Connected ||
        mcpJson(this.metadata())!=mcpJson(entry.metadata))) mcpFail("target_changed: explicitly select and inspect the original Xshell tab");
};
McpWindowsAdapter.prototype.begin=function(p,check) {
    var bound=this.attachments[p.attachment_id];
    if(bound) this.requireSelected(bound.entry);
    var a=this.attachment(p.attachment_id,true),sid=a.session,e=a.entry,s=this.screenObject(e);
    if(p.session && p.session!=sid) mcpFail("attachment_mismatch");this.ownership(sid);
    if(this.unresolved[sid]) mcpFail("unresolved: inspect and acknowledge idle first");
    if(mcpCount(this.captures)>=16) mcpFail("capture_limit");
    for(var key in this.captures) if(mcpOwn(this.captures,key) && this.captures[key].session==sid) mcpFail("busy");
    if(mcpOwn(this.captures,p.capture_id)) mcpFail("capture_id conflict");
    mcpString(p.capture_id,"capture_id",128);mcpString(p.text,"text",65536);
    if(p.capture_id=="__proto__" || p.capture_id=="constructor" || p.capture_id=="prototype") mcpFail("invalid capture_id");
    if(p.completion_marker!=null) mcpString(p.completion_marker,"completion_marker",256);
    if(/[\u0000-\u001f\u007f]/.test(p.text)) mcpFail("control characters not accepted");
    if(typeof p.runtime_ms!="number" || p.runtime_ms<1000 || p.runtime_ms>3600000 || p.runtime_ms%1) mcpFail("invalid runtime_ms");
    if(p.expected_prompt!=null && this.input(e).current_line!=mcpTrim(p.expected_prompt)) mcpFail("prompt_mismatch");
    var sample={};this.context(a,sample);
    if(this.backend=="securecrt" && a.completedWithLog && p.prefer_native_log!==true) {
        // Raw logging does not drain the SDK's separate synchronous queue.
        // Before switching back, consume only this owner's completed transition
        // and validate the idle boundary again; no new command is sent here.
        this.pumpPrompt(s,a.marker+" ");this.pumpPrompt(s,a.context.current_line);
        a.awaiting=true;this.context(a,sample);a.completedWithLog=false;
        this.record("native_log_receive_transition",a.lastComplete,"verified before send");
    }
    this.checkDeadline();
    if(check) {
        var frame=this.frame(sid);
        if(check.expires<=mcpNow() || this.digestFrame(frame)!=check.digest) mcpFail("stale_screen: checked frame changed or expired");
        if(frame.current_line!=a.context.current_line || frame.cursor_column!=a.context.cursor_column ||
            !/[#$%]$/.test(frame.current_line) || /password|passphrase|--more--|verification code|otp:|\u5bc6\u7801/i.test(frame.current_line)) mcpFail("input_context_required");
    }
    var c={id:p.capture_id,session:sid,owner:this.owner,entry:e,aid:p.attachment_id,until:mcpNow()+p.runtime_ms,heartbeat:mcpNow(),oldSync:s.Synchronous,oldIgnore:null,marker:p.completion_marker || null,pending:"",row:Number(s.CurrentRow),column:Number(s.CurrentColumn),partial:""};
    c.anchorRow=c.row;c.anchorColumn=c.column;
    c.anchor=sample.row==c.row && sample.column==c.column && sample.anchor!=null?
        sample.anchor:this.get(s,c.row,1,c.row,Math.max(1,c.column-1));
    c.probe=!!(check && check.probe);
    this.captures[c.id]=c;
    this.record("begin",c.id);
    try {
        if(this.backend=="securecrt") { c.oldIgnore=s.IgnoreEscape;s.IgnoreEscape=false; }
        var logged=p.prefer_native_log===true && c.marker && this.startNativeLog(c);
        s.Synchronous=logged?false:true;
        // Persist the active capture under the owner fence *before* the final
        // native sample. Slow disk writes must not extend the sample/send gap.
        this.beforeSend();
        this.requireSelected(e);
        this.session(sid);
        if(!this.sameInput(a.context,this.input(e))) mcpFail("context_changed: input moved before send");
        if(check && (check.expires<=mcpNow() || this.digestFrame(this.frame(sid))!=check.digest)) mcpFail("stale_screen");
        this.checkDeadline();
        this.requireSelected(e);
        e.proof=null;
        for(var tk in this.tokens) if(mcpOwn(this.tokens,tk) && this.tokens[tk].session==sid) delete this.tokens[tk];
        this.sent=true;s.Send(p.text+"\r");this.observedApis[this.backend=="xshell"?"xsh.Screen.Send":"tab.Screen.Send"]=true;
    } catch(err) { this.end({capture_id:c.id,confirmed_complete:false},!this.sent);throw err; }
    var result={capture_id:c.id,sent:true,checked:!!check};
    // Only a negotiated, waiting POSIX caller can combine the first read
    // with dispatch. Never release here: Rust still has to validate both
    // markers and explicitly end this capture. Preserve positive send evidence
    // even if the first native read fails.
    // Xshell must already have passed a timed native wait probe on an
    // earlier capture. Never add a cold probe or a one-second wait here.
    if(p.initial_poll===true && (this.backend=="securecrt" || this.xshellShortWait===true) && c.marker && !c.logFile &&
       this.deadline-mcpNow()>=1250 && c.until-mcpNow()>=1250) {
        try { result.initial_poll=this.poll({capture_id:c.id,max_reads:128}); }
        catch(pollError) { result.initial_poll_error=true; }
    }
    return result;
};
McpWindowsAdapter.prototype.startNativeLog=function(c) {
    if(!this.captureFiles) return false;
    var session=this.backend=="xshell"?this.host.Session:c.entry.tab.Session,field=this.backend=="xshell"?"LogFilePath":"LogFileName",oldName,path;
    // A caller must explicitly opt in: raw logs include command echo on disk.
    // Never open/read/stop a user-owned log or persist session configuration.
    try { if(session.Logging || typeof session.Logging=="undefined" || (this.backend=="xshell" && !session.IsUtf8())) return false;oldName=String(session[field]); }
    catch(unsupported) { return false; }
    path=this.captureFiles.create(c.id);
    c.logFile=path;c.oldLogName=oldName;
    try {
        session[field]=path;c.logAttempted=true;
        if(this.backend=="xshell") session.StartLog();else session.Log(true,false,true);
        if(!session.Logging || !this.sameLogPath(String(session[field]),path)) mcpFail("native log did not start");
        c.logOwned=true;this.observedApis[this.backend=="xshell"?"xsh.Session.StartLog":"tab.Session.Log"]=true;return true;
    } catch(error) {
        // A pre-send failure may fall back only after full rollback succeeds.
        if(!this.sameLogPath(String(session[field]),path) && (this.backend!="xshell" || session.Logging || String(session[field])!=oldName)) mcpFail("native_log_ownership_changed: nothing sent");
        if(session.Logging) { if(this.backend=="xshell") session.StopLog();else session.Log(false); }
        session[field]=oldName;this.captureFiles.remove(path);c.logFile=null;
        this.record("native_log_fallback",c.id,"SDK logging unavailable; nothing replayed");return false;
    }
};
McpWindowsAdapter.prototype.sameLogPath=function(actual,expected) {
    // Xshell's JScript getter escapes backslashes; accept only the two exact
    // representations of this job's local path, never an operator's new log.
    return actual==expected || (this.backend=="xshell" && actual==expected.replace(/\\/g,"\\\\"));
};
McpWindowsAdapter.prototype.stopNativeLog=function(c) {
    if(!c.logFile || c.logStopped) return;
    var session=this.backend=="xshell"?this.host.Session:c.entry.tab.Session,field=this.backend=="xshell"?"LogFilePath":"LogFileName";
    if(!this.sameLogPath(String(session[field]),c.logFile)) mcpFail("native_log_ownership_changed: preserve operator logging");
    if(session.Logging) { if(this.backend=="xshell") session.StopLog();else session.Log(false); }
    c.logStopped=true;session[field]=c.oldLogName;
};
McpWindowsAdapter.prototype.pollNativeLog=function(c) {
    var s=this.screenObject(c.entry),overflow=this.captureFiles.size(c.logFile)>16777216;
    if(!c.logStopped) {
        // Async display and native logging receive the same session's bytes.
        // Screen evidence only closes/flushed the logger; Rust still requires
        // the exact owned BEGIN/END lines from the raw file for completion.
        this.yieldHost(1);
        var row=Number(s.CurrentRow),recent=this.get(s,Math.max(1,row-3),1,row,Number(s.Columns)),lines=recent.split(/\r?\n/);
        for(var i=0;i<lines.length;i++) {
            var line=mcpTrim(lines[i]);
            if(line.indexOf(c.marker+" ")==0 && /^\d{1,3}$/.test(line.substr(c.marker.length+1)) && Number(line.substr(c.marker.length+1))<=255) c.logScreenEnd=true;
        }
        if(c.logScreenEnd || overflow) this.stopNativeLog(c);
    }
    return {text:"",capture_log_file:c.logFile,capture_transport:this.backend=="xshell"?"native_session_log":"native_raw_log",native_log_stopped:!!c.logStopped,
        overflow:overflow,expired:mcpNow()>=c.until,capture_may_be_incomplete:!!overflow};
};
McpWindowsAdapter.prototype.beginScreen=function(p) {
    var token=this.tokens[p.screen_token];delete this.tokens[p.screen_token];
    var view=this.readScreen(p.session),digest=this.digestFrame(view);
    if(!token || token.owner!=this.owner || token.session!=p.session || token.digest!=digest || token.expires<mcpNow() || view.current_line!=mcpTrim(p.expected_prompt)) mcpFail("stale_screen: inspect again; nothing sent");
    var a=this.attach({session:p.session,mode:"shared",expected_prompt:p.expected_prompt});
    p.attachment_id=a.attachment_id;
    try { var result=this.begin(p);this.captures[p.capture_id].temporaryAttachment=true;return result; }
    catch(error) { delete this.attachments[a.attachment_id];throw error; }
};
McpWindowsAdapter.prototype.poll=function(p) {
    var c=this.captures[p.capture_id];
    if(!c) {
        this.record("poll_missing",p.capture_id);
        for(var k in this.unresolved) if(mcpOwn(this.unresolved,k) && this.unresolved[k].capture_id==p.capture_id) return {text:"",expired:true,overflow:false,capture_may_be_incomplete:true};
        mcpFail("capture_mismatch");
    }
    if(c.owner!=this.owner) mcpFail("ownership_conflict");this.session(c.session,true);c.heartbeat=mcpNow();
    var attached=this.attachments[c.aid];if(attached) attached.expires=mcpNow()+600000;
    if(c.logFile) return this.pollNativeLog(c);
    var readsBefore=this.metrics.native_reads;
    var s=this.screenObject(c.entry),text="",overflow=false,started=mcpNow(),limit=Math.min(256,Math.max(1,p.max_reads || 128)),i;
    if(this.backend=="securecrt") {
        // ReadString returns EMPTY on timeout even after consuming input.
        // Waiting for the final marker loses the BEGIN/body of delayed commands.
        // Drain complete lines in one bounded RPC and disclose unmatched tails.
        if(!c.pending && !c.markerLineDone) {
            var patterns=p.wait_for?[p.wait_for,"\n"]:["\n"],parts=[],bytes=0;
            for(i=0;i<limit;i++) {
                var line=String(p.wait_for?s.ReadString(p.wait_for,"\n",1):s.ReadString("\n",1));
                // With a single delimiter, a non-empty result has matched it:
                // SecureCRT returns an empty string on timeout. Avoid a second
                // native dispatch per ordinary line. Verify empty/ambiguous
                // reads and all candidate completion lines via MatchIndex.
                var markerLine=c.marker && line.indexOf(c.marker+" ")==0;
                var match=(!p.wait_for && line.length && !markerLine)?1:Number(s.MatchIndex);
                this.metrics.native_reads++;this.observedApis["tab.Screen.ReadString"]=true;
                if(match>0 && match<=patterns.length) line+=patterns[match-1];
                else c.incomplete=true;
                // Encoding the growing prefix on every read made this quadratic.
                parts.push(line);bytes+=mcpSize(line);
                if(markerLine && match>0) {
                    var status=line.substr(c.marker.length+1).replace(/\r?\n$/,"");
                    c.markerLineDone=/^\d{1,3}$/.test(status) && Number(status)<=255;
                }
                if(bytes>65536 || !match || c.markerLineDone || (p.wait_for && match==1) || mcpNow()-started>=75) break;
            }
            c.pending=parts.join("");c.pendingBytes=bytes;
        }
    } else {
        this.probeXshellWait(s);
        if(!c.pending && c.marker && !c.markerPumpDone) {
            // Keep the conservative burst wait when the native unit probe
            // fails; short waits otherwise require stable completed-row frames.
            var pumped=this.waitXshell(s,"\n"+c.marker+" ",Math.max(1,Math.min(this.xshellShortWait?50:1000,c.until-mcpNow())));
            this.observedApis["xsh.Screen.WaitForStrings"]=true;
            if(pumped>0) c.markerPumpDone=true;
        }
        if(!c.pending) for(i=0;i<limit;i++) {
            var row=Number(s.CurrentRow),anchor=this.get(s,c.anchorRow,1,c.anchorRow,Math.max(1,c.anchorColumn-1));
            if(c.frameMode || row<=c.row || anchor!=c.anchor) {
                var recovered=this.rollingFrame(c,s,row);
                if(recovered.handled) { text+=recovered.text;overflow=!!recovered.overflow;break; }
            }
            if(anchor!=c.anchor || row<c.row) { overflow=true;break; }
            var remaining=16777216-mcpSize(text),width=Math.max(1,Number(s.Columns))*4+2;
            if(remaining<width) break;
            var last=Math.min(row-1,c.row+Math.max(1,Math.floor(remaining/width))-1);
            if(last>=c.row) {
                if(c.marker) {
                    // One completed range avoids seams between native calls.
                    var block=(this.xshellShortWait?this.completedRows:this.get).call(this,s,c.row,1,last,Number(s.Columns));
                    // Read full-width rows and remove only the saved prefix.
                    if(c.column>1) {
                        if(c.row!=c.anchorRow || block.indexOf(c.anchor)!=0) { overflow=true;break; }
                        block=block.substr(c.anchor.length);
                    }
                    // Native multi-row Get already appends CRLF to its last
                    // row; single-row Get does not. Preserve real blank rows.
                    text+=block+(/\n$/.test(block)?"":"\n");
                    if(this.get(s,c.anchorRow,1,c.anchorRow,Math.max(1,c.anchorColumn-1))!=c.anchor) { overflow=true;break; }
                    c.row=last+1;c.column=1;
                } else {
                var first=(this.xshellShortWait?this.completedRows:this.get).call(this,s,c.row,c.column,c.row,Number(s.Columns));
                if(first.indexOf(c.partial)!=0) { overflow=true;break; }
                else {
                    text+=first.substr(c.partial.length)+"\n";c.partial="";
                    if(last>c.row) {
                        var rest=(this.xshellShortWait?this.completedRows:this.get).call(this,s,c.row+1,1,last,Number(s.Columns));
                        text+=rest+(/\n$/.test(rest)?"":"\n");
                    }
                    if(this.get(s,c.anchorRow,1,c.anchorRow,Math.max(1,c.anchorColumn-1))!=c.anchor) { overflow=true;break; }
                    c.row=last+1;c.column=1;
                }
                }
            }
            if(!c.marker && c.row==row && !overflow) {
                var partial=this.get(s,row,c.column,row,Number(s.Columns));
                if(partial.indexOf(c.partial)!=0) overflow=true;else { text+=partial.substr(c.partial.length);c.partial=partial; }
            }
            if(overflow || mcpSize(text)>16777216 || (c.marker && text.indexOf("\n"+c.marker+" ")>=0) || (!c.marker && text) || mcpNow()>=c.until || mcpNow()-started>=75) break;
            if(last>=row-1) {
                this.yieldHost(20);this.session(c.session);s=this.screenObject(c.entry);
            }
        }
        if(!c.pending) { c.pending=text;c.pendingBytes=mcpSize(text); }
    }
    // Keep a cursor into a large native block. Re-encoding/slicing its whole
    // remainder on every reply makes a single very long line quadratic.
    var offset=c.pendingOffset || 0,end=Math.min(c.pending.length,offset+16384);
    if(end<c.pending.length && /[\ud800-\udbff]/.test(c.pending.charAt(end-1))) end--;
    text=c.pending.substring(offset,end);
    c.pendingBytes=(c.pendingBytes || 0)-mcpSize(text);c.pendingOffset=end;
    if(c.pendingBytes>16777216) overflow=true;
    if(overflow || end>=c.pending.length) { c.pending="";c.pendingOffset=0;c.pendingBytes=0; }
    this.record("poll",c.id,{elapsed_ms:mcpNow()-started,characters:text.length,pending_characters:c.pending.length-c.pendingOffset});
    if(c.marker) {
        var evidence=(c.evidenceTail || "")+text,lines=evidence.split("\n");
        for(var li=0;li<lines.length-1;li++) {
            var candidate=lines[li].replace(/\r$/,"");
            if(candidate.indexOf(c.marker+" ")==0 && /^\d{1,3}$/.test(candidate.substr(c.marker.length+1)) && Number(candidate.substr(c.marker.length+1))<=255) c.completionObserved=true;
        }
        c.evidenceTail=lines[lines.length-1].slice(-(c.marker.length+16));
    }
    if(text) c.delivered=true;
    return {text:text,native_reads:this.metrics.native_reads-readsBefore,capture_transport:this.backend=="securecrt"?"native_read_string":"screen",overflow:overflow,expired:mcpNow()>=c.until,current_line:p.wait_for?this.input(c.entry).current_line:null,pending_bytes:c.pendingBytes,capture_may_be_incomplete:!!(overflow || c.incomplete)};
};
McpWindowsAdapter.prototype.end=function(p,abortedBeforeSend) {
    var c=this.captures[p.capture_id];if(!c) {
        for(var sid in this.unresolved) if(mcpOwn(this.unresolved,sid) && this.unresolved[sid].capture_id==p.capture_id && this.unresolved[sid].owner==this.owner) return {released:true,unresolved:true,restore_errors:[]};
        mcpFail("capture_mismatch");
    }
    if(typeof p.confirmed_complete!="boolean") mcpFail("invalid confirmed_complete");delete this.captures[p.capture_id];
    this.record("end",c.id,p.confirmed_complete?"confirmed":"uncertain");
    var errors=[],s=null;
    if(c.pumpFailed) errors.push("native_prompt_pump_failed");
    try {
        if(c.logFile) {
            this.stopNativeLog(c);
            if(p.confirmed_complete) c.completionObserved=this.captureFiles.hasMarker(c.logFile,c.marker);
        }
        this.session(c.session);s=this.screenObject(c.entry);
        // Even a previously asynchronous screen can leave a queued prompt.
        // Always finish the owned transition before releasing the attachment.
        if(this.backend=="securecrt" && !c.logFile && p.confirmed_complete && c.marker && !c.pumped && !c.pumpFailed) {
            // Finish the owned pre-display transition before releasing the
            // attachment; a newly opened attachment cannot safely pump it.
            var line=this.input(c.entry).current_line;
            if(!line || line.indexOf(c.marker+" ")==0) {
                this.pumpPrompt(s,c.anchor || "__MCP_IDLE_PUMP_"+this.instance+"__",true);
            }
        }
    } catch(e) { errors.push("native_state_restore_failed"); }
    try { if(!s) s=this.screenObject(c.entry);s.Synchronous=c.oldSync;if(this.backend=="securecrt") s.IgnoreEscape=c.oldIgnore; }
    catch(restore) { errors.push("native_screen_restore_failed"); }
    if(c.logFile && p.capture_log_reader!==true && !errors.length) try { this.captureFiles.remove(c.logFile); } catch(cleanup) { errors.push("native_log_cleanup_failed"); }
    if((!p.confirmed_complete && !abortedBeforeSend) || errors.length) this.unresolved[c.session]={session:c.session,capture_id:c.id,owner:c.owner,deadline_expired:mcpNow()>=c.until};
    var a=this.attachments[c.aid];if(a) {
        a.awaiting=!!(p.confirmed_complete && c.marker && !errors.length);a.marker=c.marker;
        a.lastComplete=p.confirmed_complete && c.completionObserved && !errors.length?c.id:null;
        a.completedWithLog=!!(c.logFile && a.lastComplete);
    }
    var ready=false;
    if(c.probe && a && a.lastComplete && c.owner==this.owner) {
        try {
            this.context(a);
            var view=this.frame(c.session);
            if(view.current_line==a.context.current_line && view.cursor_column==a.context.cursor_column) {
                c.entry.proof={id:c.id,owner:c.owner,aid:c.aid,digest:this.digestFrame(view),expires:mcpNow()+30000};
                ready=true;
            }
        } catch(notReady) { c.entry.proof=null; }
    }
    if(c.temporaryAttachment) delete this.attachments[c.aid];
    return {released:true,verification_ready:ready,unresolved:!!this.unresolved[c.session],restore_errors:errors,capture_log_file:c.logFile || null,native_log_stopped:!!c.logStopped};
};
// Overlap the receive-only prompt pump with the caller processing a delivered
// short frame. This cannot release, restore or acknowledge anything. It only
// applies to an entire owned BEGIN..END already observed on the native thread.
// A lost response still leaves the active capture under the normal watchdog.
McpWindowsAdapter.prototype.pumpDeliveredFrame=function(result) {
    var poll=result && result.initial_poll,c=result && this.captures[result.capture_id];
    if(!poll || !c || this.backend!="securecrt" || c.logFile || c.owner!=this.owner ||
       !c.completionObserved || !c.markerLineDone || c.probe || c.pumped || c.pumpFailed ||
       poll.capture_may_be_incomplete || poll.overflow || poll.expired || c.pending || mcpNow()>=c.until) return;
    var nonce=/^MCP_END_([a-f0-9]{32})$/.exec(c.marker || "");
    if(!nonce) return;
    var lines=poll.text.split("\n"),start="MCP_BEGIN_"+nonce[1],begin=false;
    for(var i=0;i<lines.length-1;i++) {
        var line=lines[i].replace(/\r$/,"");
        if(line==start) begin=true;
        if(line.indexOf(c.marker+" ")==0 && !begin) return;
    }
    if(!begin || lines[lines.length-1]!="" || lines[lines.length-2].indexOf(c.marker+" ")!==0) return;
    try {
        this.session(c.session,true);
        var current=this.input(c.entry).current_line;
        if(!current || current.indexOf(c.marker+" ")==0) {
            this.pumpPrompt(this.screenObject(c.entry),c.anchor || "__MCP_IDLE_PUMP_"+this.instance+"__",true);
            c.pumped=true;
        }
    } catch(error) { c.pumpFailed=true; }
};
McpWindowsAdapter.prototype.ack=function(p) {
    for(var k in this.captures) if(mcpOwn(this.captures,k) && this.captures[k].session==p.session) mcpFail("busy");
    this.ownership(p.session);var token=this.tokens[p.screen_token];delete this.tokens[p.screen_token];
    var view=this.readScreen(p.session),digest=this.digestFrame(view);
    if(!token || token.owner!=this.owner || token.session!=p.session || mcpNow()>token.expires || token.digest!=digest) mcpFail("stale_screen");
    if(view.current_line!=mcpTrim(p.expected_prompt)) mcpFail("prompt_mismatch");
    this.sessions[p.session].proof=null;
    delete this.unresolved[p.session];
    for(k in this.attachments) if(mcpOwn(this.attachments,k)) {
        var a=this.attachments[k];if(a.owner==this.owner && a.session==p.session) { a.context=this.input(a.entry);a.awaiting=false;a.marker=null; }
    }
    view.unresolved=null;return {idle_acknowledged:true,remote_termination_confirmed:false,screen:view};
};
McpWindowsAdapter.prototype.restorePrompt=function(p) {
    // Explicit recovery sends exactly ONE Enter, never a command or interrupt.
    // Completion evidence alone cannot prove nobody has typed since then; the
    // operator must inspect a fresh frame and explicitly confirm idle.
    if(p.confirmed_idle!==true) mcpFail("idle confirmation required; nothing sent");
    var bound=this.attachments[p.attachment_id];
    if(bound) this.requireSelected(bound.entry);
    var a=this.attachment(p.attachment_id,true),sid=a.session;
    this.ownership(sid);
    if(this.unresolved[sid] || !a.lastComplete) mcpFail("unresolved: owned completion required; nothing sent");
    for(var id in this.captures) if(mcpOwn(this.captures,id) && this.captures[id].session==sid) mcpFail("busy");
    if(mcpTrim(p.expected_prompt)!=a.context.current_line) mcpFail("prompt_mismatch");
    var token=this.tokens[p.screen_token];delete this.tokens[p.screen_token];
    var view=this.readScreen(sid),digest=this.digestFrame(view);
    if(!token || token.owner!=this.owner || token.session!=sid || mcpNow()>token.expires || token.digest!=digest) mcpFail("stale_screen");
    if(view.columns!=a.context.columns) mcpFail("context_changed: resize requires inspection; nothing sent");
    if(view.current_line==a.context.current_line && view.cursor_column==a.context.cursor_column) {
        a.context=this.input(a.entry);a.awaiting=false;
        return {prompt_restored:true,recovery_sent:false,remote_termination_confirmed:false};
    }
    if(view.current_line!="" || view.cursor_column!=1) mcpFail("context_changed: recovery requires an inspected blank input line; nothing sent");
    var capture=a.lastComplete;a.lastComplete=null;a.entry.proof=null;
    // Retain an interlock before the irreversible send. Any failure requires
    // fresh explicit acknowledgement; repeating recovery cannot send again.
    this.unresolved[sid]={session:sid,capture_id:capture,owner:this.owner,recovery_pending:true};
    this.record("restore_prompt",capture,"one Enter explicitly authorized");
    this.beforeSend();this.requireSelected(a.entry);
    if(this.digestFrame(this.frame(sid))!=digest) mcpFail("stale_screen");
    this.checkDeadline();this.requireSelected(a.entry);this.sent=true;
    this.screenObject(a.entry).Send("\r");a.awaiting=true;
    this.context(a);delete this.unresolved[sid];
    return {prompt_restored:true,recovery_sent:true,remote_termination_confirmed:false};
};
McpWindowsAdapter.prototype.maintain=function() {
    var now=mcpNow(),k,c;
    if(now<this.lastClock) {
        this.tokens={};this.attachments={};
        for(k in this.sessions) if(mcpOwn(this.sessions,k)) { this.sessions[k].proof=null;this.sessions[k].expires=now-1; }
        for(k in this.captures) if(mcpOwn(this.captures,k)) this.captures[k].until=now;
        for(k in this.sessions) if(mcpOwn(this.sessions,k)) this.sessions[k].lastObserved=0;
    }
    this.lastClock=now;
    // Observed disconnects permanently invalidate a generation. Reconnecting
    // the same saved profile must never revive an old attachment or token.
    // A fresh foreground validation already observed the connection. Keep
    // the same 200ms idle budget per tab without a second full-host sweep.
    var count=null;
    for(k in this.sessions) if(mcpOwn(this.sessions,k) && !this.sessions[k].invalid) {
        var entry=this.sessions[k];
        if(entry.lastObserved && now>=entry.lastObserved && now-entry.lastObserved<200) continue;
        try {
            if(this.backend=="securecrt") {
                if(count==null) count=Number(this.host.GetTabCount());
                this.refreshTab(entry,false,count);
            } else {
                if(String(this.host.Session.SessionName)==entry.metadata.session_name && !this.host.Session.Connected) entry.invalid=true;
                entry.lastObserved=now;
            }
        } catch(disconnected) { entry.invalid=true; }
    }
    for(k in this.captures) if(mcpOwn(this.captures,k)) { c=this.captures[k];if(now>=c.until || now-c.heartbeat>10000) { this.record("watchdog",k);this.end({capture_id:k,confirmed_complete:false}); } }
    for(k in this.tokens) if(mcpOwn(this.tokens,k) && now>this.tokens[k].expires) delete this.tokens[k];
    for(k in this.attachments) if(mcpOwn(this.attachments,k) && now>this.attachments[k].expires) delete this.attachments[k];
    for(k in this.sessions) if(mcpOwn(this.sessions,k) && (this.sessions[k].invalid || now>this.sessions[k].expires) && !this.unresolved[k]) {
        var protectedSession=false;
        for(var cid in this.captures) if(mcpOwn(this.captures,cid) && this.captures[cid].session==k) protectedSession=true;
        if(protectedSession) continue;
        for(var aid in this.attachments) if(mcpOwn(this.attachments,aid) && this.attachments[aid].session==k) {
            if(this.sessions[k].invalid) delete this.attachments[aid];
            else protectedSession=true;
        }
        if(!protectedSession) delete this.sessions[k];
    }
};
McpWindowsAdapter.prototype.dispatch=function(method,p) {
    this.maintain();var a,e,c;
    if(method=="ping") return this.ping();
    if(method=="stop_host") {
        if(p.confirmed_idle!==true) mcpFail("idle confirmation required; bridge remains running");
        if(p.bridge_instance!=this.instance || p.adapter_sha256!=this.sourceHash) mcpFail("stale_session: native generation or source changed; bridge remains running");
        if(mcpCount(this.captures)>0 || mcpCount(this.unresolved)>0) mcpFail("busy: capture or unresolved command exists; bridge remains running");
        this.beforeSend(); // Revalidate the native generation without sending input.
        this.stopRequested=true;
        return {stopped:true,sent:false,ssh_connections_preserved:true};
    }
    if(method=="list_sessions") return this.list();
    if(method=="read_screen") return this.readScreen(p.session);
    if(method=="attach") return this.attach(p);
    if(method=="detach") { this.attachment(p.attachment_id,false);delete this.attachments[p.attachment_id];return {detached:true,sent:false,remote_termination_confirmed:false}; }
    if(method=="heartbeat") {
        a=this.attachment(p.attachment_id,false);
        var unchanged=this.sameInput(this.input(a.entry),a.context);
        if(!unchanged && a.entry.proof && a.entry.proof.aid==p.attachment_id) a.entry.proof=null;
        return {attachment_id:p.attachment_id,session:a.session,context_unchanged:unchanged,
            attachment_expires_ms:a.expires,session_lease_expires_ms:this.sessions[a.session].expires,
            unresolved:this.unresolved[a.session] || null};
    }
    if(method=="checked_begin") return this.checkedBegin(p);
    if(method=="prepare_and_begin") return this.begin(p);
    if(method=="begin") return this.beginScreen(p);
    if(method=="poll" || method=="poll_bulk") return this.poll(p);
    if(method=="end") { c=this.captures[p.capture_id];if(c && c.owner!=this.owner) mcpFail("ownership_conflict");return this.end(p); }
    if(method=="acknowledge_idle") return this.ack(p);
    if(method=="restore_prompt") return this.restorePrompt(p);
    if(method=="focus_session") { e=this.session(p.session);if(this.backend=="securecrt") e.tab.Activate();return {focused:true}; }
    if(method=="interrupt") {
        c=this.captures[p.capture_id] || this.unresolved[p.session];
        if(!c || c.session!=p.session || (c.id || c.capture_id)!=p.capture_id || c.owner!=this.owner) mcpFail("capture_mismatch");
        this.requireSelected(this.sessions[p.session]);
        e=this.session(p.session);this.ownership(p.session);this.beforeSend();this.requireSelected(e);
        this.sent=true;this.screenObject(e).Send("\x03");
        if(this.captures[p.capture_id]) this.end({capture_id:p.capture_id,confirmed_complete:false});
        return {interrupt_sent:true,remote_termination_confirmed:false};
    }
    mcpFail("unsupported native method");
};
McpWindowsAdapter.prototype.request=function(request,token) {
    this.sent=false;var result={id:request.id,protocol_version:2,bridge_instance:this.instance,ok:false,sent:false};
    try {
        if(request.protocol_version!=2 || typeof request.token!="string") mcpFail("authentication failed");
        var mismatch=request.token.length^token.length;for(var i=0;i<Math.max(request.token.length,token.length);i++) mismatch|=(request.token.charCodeAt(i)||0)^(token.charCodeAt(i)||0);
        if(mismatch) mcpFail("authentication failed");
        mcpString(request.id,"id",128);mcpString(request.client_id,"client_id",128);
        if(typeof request.deadline_ms!="number" || !isFinite(request.deadline_ms) || request.deadline_ms<=mcpNow() || request.deadline_ms-mcpNow()>60000) mcpFail("expired_request");
        mcpString(request.method,"method",64);
        if(request.params!=null && (typeof request.params!="object" || request.params instanceof Array)) mcpFail("invalid params");
        this.owner=request.client_id;this.deadline=request.deadline_ms;this.metrics.requests++;
        result.result=this.dispatch(request.method,request.params || {});result.ok=true;
    } catch(e) { result.error=mcpError(e).substr(0,1024);result.error_code=result.error.split(":")[0]; }
    finally { this.lastClock=Math.max(this.lastClock,mcpNow());this.deadline=0;result.sent=this.sent?(result.ok?true:null):false; }
    return result;
};

function mcpReadUtf8(path) {
    var stream=new ActiveXObject("ADODB.Stream");stream.Type=2;stream.Charset="utf-8";stream.Open();
    try { stream.LoadFromFile(path);return stream.ReadText(); } finally { stream.Close(); }
}
function mcpPlainFile(fso,path) {
    if(fso.FileExists(path) && (Number(fso.GetFile(path).Attributes)&1024)) mcpFail("unsafe_path: linked IPC file");
}
// The owner record is produced by mcpJson, which escapes every non-ASCII
// character. Keep this bounded read separate from UTF-8 request decoding.
function mcpReadOwner(fso,path) {
    var file=fso.OpenTextFile(path,1,false,0),data;
    try { data=file.Read(8193); } finally { file.Close(); }
    if(data.length>8192 || /[^\x00-\x7f]/.test(data)) mcpFail("invalid native ownership record");
    return mcpParse(data);
}
function mcpWriteJson(fso,path,value,exclusive) {
    // Never truncate an existing or linked staging path. Successful move
    // publishes only our own exclusive file in the same private directory.
    var tmp=path+"."+mcpNow()+"-"+Math.floor(Math.random()*1000000)+".tmp",handle=fso.CreateTextFile(tmp,false,false);
    try { handle.Write(mcpJson(value)); } finally { handle.Close(); }
    // The previous heartbeat can remain visible while a concurrent reader holds it.
    try { if(!exclusive && fso.FileExists(path)) fso.DeleteFile(path,true);fso.MoveFile(tmp,path);return true; }
    catch(e) { if(fso.FileExists(tmp)) fso.DeleteFile(tmp,true);return false; }
}
// Result consumers remove response files concurrently with native enumeration.
// A disappearing unrelated file must never terminate the terminal script.
function mcpRequestPaths(fso,dir) {
    var paths=[],files=new Enumerator(fso.GetFolder(dir).Files);
    while(!files.atEnd()) {
        try {
            var file=files.item(),name=String(file.Name);
            if(/^[a-f0-9-]+\.request\.json$/i.test(name)) paths.push(String(file.Path));
        } catch(error) { /* A concurrent consumer removed this file. */ }
        try { files.moveNext(); } catch(error) { break; }
    }
    paths.sort();return paths;
}
function mcpClaimRequest(fso,path) {
    // A timed-out read-only client may remove its own pending probe. Only
    // dispatch after claiming the entire frame. A lost race is never a send.
    try {
        if(!fso.FileExists(path)) return null;
        var file=fso.GetFile(path);
        if(Number(file.Attributes)&1024) return null;
        if(file.Size>262144) { fso.DeleteFile(path,true);return null; }
        var request;
        try { request=mcpParse(mcpReadUtf8(path)); }
        catch(malformed) { if(fso.FileExists(path)) fso.DeleteFile(path,true);return null; }
        fso.DeleteFile(path,true);
        return request;
    } catch(disappeared) {
        if(!fso.FileExists(path)) return null;
        throw disappeared;
    }
}
function mcpNotify(fso,dir,message,style) {
    var shell=new ActiveXObject("WScript.Shell");
    var script=fso.BuildPath(dir,"notice-"+mcpNow()+"-"+Math.floor(Math.random()*100000)+".vbs"),file=fso.CreateTextFile(script,false,true);
    // A separate, short-lived OS process shows the notice while the bridge keeps polling.
    try { file.Write('Set s=CreateObject("WScript.Shell")\r\ns.Popup "'+message.replace(/"/g,'""').replace(/\n/g,'" & vbCrLf & "')+'", 5, "SecureCRT MCP", '+(4096+(style || 64))+'\r\nSet f=CreateObject("Scripting.FileSystemObject")\r\nOn Error Resume Next\r\nf.DeleteFile WScript.ScriptFullName, True\r\n'); }
    finally { file.Close(); }
    shell.Run('"'+shell.ExpandEnvironmentStrings("%WINDIR%")+'\\System32\\wscript.exe" //nologo "'+script+'"',0,false);
}
function mcpNotifyStarted(fso,dir,backend,count) {
    mcpNotify(fso,dir,(backend=="xshell"?"Xshell":"SecureCRT")+" MCP \u5df2\u542f\u52a8\uff0c\u5df2\u8fde\u63a5\u4f1a\u8bdd\uff1a"+count+"\u3002\n\u5173\u95ed\u63d0\u793a\u540e\u7ee7\u7eed\u8fd0\u884c\u3002",64);
}
function mcpClaimHost(fso,root,backend,manifest) {
    // Native selection is process-global. Each backend owns its own IPC root.
    if((backend!="securecrt" && backend!="xshell") || !/^[1-9][0-9]*$/.test(String(manifest.runtime.host_pid || ""))) return null;
    var hosts=fso.BuildPath(root,"hosts");
    if(!fso.FolderExists(hosts)) {
        try {fso.CreateFolder(hosts);} catch(starting) {if(!fso.FolderExists(hosts)) throw starting;}
    }
    var path=fso.BuildPath(hosts,String(manifest.runtime.host_pid)),owner=fso.BuildPath(path,"owner.json"),leasePath=fso.BuildPath(path,"fence.lock"),lease,previous=null;
    if(Number(fso.GetFolder(hosts).Attributes)&1024) mcpFail("invalid native hosts directory");
    var previousStopped=false,hostBirth=manifest.runtime.host_birth || null;
    if(fso.FolderExists(path)) {
        if(Number(fso.GetFolder(path).Attributes)&1024) mcpFail("invalid native host lock directory");
        mcpPlainFile(fso,owner);mcpPlainFile(fso,leasePath);mcpPlainFile(fso,fso.BuildPath(path,"legacy-stop.json"));
        if(Number(fso.GetFolder(path).SubFolders.Count)>0 || Number(fso.GetFolder(path).Files.Count)>4) mcpFail("unexpected files in native host lock directory");
        try { previous=mcpParse(mcpReadUtf8(owner)); }
        catch(e) { mcpNotify(fso,hosts,"SecureCRT MCP: original host ownership cannot be verified. Inspect the original terminal before recovery.",48);return false; }
        if(!previous || typeof previous.bridge_instance!="string" || typeof previous.last_poll_ms!="number" || (previous.fenced===true && (typeof previous.capture_count!="number" || typeof previous.unresolved_count!="number"))) {
            mcpNotify(fso,hosts,"SecureCRT MCP: incomplete native host state; nothing sent.",48);return false;
        }
        if(previous && previous.active!==false && mcpNow()-previous.last_poll_ms<5000) {
            mcpNotify(fso,hosts,"SecureCRT MCP \u5df2\u7ecf\u542f\u52a8\uff0c\u65e0\u9700\u91cd\u590d\u8fd0\u884c\u3002\n\u540c\u4e00\u7a97\u53e3\u7684\u6240\u6709\u5df2\u8fde\u63a5 Tab \u7531\u539f\u811a\u672c\u7ba1\u7406\u3002",64);
            return false;
        }
        // Never reclaim a paused capture or unresolved command from expiry.
        if(previous && (previous.capture_count>0 || previous.unresolved_count>0)) {
            mcpNotify(fso,hosts,"SecureCRT MCP: inspect the original capture and acknowledge idle before reload.",48);return false;
        }
        // A missing heartbeat never proves an active generation has stopped.
        // Either this is a different process birth, or the operator has verified
        // that this exact generation stopped idle. Never break an OS lock.
        var newProcess=previous.host_birth && hostBirth && previous.host_birth!=hostBirth;
        if(previous.active!==false && !newProcess) {
            var receipt=null;try { receipt=mcpParse(mcpReadUtf8(fso.BuildPath(path,"legacy-stop.json"))); } catch(e) {}
            if(!receipt || receipt.confirmed_script_stopped!==true || receipt.confirmed_idle!==true ||
               receipt.bridge_instance!=previous.bridge_instance || receipt.adapter_sha256!=manifest.adapter_sha256 ||
               receipt.host_pid!=manifest.runtime.host_pid || receipt.previous_last_poll_ms!==previous.last_poll_ms ||
               typeof receipt.expires_ms!="number" || receipt.expires_ms<=mcpNow() || receipt.expires_ms-mcpNow()>60000) {
                mcpNotify(fso,hosts,"SecureCRT MCP: stale ownership. Inspect the original script and tasks. Use repair-native-host only after confirming it stopped idle.",48);return false;
            }
            previousStopped=true;
        }
        // Open for append and write nothing. This still takes the exclusive
        // WSH writer lock and cannot truncate the target of a hard link.
        try { lease=fso.OpenTextFile(leasePath,8,true); } catch(held) {}
        if(!lease) {
            mcpNotify(fso,hosts,"SecureCRT MCP \u5df2\u6709\u811a\u672c\u542f\u52a8\uff0c\u4f46\u6682\u672a\u54cd\u5e94\u3002\n\u8bf7\u5148\u505c\u6b62\u65e7\u811a\u672c\uff0c\u518d\u91cd\u65b0\u8fd0\u884c\u3002",48);
            return false;
        }
    } else {
        try { fso.CreateFolder(path); }
        catch(error) { mcpNotify(fso,hosts,"SecureCRT MCP \u6b63\u5728\u542f\u52a8\uff0c\u65e0\u9700\u91cd\u590d\u8fd0\u884c\u3002",64);return false; }
        lease=fso.OpenTextFile(leasePath,8,true);
    }
    var claimed=false;
    try {
        // Recheck after acquiring the short critical section: another startup
        // may have published its generation after our initial observation.
        var current=null;try { current=mcpParse(mcpReadUtf8(owner)); } catch(e) {}
        var unchanged=previous && current && mcpJson(previous)==mcpJson(current);
        var fresh=!previous && !current && !fso.FileExists(owner);
        var canReplace=unchanged && (previous.active===false || newProcess || (previousStopped && receipt.expires_ms>mcpNow()));
        if(fresh || canReplace) {
            if(!mcpWriteJson(fso,owner,{bridge_instance:manifest.bridge_instance,host_birth:hostBirth,last_poll_ms:mcpNow(),fenced:true,active:true,capture_count:0,unresolved_count:0})) mcpFail("ownership_conflict: native host claim was not persisted");
            claimed=true;
        }
    }
    finally { lease.Close(); }
    if(!claimed) { mcpNotify(fso,hosts,"SecureCRT MCP already has an active native generation.",64);return false; }
    return {owner:owner,leasePath:leasePath,hostBirth:hostBirth};
}
function mcpHostRecord(fso,lock,adapter,active) {
    mcpPlainFile(fso,lock.leasePath);mcpPlainFile(fso,lock.owner);
    var lease=fso.OpenTextFile(lock.leasePath,8,false);
    try {
        var owner=mcpReadOwner(fso,lock.owner);
        if(owner.bridge_instance!=adapter.instance) mcpFail("ownership_conflict: native host generation changed; nothing sent");
        if(!mcpWriteJson(fso,lock.owner,{bridge_instance:adapter.instance,host_birth:lock.hostBirth || null,last_poll_ms:mcpNow(),fenced:true,active:active!==false,capture_count:mcpCount(adapter.captures),unresolved_count:mcpCount(adapter.unresolved)})) mcpFail("ownership_conflict: native host state was not persisted; nothing sent");
    } finally { lease.Close(); }
}
function mcpServeWindows(host,backend,manifest,source) {
    if(mcpSha256(source)!=manifest.adapter_sha256) mcpFail("native bridge source mismatch");
    var fso=new ActiveXObject("Scripting.FileSystemObject"),root=manifest.ipc_dir;
    function mkdir(path) {
        if(!fso.FolderExists(path)) {
            var parent=fso.GetParentFolderName(path);
            if(parent && !fso.FolderExists(parent)) mkdir(parent);
            // Independent windows may create the shared instances directory at once.
            try { fso.CreateFolder(path); } catch(created) { if(!fso.FolderExists(path)) throw created; }
        }
        if(Number(fso.GetFolder(path).Attributes)&1024) mcpFail("linked native IPC directory refused");
    }
    var lock=mcpClaimHost(fso,root,backend,manifest);if(lock===false) return;
    if(!lock) mcpFail("Cannot verify the terminal process identity. Close this startup and check Windows process access.");
    var dir=fso.BuildPath(fso.BuildPath(root,"instances"),manifest.bridge_instance);mkdir(dir);
    var ready=fso.BuildPath(dir,"ready.json"),adapter=new McpWindowsAdapter(host,backend,manifest.bridge_instance,manifest.runtime,manifest.adapter_sha256);
    var persistedCaptures=-1,persistedUnresolved=-1;
    if(lock) adapter.hostRecord=function(onlyChanges) {
        var active=mcpCount(adapter.captures),unresolved=mcpCount(adapter.unresolved);
        if(onlyChanges && active==persistedCaptures && unresolved==persistedUnresolved) return;
        mcpHostRecord(fso,lock,adapter,true);
        persistedCaptures=active;persistedUnresolved=unresolved;
    };
    adapter.captureFiles={
        create:function(id) {
            if(!/^[a-f0-9-]{36}$/i.test(id)) mcpFail("invalid native log capture identity");
            var path=fso.BuildPath(dir,id+(backend=="xshell"?".capture.log":".capture.raw"));
            if(fso.FileExists(path)) mcpFail("native log capture file already exists; nothing sent");
            return path;
        },
        size:function(path) { return fso.FileExists(path)?Number(fso.GetFile(path).Size):0; },
        remove:function(path) { if(fso.FileExists(path)) fso.DeleteFile(path,true); },
        hasMarker:function(path,marker) {
            // Logging is CLOSED before ADODB opens it. Only ASCII marker bytes
            // are inspected; Rust handles UTF-8 across arbitrary file chunks.
            var stream=new ActiveXObject("ADODB.Stream");stream.Type=1;stream.Open();
            try {
                stream.LoadFromFile(path);if(stream.Size>16777216) return false;
                var head=new VBArray(stream.Read(Math.min(3,Number(stream.Size)))).toArray(),utf16=head[0]==255&&head[1]==254?1:head[0]==254&&head[1]==255?2:0;
                var offset=Math.max(0,Number(stream.Size)-65536);if(utf16 && offset%2) offset++;
                stream.Position=offset;
                var bytes=new VBArray(stream.Read()).toArray(),text="",parts=[];
                if(utf16) { for(var n=0;n+1<bytes.length;n+=2) parts.push(String.fromCharCode(utf16==1?bytes[n]+bytes[n+1]*256:bytes[n]*256+bytes[n+1])); }
                else for(var n=0;n<bytes.length;n+=2048) parts.push(String.fromCharCode.apply(null,bytes.slice(n,n+2048)));
                text=parts.join("");var lines=text.split("\n");
                for(n=1;n<lines.length-1;n++) { var line=lines[n].replace(/\r$/,"");if(line.indexOf(marker+" ")==0 && /^\d{1,3}$/.test(line.substr(marker.length+1)) && Number(line.substr(marker.length+1))<=255) return true; }
                return false;
            } finally { stream.Close(); }
        }
    };
    if(backend=="xshell") adapter.discoverNames=function() {
        var names=[],path=String(host.Session.Path),folder=fso.GetParentFolderName(path),budget=0;
        function walk(path,depth) {
            if(depth>12 || budget++>256 || names.length>=128 || !fso.FolderExists(path)) return;
            var item,newFolder,files=new Enumerator(fso.GetFolder(path).Files);
            for(;!files.atEnd();files.moveNext()) { item=files.item();if(/\.xsh$/i.test(item.Name)) names.push(String(item.Name).replace(/\.xsh$/i,""));if(names.length>=128) break; }
            var folders=new Enumerator(fso.GetFolder(path).SubFolders);
            for(;!folders.atEnd();folders.moveNext()) { newFolder=folders.item();if(!(Number(newFolder.Attributes)&1024)) walk(String(newFolder.Path),depth+1); }
        }
        if(folder) walk(folder,0);return names;
    };
    var heartbeat=0,lastResponse=0,burstChecks=0,burstDeadline=0,lastOwnerCheck=0,lastLoop=0;
    function verifyOwner() {
        if(!lock) return;
        mcpPlainFile(fso,lock.owner);
        if(mcpReadOwner(fso,lock.owner).bridge_instance!=adapter.instance)
            mcpFail("ownership_conflict: stopped native host generation");
        lastOwnerCheck=mcpNow();
    }
    try {
        var initial;
        try { initial=adapter.list(); }
        catch(error) { mcpFail(adapter.stage+": "+mcpError(error)); }
        // Xshell may still be completing its saved-session startup here.
        // Waiting on its screen before a capture can be permission denied;
        // observe this method only when actually pumping synchronous output.
        mcpWriteJson(fso,fso.BuildPath(dir,"status.json"),{state:"running",backend:backend,version:MCP_WINDOWS_VERSION,script_engine:"JScript",connected_sessions:initial.sessions.length,started_ms:mcpNow()});
        mcpNotifyStarted(fso,dir,backend,initial.sessions.length);
        while(true) {
            // On an idle host, avoid creating an ADODB stream on every
            // directory scan. Still check each request, active capture and
            // heartbeat, and keep the separate mandatory pre-send fence.
            var tick=mcpNow();
            if(lastLoop && tick>lastLoop) adapter.metrics.max_loop_gap_ms=Math.max(adapter.metrics.max_loop_gap_ms || 0,tick-lastLoop);
            lastLoop=tick;
            if(!lastOwnerCheck || tick<lastOwnerCheck || tick-lastOwnerCheck>=200 || mcpCount(adapter.captures)) verifyOwner();
            adapter.maintain();
            // Persist watchdog transitions, even if no RPC is received.
            if(lock && heartbeat) adapter.hostRecord(true);
            if(mcpNow()<heartbeat || mcpNow()-heartbeat>=1000) {
                mcpWriteJson(fso,ready,{bridge_instance:adapter.instance,host_pid:manifest.runtime.host_pid || null,backend:backend,adapter_sha256:manifest.adapter_sha256,bridge_version:MCP_WINDOWS_VERSION,protocol_version:2,script_engine:"JScript",last_poll_ms:mcpNow()});
                mcpWriteJson(fso,fso.BuildPath(dir,"diagnostic.json"),{recent_events:adapter.events,metrics:adapter.metrics});
                if(lock) adapter.hostRecord();
                heartbeat=mcpNow();
            }
            adapter.stage="enumerate IPC requests";
            var paths=mcpRequestPaths(fso,dir);
            for(var i=0;i<paths.length;i++) {
                var path=paths[i],base=fso.GetBaseName(path).replace(/\.request$/,"");
                adapter.stage="read IPC request";
                var request=mcpClaimRequest(fso,path);
                if(!request || request.id!=base) continue;
                verifyOwner();
                adapter.stage="dispatch "+request.method;
                var response=adapter.request(request,manifest.token);
                // Read-only traffic needs no second lease rewrite. The
                // heartbeat and the pre-send generation fence remain mandatory.
                if(lock) adapter.hostRecord(true);
                if((request.method=="list_sessions" || request.method=="ping") &&
                   typeof request.deadline_ms=="number" && mcpNow()>=request.deadline_ms) {
                    adapter.metrics.expired_probes++;
                    continue;
                }
                adapter.stage="publish IPC response";
                var delivered=mcpWriteJson(fso,fso.BuildPath(dir,base+".response.json"),response,true);
                lastResponse=mcpNow();
                if(delivered && response.ok && request.method=="prepare_and_begin" && request.params.initial_poll===true)
                    adapter.pumpDeliveredFrame(response.result);
                if(adapter.stopRequested) break;
            }
            if(adapter.stopRequested) break;
            // Only after a successful frame/command response, briefly check
            // for its immediate follow-up before paying another native tick.
            // Limit both elapsed time and scans, including under continuous
            // traffic. No spin or persistent polling on an idle desktop.
            if(paths.length && request && response && response.ok &&
               (!burstDeadline || (response.result && response.result.initial_poll)) &&
               (request.method=="read_screen" || request.method=="poll_bulk" ||
                request.method=="prepare_and_begin" || request.method=="checked_begin")) {
                burstDeadline=mcpNow()+15;burstChecks=6;
            }
            if(burstChecks>0 && mcpNow()<burstDeadline) { burstChecks--;continue; }
            burstChecks=0;burstDeadline=0;
            adapter.yieldHost(mcpIpcYieldMs(lastResponse,mcpNow()));
        }
    } catch(error) {
        mcpFail(adapter.stage+": "+mcpError(error));
    } finally {
        var stillOwned=true;try { if(lock) stillOwned=mcpParse(mcpReadUtf8(lock.owner)).bridge_instance==adapter.instance; } catch(e) { stillOwned=false; }
        if(stillOwned) for(var id in adapter.captures) if(mcpOwn(adapter.captures,id)) adapter.end({capture_id:id,confirmed_complete:false});
        try { if(fso.FileExists(ready)) fso.DeleteFile(ready,true); } catch(e) {}
        try { if(stillOwned) mcpWriteJson(fso,fso.BuildPath(dir,"status.json"),{state:"stopped",backend:backend,stopped_ms:mcpNow()}); } catch(e) {}
        try { if(lock && stillOwned) mcpHostRecord(fso,lock,adapter,false); } catch(e) {}
    }
    if(adapter.stopRequested) mcpNotify(fso,root,(backend=="xshell"?"Xshell":"SecureCRT")+" MCP \u5df2\u505c\u6b62\u3002\nSSH \u8fde\u63a5\u4fdd\u6301\u4e0d\u53d8\uff1b\u9700\u8981\u65f6\u53ef\u91cd\u65b0\u8fd0\u884c\u6865\u63a5\u811a\u672c\u3002",64);
}
