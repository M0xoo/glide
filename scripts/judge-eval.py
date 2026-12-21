#!/usr/bin/env python3
# Scores the head-start judge (crates/glide-engine/src/judge.txt) on a labelled set, asking the
# real model through Claude Code, as Glide does.
#   scripts/judge-eval.py crates/glide-engine/judge/test2.txt [model=haiku] [workers=4]

import subprocess, json, time, sys, os, re, threading, queue
HERE = os.path.dirname(os.path.abspath(__file__))
PROMPT = open(os.path.join(HERE, '..', 'crates', 'glide-engine', 'src', 'judge.txt')).read()
def bare(t): return [re.sub(r"[^\w'@.]", "", w.lower()).strip('.') for w in t.split() if any(c.isalnum() for c in w)]
JOINS={"and","then","also","so","now","plus","next"}
def takes_back(ws):
    for i,x in enumerate(ws):
        if x in ("no","nope","not","don't","wait","actually","sorry","instead","cancel","scratch"): return True
        if i>0 and (x,ws[i-1]) in (("mean","i"),("mind","never"),("on","hold")): return True
    return False
def load(path):
    out=[]
    for l in open(path):
        if not l.strip(): continue
        out.append([(p.strip()[0], p.strip()[2:].strip()) for p in l.split(" | ")])
    return out
def gold(u, n, quiet):
    at=0; first=None
    for i,(k,t) in enumerate(u):
        w=len(bare(t))
        if k!='o': first=(i,at,at+w); break
        at+=w
    if not first: return None
    i,f,to=first
    if n<to or u[i][0] not in 'gd': return None
    at=to
    for k,t in u[i+1:]:
        if at>=n: break
        if k=='o' and takes_back(bare(t)[:n-at]): return None
        at+=len(bare(t))
    nb=False
    if i+1<len(u):
        w=bare(u[i+1][1]); lead=next((j for j,x in enumerate(w) if x not in JOINS), len(w)); nb = n>to+lead
    # A move starts once it's complete; a thing to do once the next action's verb is heard.
    went_on = n >= to
    return (f,to) if (nb or (u[i][0]=='g' and (went_on or quiet))) else None
class S:
    def __init__(s, model):
        a=["claude","-p","--input-format","stream-json","--output-format","stream-json","--verbose","--no-session-persistence","--disable-slash-commands","--setting-sources","","--tools","","--model",model,"--system-prompt",PROMPT,"--strict-mcp-config"]
        s.p=subprocess.Popen(a,stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True,cwd="/tmp"); s.n=0
    def ask(s,text):
        t=time.time()
        s.p.stdin.write(json.dumps({"type":"user","message":{"role":"user","content":[{"type":"text","text":text}]}})+"\n"); s.p.stdin.flush()
        for line in s.p.stdout:
            d=json.loads(line)
            if d.get("type")=="result": s.n+=1; return (time.time()-t)*1000, d.get("result","").strip()
def question(prefix, quiet):
    return ("Heard so far, and they went quiet: " if quiet else "Heard so far: ")+json.dumps(prefix)
def parse(r):
    # As judge::parse: the last answer in it.
    last=None
    for m in re.finditer(r"\{", r):
        try: v,_=json.JSONDecoder().raw_decode(r[m.start():])
        except ValueError: continue
        if isinstance(v,dict) and "start" in v: last=v
    return last
def main():
    path=sys.argv[1]; model=sys.argv[2] if len(sys.argv)>2 else "haiku"; workers=int(sys.argv[3]) if len(sys.argv)>3 else 4
    jobs=queue.Queue(); res=[]
    for ui,u in enumerate(load(path)):
        raw=[w for w in " ".join(t for _,t in u).split() if any(c.isalnum() for c in w)]
        at=0;to=None
        for k,t in u:
            at+=len(bare(t))
            if k!='o' and to is None: to=at
        if to is None: to=1
        ns=sorted(set(x for x in [to-2,to-1,to,to+1,to+2,to+3] if 1<=x<=len(raw)))
        for n in ns:
            for q in ([False,True] if n==to else [False]):
                jobs.put((ui,u,raw,n,q))
    lock=threading.Lock()
    def work():
        s=S(model)
        while True:
            try: ui,u,raw,n,q=jobs.get_nowait()
            except queue.Empty: return
            if s.n>=25: s.p.terminate(); s=S(model)
            prefix=" ".join(raw[:n]); ms,r=s.ask(question(prefix,q)); a=parse(r)
            g=gold(u,n,q); want=" ".join(raw[g[0]:g[1]]) if g else None
            got=a.get("start") if a else "?"
            # As headstart::decided does: a thing to do needs the next one begun after it.
            if got and a and a.get("as")!="go":
                p,w=bare(prefix),bare(got); at=next((i+len(w) for i in range(len(p)) if p[i:i+len(w)]==w), len(p))
                if bare(a.get("next") or "") in ([],["and"]) or bare(a["next"])[0] not in p[at:]: got=None
            # The words before the action ("um", "could you please") may be left out: it's told to.
            ok = (got is None and want is None) or bool(got and want and bare(got) and bare(want)[-len(bare(got)):]==bare(got))
            with lock: res.append((ok, want, got, prefix, q, ms, a.get("as") if a else None))
    ts=[threading.Thread(target=work) for _ in range(workers)]; [t.start() for t in ts]; [t.join() for t in ts]
    early_wrong=[r for r in res if r[2] and not r[0]]; missed=[r for r in res if not r[2] and r[1]]
    right_starts=sum(1 for r in res if r[0] and r[1])
    lat=sorted(r[5] for r in res)
    print(f"{path}: {len(res)} questions; starts right {right_starts}, starts wrong {len(early_wrong)}, missed {len(missed)}, right waits {sum(1 for r in res if r[0] and not r[1])}; median {lat[len(lat)//2]:.0f} ms, p90 {lat[int(len(lat)*.9)]:.0f} ms")
    for r in early_wrong: print("  WRONG", ("(quiet) " if r[4] else "")+repr(r[3]), "->", repr(r[2]), r[6], "want", repr(r[1]))
    for r in missed[:15]: print("  missed", ("(quiet) " if r[4] else "")+repr(r[3]), "want", repr(r[1]))
main()
