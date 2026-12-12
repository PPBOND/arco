"""Median of the four per-trial phase medians for each candidate and its control."""
from pathlib import Path
import statistics,json
p=Path(__file__).parent
data={}
for prefix in ("pair","final","release"):
    stats={}
    for run in range(1,9):
        version="0.5.49" if run in (1,4,6,7) else "0.5.50"
        for ln in (p/f"perf-{prefix}-{run}.txt").read_text().splitlines():
            if "PERF " not in ln:continue
            for action,r in json.loads(ln.split("PERF ")[1])["results"][0].items():
                if action=="messages":continue
                for phase,value in r["phase_median_ms"].items():
                    stats.setdefault(action,{}).setdefault(version,{}).setdefault(phase,[]).append(value)
    for action in stats.values():
        for phases in action.values():
            for key,runs in phases.items():
                assert len(runs)==4
                phases[key]=round(statistics.median(runs),4)
    data[prefix]=stats
print(json.dumps(data,indent=2))
