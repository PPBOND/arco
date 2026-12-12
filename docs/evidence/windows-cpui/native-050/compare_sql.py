"""Compare actual Codex queries from the two source revisions on an in-memory database."""
import sys,subprocess,re,sqlite3,json,statistics,time
from pathlib import Path
old,new="4f48cca","18b81b1"
file="crates/arco-core/src/history/native/codex.rs"
def query(rev):
    text=subprocess.check_output(["git","show",f"{rev}:{file}"]).decode()
    sql,=re.findall(r'"(SELECT [^"]+?\sFROM thread_turns WHERE [^"]+)"',text)
    return " ".join(sql.split())
sql1,sql2=query(old),query(new)
res={"python":sys.version.split()[0],"sqlite":sqlite3.sqlite_version,"baseline":sql1,"candidate":sql2,"data":[]}
for n in (256,512,1024):
    con=sqlite3.connect(":memory:")
    con.execute("CREATE TABLE thread_turns(thread_id TEXT, started_at INTEGER, completed_at INTEGER)")
    keys={f"thread-{i}":i for i in range(n)}
    con.executemany("INSERT INTO thread_turns VALUES (?,?,?)", ((k,10*i+j,10*i+j+1 if j<3 else None) for k,i in keys.items() for j in range(4)))
    def previous():
        return {k:con.execute(sql1,(k,)).fetchone()[:2] for k in keys}
    def current():
        return {k:(a,b) for k,a,b in con.execute(sql2,(json.dumps(keys),))}
    for indexed in (False,True):
        if indexed:
            con.execute("CREATE INDEX turns_thread_id ON thread_turns(thread_id)")
        a,b=previous(),current()
        assert a==b=={k:(10*i,10*i+3) for k,i in keys.items()}
        item={"threads":n,"turns":4*n,"indexed":indexed,"matched":len(a),"old_ms":[],"new_ms":[]}
        for i in range(5):
            for fn in ([previous,current] if i%2==0 else [current,previous]):
                t=time.perf_counter_ns()
                out=fn()
                item["old_ms" if fn==previous else "new_ms"].append(round((time.perf_counter_ns()-t)/1e6,3))
                assert out==a
        for k,query_text,param in (("old",sql1,next(iter(keys))),("new",sql2,json.dumps(keys))):
            item[k+"_plan"]=[r[3] for r in con.execute("EXPLAIN QUERY PLAN "+query_text,(param,))]
            item[k+"_median"]=statistics.median(item[k+"_ms"])
        res["data"].append(item)
    con.close()
print(json.dumps(res,indent=2))
