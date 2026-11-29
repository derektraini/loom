import subprocess, json, sys, threading, time
args = ["claude","-p","--output-format","stream-json","--input-format","stream-json","--verbose",
        "--model","haiku","--effort","low","--permission-mode","manual","--permission-prompts","host",
        "--tools","Bash,Write","--setting-sources","","--strict-mcp-config","--disable-slash-commands"]
p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
def send(o):
    p.stdin.write(json.dumps(o)+"\n"); p.stdin.flush(); print(">>", json.dumps(o)[:300])
def user(t): send({"type":"user","message":{"role":"user","content":[{"type":"text","text":t}]}})
user("Run the shell command `echo hello-probe > probe.txt` using Bash, then reply DONE.")
results=0; t0=time.time()
for line in p.stdout:
    try: o=json.loads(line)
    except: print("BAD", line[:200]); continue
    t=o.get("type")
    if t=="system" and o.get("subtype")=="init": print("<< init", o.get("session_id")); continue
    d=json.dumps(o)
    print("<<", d[:900])
    if t=="control_request":
        req=o["request"]
        if req.get("subtype")=="can_use_tool":
            send({"type":"control_response","response":{"subtype":"success","request_id":o["request_id"],"response":{"behavior":"allow","updatedInput":req.get("input")}}})
    if t=="result":
        results+=1
        if results==1: user("Now reply with just the word SECOND.")
        else: break
    if time.time()-t0>100: break
p.stdin.close(); 
try: p.wait(timeout=20)
except: p.kill()
print("exit", p.returncode); print(p.stderr.read()[:500])
