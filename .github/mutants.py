"""Single-point mutants of the replay of old inputs, with two corpora.

mutants.py [--shard <n>/<of>] [--list]: applies one mutant at a time to the working copy in the current
directory, runs the tests of the replay, expects one of them to fail, and restores the files. The
unchanged tree must pass first. --list only checks that each mutant applies exactly once.
"""
import hashlib, os, pathlib, re, subprocess, sys

LIST = '--list' in sys.argv
if not LIST and not os.environ.get('CI'):
    sys.exit('runs cargo and changes sources: only in CI; use --list here')
SHARD, OF = (int(n) for n in sys.argv[sys.argv.index('--shard') + 1].split('/')) if '--shard' in sys.argv else (0, 1)
T='framework/math-kalyx/tests/'; R=T+'replay.rs'; C1=T+'data/replay-0.1.0.tsv'; C=T+'data/replay-0.2.0.tsv'; D1=T+'data/replay-0.1.0-differences.tsv'; D=T+'data/replay-0.2.0-differences.tsv'
FILES=(R,C1,C,D1,D)
HEAD='id\tfrozen\tlocked\tcontract\n'
text=pathlib.Path(C).read_text(encoding='utf-8'); lines=text.split('\n')
def row(id): return next(l for l in lines if l.startswith(id+'\t'))
def cell(id,n,new):
    f=row(id).split('\t',10); assert f[n]!=new,(id,n); f[n]=new; return row(id)+'\n','\t'.join(f)+'\n'
