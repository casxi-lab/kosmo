"""install.py <replay.tsv> [<framework dir>]: puts a written corpus into the data directory and its digest and rows by source into tests/replay.rs."""
import hashlib,re,sys
from pathlib import Path
new=Path(sys.argv[1]).read_bytes(); F=Path(sys.argv[2] if len(sys.argv)>2 else '.')
(F/'math-kalyx/tests/data/replay-0.2.0.tsv').write_bytes(new)
sources=[]
for l in new.decode().splitlines()[1:]:
    s=l.split('/')[0]+'/'
    if sources and sources[-1][0]==s: sources[-1][1]+=1
    else: sources.append([s,1])
p=F/'math-kalyx/tests/replay.rs'; t=p.read_text(encoding='utf-8')
a=t.index('const SECOND: Corpus'); b=t.index('};',a); part=t[a:b]
part=re.sub(r'sha256: "[^"]*"','sha256: "'+hashlib.sha256(new).hexdigest()+'"',part)
part=re.sub(r'sources: &\[.*?\]','sources: &[\n'+''.join(f'        ("{s}", {n}),\n' for s,n in sources)+'    ]',part,flags=re.S)
p.write_text(t[:a]+part+t[b:],encoding='utf-8'); print(sources,sum(n for _,n in sources))
