"""random_check.py <replay.tsv> <typed_lines.rs> [--check <dump>]: without --check adds a test to typed_lines.rs that prints the first lines of its generator; with it compares the rows random/ with them."""
import re,sys
from pathlib import Path
if '--check' not in sys.argv:
    p=Path(sys.argv[2]); p.write_text(p.read_text(encoding='utf-8')+'''
#[test]
fn dump_the_first_lines() -> Checked {
    for form in [Value, Condition, Binding] {
        for n in 0..400 {
            let written = Generator::new(&mut SplitMix64::new(SEED + n)).line(form);
            println!("DUMP\\t{form:?}\\t{}\\t{}", written.line, written.text);
        }
    }
    Ok(())
}
''',encoding='utf-8'); sys.exit()
dump={'Value':[],'Condition':[],'Binding':[]}
for l in open(sys.argv[sys.argv.index('--check')+1],encoding='utf-8'):
    if 'DUMP\t' in l:
        _,form,line,text=l.rstrip('\n').split('DUMP\t')[1].join(['x\t','']).split('\t'); dump[form].append((line,text))
dump['Value']=[(l,t) for l,t in dump['Value'] if re.search(r'[-+*/^(]',t.strip().strip('()').lstrip('-'))]
rows=[l.split('\t') for l in open(sys.argv[1],encoding='utf-8').read().split('\n') if l.startswith('random/')]
got=[(r[1],r[4]) if r[2]!='subs' else (None,r[6].split('=',1)[1]) for r in rows]
want=dump['Value'][:90]+dump['Condition'][:30]+[(None,t) for _,t in dump['Binding'][:10]]
assert len(got)==len(want)==130,(len(got),len(want))
bad=[(g,w) for g,w in zip(got,want) if g!=w]; print('random rows',len(got),'other than the generator',len(bad),bad[:3]); sys.exit(1 if bad else 0)