first=text.split('\n')
# (name, file, old, new, how)
MUTANTS=[
# the frozen files: the digest sees each of them
('a byte of the second corpus',C,row('random/001').split('\t')[4]+'\tmax','('+row('random/001').split('\t')[4]+'\tmax','+first'),
('the last byte of the second corpus',C,lines[-2]+'\n',lines[-2][:-1]+('1' if lines[-2][-1]!='1' else '2')+'\n'),
('a row less',C,row('names/05')+'\n',''),
('a row twice',C,row('names/05')+'\n',(row('names/05')+'\n')*2),
('two rows of one source in the other order',C,row('names/05')+'\n'+row('names/06')+'\n',row('names/06')+'\n'+row('names/05')+'\n'),
('a byte of the first corpus',C1,'signs/05\t-\teval','signs/05\t-\texpand'),
('carriage returns',C,lines[0]+'\n',lines[0]+'\r\n'),
('no last line feed',C,lines[-2]+'\n',lines[-2]),
# the same with the digest written anew: the other checks see it
('digest: a row less',C,row('names/05')+'\n','','+digest'),
('digest: a row twice',C,row('names/05')+'\n',(row('names/05')+'\n')*2,'+digest'),
('digest: a source with a row less',C,row('errors/01')+'\n','','+digest'),
('digest: another name of a row',C,'names/05\t','names/04\t','+digest'),
('digest: a request twice',C,row('names/05')+'\n',row('names/05')+'\n'+row('names/05').replace('names/05','names/99')+'\n','+digest+count'),
('digest: another line',C,*cell('typed/01',1,'.75+3.'),'+digest'),
('digest: another operation',C,*cell('typed/01',2,'expand'),'+digest'),
('digest: another text',C,*cell('kinds/01',4,'7'),'+digest'),
('digest: another limit',C,*cell('limits/46',5,'max_work=1000000;max_output_bytes=247'),'+digest'),
('digest: another operand',C,*cell('limits/58',6,'binding=x = 23'),'+digest'),
('digest: another state of typing',C,*cell('errors/01',7,'complete'),'+digest'),
('digest: another term',C,*cell('typed/01',8,'11/5'),'+digest'),
('digest: another reading back',C,*cell('typed/01',9,'too-long'),'+digest'),
('digest: another output',C,*cell('typed/01',10,'value\t0\t0\t0\t11/5'),'+digest'),
# the constants
('the digests are compared',R,'assert_eq!(sha256_hex(corpus.text.as_bytes()), corpus.sha256);','let _ = (sha256_hex(corpus.text.as_bytes()), corpus.sha256);','+byte'),
('a count of the second corpus',R,'("limits/", 80)','("limits/", 81)'),
('a count of the first corpus',R,'("signs/", 5)','("signs/", 6)'),
('the counts are compared',R,'        assert_eq!(sources, corpus.sources);\n','        let _ = (&sources, corpus.sources);\n','+less'),
('the names are compared',R,'        assert_eq!(names.len(), rows.len());\n','        let _ = names.len();\n','+name'),
('the second corpus is replayed',R,'const CORPORA: [&Corpus; 2] = [&FIRST, &SECOND];','const CORPORA: [&Corpus; 2] = [&FIRST, &FIRST];'),
('the first corpus is replayed',R,'const CORPORA: [&Corpus; 2] = [&FIRST, &SECOND];','const CORPORA: [&Corpus; 2] = [&SECOND, &SECOND];'),
('its own table of differences',R,'        let entries = differences(corpus.differences)?;','        let entries = differences(SECOND.differences)?;'),
*[(f'the default {f}',R,f'limits.{f} = {a};',f'limits.{f} = {b};') for f,a,b in (('max_work','100_000','1_000_000'),('max_input_bytes','65_536','65_535'),('max_output_bytes','65_536','65_535'),('max_depth','128','129'),('max_nodes','8_192','8_193'),('max_storage_bytes','262_144','262_145'),('max_integer_bits','4_096','4_097'),('max_exponent','4_096','4_097'),('max_frames','32','33'))],
*[(f'the {f} of a row',R,f'"{f}" => limits.{f} = value.parse()?,',f'"{f}" => {{}}') for f in ('max_work','max_input_bytes','max_output_bytes','max_depth','max_nodes','max_storage_bytes','max_integer_bits','max_exponent','max_frames')],
*[(f'the {f} of an operation of kalyx',R,f'        .with_{f}(limits.{f}){end}\n',end+'\n' if end else '') for f,end in (('max_work',''),('max_input_bytes',''),('max_output_bytes',''),('max_depth',''),('max_nodes',''),('max_storage_bytes',''),('max_integer_bits',''),('max_exponent',''),('max_frames',';'))],
# what a row says
('an operand',R,"            ';' => entries.push(std::mem::take(&mut entry)),","            ';' => entry.clear(),"),
('the last operand',R,'    entries.push(entry);\n    let split','    let split'),
('an escape',R,"Some(c @ ('\\\\' | ';')) => entry.push(c)","Some('\\\\' | ';') => {}"),
('a wrong escape',R,'other => return Err(format!("a backslash before {other:?}").into()),','_ => {}'),
('the operands of a job',R,'        request.with_operand(Operand::new(role, text))\n','        {\n            let _ = Operand::new(role, text);\n            request\n        }\n'),
('the operands of an operation of kalyx',R,'        request = request.with_operand(role, text);\n        }\n        let mut own'.replace('        }\n        let mut own','    }\n    let mut own'),'        let _ = (role, text);\n    }\n    let mut own'),
('a condition',R,'"rel-and" | "rel-or" | "rel-not" => Start::Condition,','"rel-and" | "rel-or" | "rel-not" => Start::Input,'),
*[(f'the start of {o}',R,f'"{o}" | ' if o in ('interval','set-complement','set-union') else f' | "{o}"','') for o in ('interval','set-complement','set-union','set-intersect','contains')],
('the start of a submitted operation',R,'_ => submitted(operation).map_or(Start::Input, input_start),','_ => Start::Input,'),
*[(f'{o} runs as a job',R,f'    Operation::{o},\n    ',f'    ','+eleven') for o in ('Eval','Simplify','Subs','Ask')],
# the comparison
('the term',R,'if frozen.term != NONE && now.term != frozen.term {','if false {'),
('a listed text that reads as another term',R,'if frozen.term != NONE && now.term != frozen.term {','if frozen.term != NONE && now.term != frozen.term && (entries.is_empty() || now.term == NONE) {'),
('an unlisted change of a condition',R,'[] if changed => problems','[] if changed && !(old.is_some() && value(&now.output) == old) => problems'),
('the term of a text that read as none',R,'if frozen.term != NONE && now.term != frozen.term {','if now.term != frozen.term {'),
('a listed value that no longer reads back',R,'if now.reuse != frozen.reuse {','if entries.is_empty() && now.reuse != frozen.reuse {'),
('a listed value that became a state',R,'if old.is_some() && value(&now.output) != old && !limited(&now.output) {','if old.is_some() && value(&now.output) != old && !limited(&now.output) && !now.output.starts_with("state") {'),
('what a row says of typing',R,'g, Some(typed), [term','g, Some(typed).filter(|_| false), [term'),
('the later corpora are typed',R,'&CORPORA[1..]','&CORPORA[2..]','+typing'),
('a kind of value',R,'    "squarefree",\n','    "squarefrees",\n'),
('the kind of a value that is read again',R,'.filter(|(name, _)| *name == given.name());','.filter(|(name, _)| !name.is_empty() || *name == given.name());','+kind'),
('the kind of a field that is read again',R,'ValueKind::NumberField => ValueKind::FieldElement,','ValueKind::NumberField => ValueKind::NumberField,'),
('a real algebraic number read as a complex one',R,'ValueKind::RealAlgebraic => plain("alg"),','ValueKind::RealAlgebraic => plain("complex"),'),
('a value of a function read as a term',R,'ValueKind::FunctionValue => plain("fexpr"),','ValueKind::FunctionValue => plain("simplify"),'),
('the reading back',R,'if now.reuse != frozen.reuse {','if false {'),
('the change of the output',R,'let changed = now.output != frozen.output;','let changed = false;'),
('always a change',R,'let changed = now.output != frozen.output;','let changed = true;'),
('a value became something else',R,'if old.is_some() && value(&now.output) != old && !limited(&now.output) {','if false {'),
('an error that became something else',R,'if old.is_some() && value(&now.output) != old && !limited(&now.output) {','if value(&now.output) != old && !limited(&now.output) {'),
('an unchanged value',R,'if old.is_some() && value(&now.output) != old && !limited(&now.output) {','if old.is_some() && !limited(&now.output) {'),
('a value ended by the limits',R,'if old.is_some() && value(&now.output) != old && !limited(&now.output) {','if old.is_some() && value(&now.output) != old {'),
('the kind of an answer',R,'["answer", _, _, _, kind, text, _, _] => Some((kind, text)),','["answer", _, _, _, _, text, _, _] => Some((ValueKind::Term.name(), text)),'),
('the text of an answer',R,'["answer", _, _, _, kind, text, _, _] => Some((kind, text)),','["answer", _, _, _, kind, _, text, _] => Some((kind, text)),'),
('answers are no values',R,'        ["answer", _, _, _, kind, text, _, _] => Some((kind, text)),\n',''),
('an unlisted change',R,'[] if changed => problems.push("the output changed, and no entry lists it"),','[] if changed => {}'),
('a text that reads now',R,'[] if frozen.term == NONE && now.term != NONE => {','[] if false => {'),
('a text that reads as before',R,'[] if frozen.term == NONE && now.term != NONE => {','[] if now.term != NONE => {'),
('a needless entry',R,'            if !changed {','            if false {'),
('the frozen output of an entry',R,'if entry.frozen != escaped(&frozen.output) {','if false {'),
('the locked output of an entry',R,'if entry.locked != escaped(&now.output) {','if false {'),
('a blank contract',R,'if entry.contract.trim().is_empty() || entry.contract == NONE {','if entry.contract.is_empty() || entry.contract == NONE {'),
('a contract of a hyphen',R,'if entry.contract.trim().is_empty() || entry.contract == NONE {','if entry.contract.trim().is_empty() {'),
('several entries',R,'_ => problems.push("several entries list it"),','_ => {}'),
('no line',R,'    output == NONE\n        ||','    false\n        ||'),
('an error-at of the limits',R,'Some("error" | "error-at")','Some("error")'),
('any error',R,'            && fields.nth(3) == Some("ResourceLimit"))',')'),
('the escape of tabs',R,r"""output.replace('\\', "\\\\").replace('\t', "\\t")""",r"""output.replace('\\', "\\\\")"""),
('the escape of backslashes',R,r"""output.replace('\\', "\\\\").replace('\t', "\\t")""",r"""output.replace('\t', "\\t")"""),
# the run of a row
('the term is read under wide limits',R,'    let mut context = context(wide());\n    let display','    let mut context = context(kalyx::Limits::new());\n    let display'),
('a value that reads as another one',R,'if value_again(kind, &converted)?.as_deref() != Some(display) {','if false {'),
('a value too long',R,'Err(NotReusable::Rejected(Rejected::InsertTooLong)) => Ok(TOO_LONG),','Err(NotReusable::Rejected(Rejected::InsertTooLong)) => Ok(SAME),'),
*[(f'how a {k} reads again',R,f'ValueKind::{k} => plain("{o}"),',f'ValueKind::{k} => plain("eval"),') for k,o in (('FunctionValue','fexpr'),('RealAlgebraic','alg'),('ComplexAlgebraic','complex'),('RealSet','set'))],
('a value of an operation of kalyx without a line',R,'        Err(_) if outcome.result().is_ok() => Ok(None),\n',''),
('an error of an operation of kalyx without a line',R,'''        Err(_) => Ok(Some(serialize(
            &outcome,
            &mut context(kalyx::Limits::new()),
        )?)),''','        Err(_) => Ok(None),'),
('the variable of an operation of kalyx',R,'kalyx::Request::new(row.operation, row.variable, row.text);\n    for','kalyx::Request::new(row.operation, "x", row.text);\n    for'),
('the variable of a job',R,'let request = Request::new(operation, row.variable, row.text);','let request = Request::new(operation, "x", row.text);'),
('the limits of a job',R,'let submission = submission.with_limits(limits);','let _ = limits;'),
('an unreadable line',R,'''            Err(format!("kosmo cannot read the output line: {reason:?}").into())''','''            let _ = reason;
            Ok(())'''),
('the problems of a row',R,'for problem in problems(row, &now, &entries) {','for problem in problems(row, &now, &entries).into_iter().take(0) {','+entry'),
('an entry for no row',R,'if !rows.iter().any(|row| row.id == entry.id) {','if false {','+stray'),
('the problem of a row that does not run',R,'                    found.push(format!("{kalyx} {}: {error}", row.id));\n                    continue;\n','                    let _ = error;\n                    continue;\n','+limit'),
('the text of a typed line',R,'        if text != row.text {','        if false {'),
('the request of the lines',R,'    if request != job_request(row, operation)? {','    if false {'),
('the lines of a role',R,'        OperandRole::Point,\n',''),
('how many lines gave the request',R,'    assert_eq!(given, [467, 356]);','    assert_eq!(given, [467, 355]);'),
('what typing a text gives',R,'''            if now != before {''','''            if false && now != before {''','+typing'),
# what the second corpus holds
('a kind of error',R,'    "NotPolynomial",\n','    "NotPolynomials",\n'),
('the operations',R,'assert_eq!(answered.len(), 65','assert_eq!(answered.len(), 64'),
('the roles',R,'assert_eq!(roles.len(), 19','assert_eq!(roles.len(), 18'),
('a request twice',R,'        assert!(requests.insert(request), "{}: twice", row.id);','        requests.insert(request);','+twice'),
# the table of differences
('data: an entry that is not needed',D,HEAD,HEAD+'typed/01\ta\tb\tc\n'),
('data: an entry for a missing row',D,HEAD,HEAD+'typed/99\ta\tb\tc\n'),
('data: an entry of the other corpus',D,HEAD,HEAD+'r02/rational_sum\ta\tb\tc\n'),
('data: another header',D,HEAD,HEAD.upper()),
('data: a table with carriage returns',D,HEAD,HEAD.replace('\n','\r\n')),
('data: a table without its last line feed',D,HEAD,HEAD.rstrip('\n')),
]
# Faults in the data that the unchanged test finds, and that a mutant must let pass to show that its line is needed.
COUNT=('("names/", 16)','("names/", 17)')
FAULTS={
    '+entry': (D,HEAD,HEAD+'typed/01\ta\tb\tc\n',False),
    '+stray': (D,HEAD,HEAD+'typed/99\ta\tb\tc\n',False),
    '+limit': (C,*cell('limits/46',5,'max_work=1000000;max_none=1'),True),
    '+byte': (C,*cell('names/12',5,'max_work=999999'),False),
    '+less': (C,row('names/05')+'\n','',True),
    '+name': (C,'names/05\t','names/04\t',True),
    '+typing': (C,*cell('errors/01',7,'complete'),True),
    '+kind': (R,'ValueKind::RealAlgebraic => plain("alg"),','ValueKind::RealAlgebraic => plain("complex"),',False),
    '+twice': (C,row('names/05')+'\n',row('names/05')+'\n'+row('names/05').replace('names/05','names/98')+'\n',True),
}

