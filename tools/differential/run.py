import json, os, subprocess, sys, socket, time, tempfile, concurrent.futures as cf
HERE=os.path.dirname(os.path.abspath(__file__))
import os
IMPLS={"ts":["node",os.environ.get("TS_ENTRY","/tmp/dmcp/discourse-mcp-main/dist/index.js")],"rs":[os.environ.get("RS_BIN",os.path.join(os.path.dirname(os.path.abspath(__file__)),"../../target/debug/discourse-mcp"))]}
AUTH={"api":{"api_key":"KEY","api_username":"system"},"user":{"user_api_key":"UK","user_api_client_id":"CID"},"none":None}
def free_port():
    s=socket.socket(); s.bind(("127.0.0.1",0)); p=s.getsockname()[1]; s.close(); return p
def run_impl(impl, case):
    port=free_port(); d=tempfile.mkdtemp()
    json.dump(case.get("rules",[]),open(f"{d}/rules.json","w"))
    sink=case.get("sink",f"{HERE}/sink.json")
    m=subprocess.Popen(["python3",f"{HERE}/mock.py",str(port),f"{d}/rules.json",f"{d}/log.jsonl",sink])
    for _ in range(100):
        try: socket.create_connection(("127.0.0.1",port)).close(); break
        except OSError: time.sleep(0.05)
    site=f"http://127.0.0.1:{port}"
    args=["--site",site,"--tools_mode","discourse_api_only","--log_level","silent"]
    a=AUTH[case.get("auth","api")]
    if a: args+=["--auth_pairs",json.dumps([dict(site=site,**a)])]
    args+=case.get("args",["--toolsets","all","--allow_writes"])
    p=subprocess.Popen(IMPLS[impl]+args,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
    outs=[]
    def send(x): p.stdin.write(json.dumps(x)+"\n"); p.stdin.flush()
    def recv(i):
        while True:
            l=p.stdout.readline()
            if not l: return {"EOF":p.stderr.read()[-500:]}
            l=json.loads(l)
            if l.get("id")==i: return l
    try:
        send({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"d","version":"1"}}})
        recv(1); send({"jsonrpc":"2.0","method":"notifications/initialized"})
        for i,c in enumerate(case["calls"],start=2):
            if isinstance(c[0],str) and "/" in c[0]: send({"jsonrpc":"2.0","id":i,"method":c[0],"params":c[1]})
            else: send({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{"name":c[0],"arguments":c[1]}})
            r=recv(i); r.pop("jsonrpc",None); r.pop("id",None); outs.append(r)
    finally:
        p.kill(); time.sleep(0.05); m.kill()
    log=[json.loads(l) for l in open(f"{d}/log.jsonl")]
    for e in log: e["p"]=e["p"].replace(str(port),"PORT")
    norm=lambda s: json.loads(json.dumps(s).replace(str(port),"PORT"))
    return norm(outs), log
def parse_text(o):
    try:
        for c in o["result"]["content"]:
            try: c["text"]=json.loads(c["text"])
            except Exception: pass
    except Exception: pass
    return o
def first_diff(a,b,path="$"):
    if type(a)!=type(b): return path
    if isinstance(a,dict):
        for k in list(a.keys())+[k for k in b if k not in a]:
            if k not in a or k not in b: return f"{path}.{k} (missing on one side)"
            d=first_diff(a[k],b[k],f"{path}.{k}")
            if d: return d
        if list(a.keys())!=list(b.keys()): return f"{path} (key order)"
        return None
    if isinstance(a,list):
        for i,(x,y) in enumerate(zip(a,b)):
            d=first_diff(x,y,f"{path}[{i}]")
            if d: return d
        return None if len(a)==len(b) else f"{path} (length {len(a)} vs {len(b)})"
    return None if a==b else f"{path}: {json.dumps(a)[:300]} vs {json.dumps(b)[:300]}"
def strip_execution(outs):
    # Known gap: rmcp's Tool type has no `execution` field (MCP tasks metadata).
    for o in outs:
        for t in (o.get("result") or {}).get("tools") or []:
            if isinstance(t,dict): t.pop("execution",None)
    return outs
def compare(case):
    (to,tl),(ro,rl)=[run_impl(i,case) for i in ("ts","rs")]
    to,ro=strip_execution(to),strip_execution(ro)
    diffs=[]
    for idx,(a,b) in enumerate(zip(to,ro)):
        if a!=b:
            diffs.append(("out",idx,case["calls"][idx][0],json.dumps(parse_text(a))[:1500],json.dumps(parse_text(b))[:1500]+"\n    FIRST: "+str(first_diff(a,b))))
    if case.get("unordered_log"): tl,rl=sorted(tl,key=json.dumps),sorted(rl,key=json.dumps)
    if tl!=rl:
        diffs.append(("log",None,None,json.dumps(tl)[:3000],json.dumps(rl)[:3000]+"\n    FIRST: "+str(first_diff(tl,rl))))
    return case["name"],diffs,to
if __name__=="__main__":
    cases=[]
    for f in sys.argv[1:]: cases+=json.load(open(f))
    only=os.environ.get("ONLY")
    if only: cases=[c for c in cases if only in c["name"]]
    bad=0
    with cf.ThreadPoolExecutor(int(os.environ.get("J","8"))) as ex:
        for name,diffs,to in ex.map(compare,cases):
            if diffs:
                bad+=1; print("XX",name)
                for d in diffs: print("  ",d[0],d[1],d[2]); print("    TS:",d[3]); print("    RS:",d[4])
            elif os.environ.get("V"): print("ok",name, json.dumps(to)[:int(os.environ.get("VLEN","300"))])
    print(f"{len(cases)-bad}/{len(cases)} cases identical")
    sys.exit(1 if bad else 0)
