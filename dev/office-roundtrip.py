"""Repeated real LibreOffice edit-and-save cycles on a portable DOCX.

Each cycle typesets the current Markdown with `mdpack docx --portable`, opens it in a
headless LibreOffice, makes ordinary edits (replace text, insert a paragraph, delete a
paragraph, make a word bold), saves it as DOCX and unpacks it strictly. The recovered
Markdown must differ from the previous one only where it was edited. A first cycle
saves without edits, which must give the source back unchanged.

Run with the system Python that has python3-uno:
    python3 dev/office-roundtrip.py target/release/mdpack examples/thesis-long-zh.md /tmp/rt --cycles 3
"""
import argparse, difflib, re, shutil, subprocess, sys, time
from pathlib import Path

parser = argparse.ArgumentParser()
parser.add_argument("mdpack", type=Path)
parser.add_argument("markdown", type=Path)
parser.add_argument("workdir", type=Path)
parser.add_argument("--cycles", type=int, default=3)
parser.add_argument("--config", type=Path)
parser.add_argument("--port", type=int, default=20127)
a = parser.parse_args()
mdpack = a.mdpack.resolve()
root = a.workdir.resolve()
shutil.rmtree(root, ignore_errors=True)
root.mkdir(parents=True)

PROBE = r'''
import sys, time, json, uno
from com.sun.star.beans import PropertyValue
from com.sun.star.text.ControlCharacter import PARAGRAPH_BREAK
from pathlib import Path
def prop(n, v):
    p = PropertyValue(); p.Name = n; p.Value = v; return p
ctx = uno.getComponentContext()
resolver = ctx.ServiceManager.createInstanceWithContext('com.sun.star.bridge.UnoUrlResolver', ctx)
for _ in range(60):
    try:
        remote = resolver.resolve('uno:socket,host=127.0.0.1,port=%d;urp;StarOffice.ComponentContext' % int(sys.argv[4]))
        break
    except Exception:
        time.sleep(.5)
else:
    raise RuntimeError('no LibreOffice UNO connection')
desktop = remote.ServiceManager.createInstanceWithContext('com.sun.star.frame.Desktop', remote)
src, dst = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
edits = json.loads(Path(sys.argv[3]).read_text(encoding='utf-8'))
doc = desktop.loadComponentFromURL(src.as_uri(), '_blank', 0, (prop('Hidden', True),))
if not doc:
    raise RuntimeError('LibreOffice failed to open the DOCX')
def find(text):
    d = doc.createSearchDescriptor(); d.SearchString = text
    hit = doc.findFirst(d)
    if not hit:
        raise RuntimeError('not found: ' + text)
    return hit
for e in edits:
    hit = find(e['find'])
    if e['op'] == 'replace':
        hit.String = e['with']
    elif e['op'] == 'bold':
        hit.CharWeight = 150.0
        hit.CharWeightAsian = 150.0
    elif e['op'] == 'insert_after':
        c = hit.getText().createTextCursorByRange(hit)
        c.gotoEndOfParagraph(False)
        c.getText().insertControlCharacter(c, PARAGRAPH_BREAK, False)
        c.getText().insertString(c, e['with'], False)
    elif e['op'] == 'delete_paragraph':
        c = hit.getText().createTextCursorByRange(hit)
        c.gotoStartOfParagraph(False)
        c.gotoEndOfParagraph(True)
        c.goRight(1, True)
        c.String = ''
doc.storeAsURL(dst.as_uri(), (prop('FilterName', 'Office Open XML Text'), prop('Overwrite', True)))
doc.close(True)
'''
probe = root / "probe.py"
probe.write_text(PROBE, encoding="utf-8")


def run(*args, check=True):
    r = subprocess.run([str(x) for x in args], text=True, capture_output=True)
    if check and r.returncode:
        sys.exit(f"failed: {' '.join(map(str, args))}\n{r.stdout}{r.stderr}")
    return r


def plain_paragraphs(text):
    """Body paragraphs whose Word text equals their Markdown text."""
    out, fence = [], False
    for line in text.splitlines():
        if line.startswith("```"):
            fence = not fence
            continue
        if fence or len(line) < 40 or re.search(r"[\[\]*`$<>_~^=!|\\#]", line):
            continue
        if re.match(r"\s|[-+>0-9]|\w+:", line):
            continue
        out.append(line)
    return out


def unique(text, s):
    return text.count(s) == 1