def tests():
    it=subprocess.run(['cargo','test','--locked','--manifest-path','framework/Cargo.toml','-p','kosmo-math-kalyx','--test','replay'],capture_output=True,text=True)
    return it.returncode!=0,it.stdout+it.stderr

def digest():
    p=pathlib.Path(R); s=p.read_text(encoding='utf-8')
    new=hashlib.sha256(pathlib.Path(C).read_bytes()).hexdigest(); old=hashlib.sha256(text.encode()).hexdigest()
    assert s.count(old)==1; p.write_text(s.replace(old,new),encoding='utf-8')

def swap(file,old,new,once=True):
    p=pathlib.Path(file); s=p.read_bytes().decode()
    if once: assert s.count(old)==1,(file,old[:60],s.count(old))
    p.write_bytes(s.replace(old,new,1).encode())

def fault(name):
    file,old,new,anew=FAULTS[name]; swap(file,old,new)
    if anew: digest()
    if name=='+twice': swap(R,*COUNT)

def fails(out): return re.findall(r'^test (.+?) \.\.\. FAILED',out,re.M)
bad=0
def kept(): return {it:pathlib.Path(it).read_bytes() for it in FILES}
def restore(was):
    for it,b in was.items(): pathlib.Path(it).write_bytes(b)
for number,name in enumerate(FAULTS):
    if not LIST and number%OF!=SHARD: continue
    was=kept()
    try:
        fault(name)
        if not LIST:
            found=fails(tests()[1]); bad+=not found; print(f'fault {name}: found by {found}',flush=True)
    finally: restore(was)
