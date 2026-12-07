import json, re, sys, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
port=int(sys.argv[1]); rules=json.load(open(sys.argv[2])); logf=open(sys.argv[3],"w"); sink=json.load(open(sys.argv[4]))
lock=threading.Lock()
KEEP=["api-key","api-username","user-api-key","user-api-client-id","authorization","accept"]
class H(BaseHTTPRequestHandler):
    protocol_version="HTTP/1.1"
    def log_message(self,*a): pass
    def handle_any(self):
        n=int(self.headers.get("content-length") or 0); raw=self.rfile.read(n) if n else b""
        ct=self.headers.get("content-type") or ""
        if "multipart" in ct:
            b=ct.split("boundary=")[-1].strip('"'); body=raw.decode("latin1").replace(b,"BOUNDARY"); body=re.sub(r"\r\nContent-Type: [^\r]*","",body)
            # normalize part ordering markers
            body=sorted(body.split("--BOUNDARY"))
        else:
            try: body=json.loads(raw) if raw else None
            except Exception: body=raw.decode("utf8","replace")
        entry={"m":self.command,"p":self.path,"h":{k:self.headers.get(k) for k in KEEP if self.headers.get(k)},"b":body,"ct":"multipart" if "multipart" in ct else ct}
        with lock: logf.write(json.dumps(entry,sort_keys=True)+"\n"); logf.flush()
        status=200; out=sink; ctype="application/json"; extra={}
        for r in rules:
            if r.get("method",self.command)==self.command and re.search(r["path"],self.path):
                status=r.get("status",200); out=r.get("body",sink); ctype=r.get("ctype",ctype); extra=r.get("headers",{})
                if r.get("once"): rules.remove(r)
                break
        data=(out if isinstance(out,str) and ctype!="application/json" else json.dumps(out)).encode() if status!=204 else b""
        self.send_response(status); self.send_header("Content-Type",ctype); self.send_header("Content-Length",str(len(data)))
        for k,v in extra.items(): self.send_header(k,v)
        self.end_headers(); self.wfile.write(data)
    do_GET=do_POST=do_PUT=do_DELETE=do_PATCH=handle_any
ThreadingHTTPServer(("127.0.0.1",port),H).serve_forever()
