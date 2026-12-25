#!/bin/bash
# corpus.sh [mdpack binary] : convert real-world Markdown from the cargo registry and validate it.
bin=${1:-$(pwd)/target/release/mdpack}; out=${2:-$(mktemp -d /tmp/mdpack-corpus.XXXXXX)}
mkdir -p "$out"
if [ -e "$out/list" ]; then echo "Output directory must be new" >&2; exit 1; fi
export XDG_CONFIG_HOME=$out/none
find "${CARGO_HOME:-$HOME/.cargo}/registry/src" \( -iname "README*.md" -o -iname "CHANGELOG*.md" -o -path "*/docs/*.md" -o -path "*/doc/*.md" \) -size +0 | sort > "$out/list"
n=0
while read -r f; do
  n=$((n+1)); o=$out/$(printf %04d $n).docx; s=$(date +%s%N)
  timeout 60 "$bin" docx -q -f "$f" -o "$o" 2> "$out/err"; rc=$?
  ms=$(( ($(date +%s%N)-s)/1000000 ))
  [ $rc -ne 0 ] && echo "FAIL rc=$rc $f: $(tail -c 300 "$out/err")"
  [ $ms -gt 1000 ] && echo "SLOW ${ms}ms $(stat -c %s "$f") $f"
  sed -E 's/^warning: [^ ]+: //' "$out/err" >> "$out/warnings"
  echo "$o $f" >> "$out/map"
done < "$out/list"
echo "converted $n files"
python3 - "$out" <<'P'
import sys,subprocess,glob,re,collections,os
from concurrent.futures import ThreadPoolExecutor
out=sys.argv[1]; m=dict(l.rstrip('\n').split(' ',1) for l in open(out+'/map'))
from zipfile import ZipFile
from xml.etree import ElementTree as ET
def v(o):
    try:
        with ZipFile(o) as z:
            assert z.testzip() is None
            assert 'word/document.xml' in z.namelist()
            for name in z.namelist():
                if name.endswith(('.xml','.rels')): ET.fromstring(z.read(name))
        return o,True,''
    except Exception as exc: return o,False,str(exc)
bad=0
with ThreadPoolExecutor(2) as ex:
    for o,ok,t in ex.map(v,sorted(glob.glob(out+'/*.docx'))):
        if not ok:
            bad+=1
            if bad<=25: print('INVALID',m[o],re.sub(r'\s+',' ',t)[:500])
print('invalid:',bad)
c=collections.Counter()
for l in open(out+'/warnings',errors='replace'):
    l=l.strip(); l=re.sub(r'"[^"]*"|`[^`]*`|\[\^[^\]]*\]','«»',l); l=re.sub(r'https?://\S+','URL',l); l=re.sub(r': .*','',l) if len(l)>90 else l; c[l]+=1
for k,n in c.most_common(25): print(n,k)
P