def office_save(src, dst, edits):
    import json
    spec = root / "edits.json"
    spec.write_text(json.dumps(edits, ensure_ascii=False), encoding="utf-8")
    office = subprocess.Popen([
        "soffice", "-env:UserInstallation=" + (root / "profile").as_uri(),
        "--headless", "--norestore", "--nodefault", "--nofirststartwizard",
        f"--accept=socket,host=127.0.0.1,port={a.port};urp;StarOffice.ServiceManager",
    ])
    try:
        r = subprocess.run(["/usr/bin/python3", str(probe), str(src), str(dst), str(spec), str(a.port)],
                           text=True, capture_output=True, timeout=300)
        if r.returncode:
            sys.exit("LibreOffice probe failed:\n" + r.stdout + r.stderr)
    finally:
        office.terminate()
        try:
            office.wait(timeout=10)
        except subprocess.TimeoutExpired:
            office.kill()


def cycle(k, md, edits):
    docx = root / f"c{k}.docx"
    saved = root / f"c{k}-office.docx"
    args = [mdpack, "docx", md, "--portable", "-f", "-q", "-o", docx]
    if a.config:
        args += ["-c", a.config.resolve()]
    run(*args)
    t = time.time()
    office_save(docx, saved, edits)
    office_time = time.time() - t
    out = root / f"c{k}-project"
    t = time.time()
    r = run(mdpack, "unpack", saved, "-o", out, check=False)
    unpack_time = time.time() - t
    print(f"cycle {k}: {len(edits)} edits, LibreOffice {office_time:.1f}s, unpack {unpack_time:.2f}s")
    print("  " + (r.stdout + r.stderr).strip().replace("\n", "\n  "))
    if r.returncode:
        print(run(mdpack, "inspect", saved, check=False).stdout)
        sys.exit(f"cycle {k}: strict unpack failed")
    got = next(out.glob("*.md"))
    return got


# Baseline: the project exactly as packed.
first = root / "c0.docx"
args = [mdpack, "docx", a.markdown.resolve(), "--portable", "-q", "-o", first]
if a.config:
    args += ["-c", a.config.resolve()]
run(*args)
run(mdpack, "unpack", first, "-o", root / "base")
base = next((root / "base").glob("*.md"))
before = base.read_text(encoding="utf-8")

# A save with no edits must give the source back unchanged.
got = cycle("save", base, [])
if got.read_text(encoding="utf-8") != before:
    diff = difflib.unified_diff(before.splitlines(), got.read_text(encoding="utf-8").splitlines(), lineterm="")
    print("\n".join(list(diff)[:40]))
    sys.exit("an unedited LibreOffice save changed the Markdown")
print("  unedited save: Markdown identical")

current = base
failures = 0
for k in range(1, a.cycles + 1):
    text = current.read_text(encoding="utf-8")
    paras = [p for p in plain_paragraphs(text) if unique(text, p[:12])]
    if len(paras) < 4 * k + 4:
        sys.exit("not enough plain paragraphs to edit")
    r, ins, dele, bold = paras[k], paras[k + 6], paras[k + 12], paras[k + 18]
    new_para = f"这是第 {k} 轮在 LibreOffice 中新插入的段落，用于检验往返编辑。"
    edits = [
        {"op": "replace", "find": r[:12], "with": r[:12] + f"（第{k}轮修订）"},
        {"op": "insert_after", "find": ins[:12], "with": new_para},
        {"op": "delete_paragraph", "find": dele[:12]},
        {"op": "bold", "find": bold[:6]},
    ]
    got = cycle(k, current, edits)
    after = got.read_text(encoding="utf-8")
    expected = (text.replace(r[:12], r[:12] + f"（第{k}轮修订）", 1)
                .replace(ins + "\n", ins + "\n\n" + new_para + "\n", 1)
                .replace(dele + "\n\n", "", 1)
                .replace(bold, "**" + bold[:6] + "**" + bold[6:], 1))
    if after != expected:
        failures += 1
        diff = difflib.unified_diff(expected.splitlines(), after.splitlines(), "expected", "recovered", lineterm="")
        print("  MISMATCH:\n  " + "\n  ".join(list(diff)[:40]))
    else:
        print("  recovered Markdown is exactly the expected edit")
    current = got

# After the edits, an unedited save still changes nothing.
text = current.read_text(encoding="utf-8")
got = cycle("final-save", current, [])
same = got.read_text(encoding="utf-8") == text
print("  unedited save after the cycles: " + ("Markdown identical" if same else "CHANGED"))
if failures or not same:
    sys.exit(f"{failures} cycle(s) did not recover the expected Markdown")
print("all cycles passed")
