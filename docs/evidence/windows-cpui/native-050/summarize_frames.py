"""Aggregate interleaved trials without pooling the percentiles of different runs."""
from pathlib import Path
from statistics import median
import json
tests={}
base=Path(".orchestra/astra048")
for i,folder in enumerate(["b2","c5","c5","b2","c5","b2","b2","c5"],1):
    name="0.5.49" if folder=="b2" else "0.5.50"
    path=base/folder/f"perf-release-{i}.log"
    if not path.exists():
        path=Path(__file__).parent/f"perf-release-{i}.txt"
    text=path.read_text(encoding='utf-8')
    assert '2 passed; 0 failed' in text
    for line in text.splitlines():
        if 'PERF ' in line:
            report=json.loads(line.split('PERF ')[1])
            assert report['window']==[1440,900] and report['runs']==5
            result=report["results"][0]
            assert result.pop("messages")==3000
            for action,record in result.items():
                times=record['frame_ms']
                assert times["n"]==1000
                tests.setdefault(action,{}).setdefault(name,[]).append(dict(batch=i,**times))
for action,test in tests.items():
    assert all(len(test[name])==4 for name in ["0.5.49","0.5.50"])
    for stat in ["median","p95","max"]:
        a,b=(median(r[stat] for r in test[name]) for name in ["0.5.49","0.5.50"])
        test[stat+"_summary"]={"before":round(a,4),"after":round(b,4),"change_percent":round(100*(b/a-1),2)}
print(json.dumps(tests,indent=2))