if not LIST:
    failed,out=tests(); print('unchanged:',re.findall(r'^test result: .*',out,re.M),flush=True)
    if failed: print(out[-4000:]); sys.exit(1)
for number,(name,file,old,new,*more) in enumerate(MUTANTS):
    if number%OF!=SHARD: continue
    more=more[0] if more else ''
    was=kept(); s=was[file].decode(); n=s.count(old)
    if n!=1 and not (more=='+first' and n):
        print(f'{number} DOES NOT APPLY {name}: {n}'); bad+=1; continue
    print(f'{number} {name}: {file}:{s[:s.index(old)].count(chr(10))+1} {more}\n    - {old[:160]!r}\n    + {new[:160]!r}',flush=True)
    if LIST: continue
    try:
        swap(file,old,new,False)
        if '+digest' in more: digest()
        if '+count' in more: swap(R,*COUNT)
        if more=='+eleven': swap(R,'const SUBMITTED: [Operation; 12]','const SUBMITTED: [Operation; 11]')
        if more in FAULTS: fault(more)
        failed,out=tests()
    finally: restore(was)
    names=fails(out)
    if 'test result:' not in out: bad+=1; print('    DOES NOT BUILD',out[-3000:],flush=True)
    elif more in FAULTS:
        bad+=bool(names); print('    NEEDED: without it the fault passes unseen' if not names else f'    STILL FOUND by {", ".join(names)}',flush=True)
    elif names: print(f'    KILLED by {len(names)}: {", ".join(names)}',flush=True)
    else: bad+=1; print('    SURVIVED',re.findall(r'^test result: .*',out,re.M),flush=True)
print(f'shard {SHARD}/{OF}: {bad} to look at of {len(MUTANTS)} mutants and {len(FAULTS)} faults')
