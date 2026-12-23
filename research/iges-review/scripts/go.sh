# go.sh expectjson resjson chord
v/bin/python - "$@" <<'P'
import json,sys,subprocess
from concurrent.futures import ThreadPoolExecutor
ex=json.load(open(sys.argv[1])); R={}
def run(f):
    p=subprocess.run(['bash','-c','ulimit -v 6000000; exec timeout 100 /home/user/mm-review-target/debug/h %s tri igs/%s'%(sys.argv[3],f)],capture_output=True,text=True)
    try: return f,json.loads(p.stdout)
    except Exception: return f,dict(crash=(p.returncode,p.stderr[-200:]))
with ThreadPoolExecutor(3) as t: R=dict(t.map(run,[f for n in ex for f in ex[n]['files']]))
json.dump(R,open(sys.argv[2],'w'))
P
